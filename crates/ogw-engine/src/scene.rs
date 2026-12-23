use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Arc;

use ogw_gfx::DecodedGim;
use ogw_script::{
    ChoiceOption, DialogueLine, IrOp, IrScript, LayerImageCmd, LayerSlot, ObjOperands, ObjScript,
    OisChoiceOption, PortraitOp, ScriptError, ScriptVm, TextSegment, VmHost, VmYield, VoicePack,
    VoicePackEntry, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{EngineGeneration, MountedVfs};
use serde::{Deserialize, Serialize};

use crate::assets::{
    ResolvedAudioHeader, ResolvedAudioTrack, ResolvedGimAsset, SceneAssetResolver,
};
use crate::fingerprint::{EngineError, Result};
use crate::portrait::{
    Live2dPortraitActor, MotionPortraitActor, MpTopicSlot, SavedLive2dPortraitState,
    SavedMotionPortraitState, SavedPortraitState, StaticSpritePortrait,
};
use crate::profile::{PortraitActor, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH};
use crate::save::{BacklogEntry, SaveSnapshot};
use crate::script_host::{load_disc_text_tables, DiscTextTables, ResolvedScriptEntry};

const MAX_BACKLOG_ENTRIES: usize = 200;

/// Active visual layer state (`Background`, `BackgroundOverlay`, `EventCg`, `CutIn`, `EffectOverlay`, etc.).
#[derive(Debug, Clone)]
pub struct VisualLayerState {
    pub layer: LayerSlot,
    pub image_id: i32,
    pub asset_path: Option<String>,
    pub textures: Option<Arc<Vec<DecodedGim>>>,
    pub alpha: f32,
    pub scale: f32,
    pub mode: i32,
    pub visible: bool,
    alpha_from: f32,
    alpha_to: f32,
    alpha_elapsed: f32,
    alpha_duration: f32,
    hide_on_complete: bool,
}

impl VisualLayerState {
    pub fn from_cmd(cmd: &LayerImageCmd, asset: Option<ResolvedGimAsset>) -> Self {
        let from = (cmd.alpha_from as f32 / 255.0).clamp(0.0, 1.0);
        let to = (cmd.alpha_to as f32 / 255.0).clamp(0.0, 1.0);
        let scale = if cmd.scale_pct <= 0 {
            1.0
        } else {
            (cmd.scale_pct as f32 / 100.0).clamp(0.1, 4.0)
        };
        let duration = cmd.duration_ms as f32 / 1000.0;
        let alpha = if duration <= 0.0 { to } else { from };
        let visible = alpha > 0.001 || to > 0.001;
        Self {
            layer: cmd.layer,
            image_id: cmd.image_id,
            asset_path: asset.as_ref().map(|a| a.path.clone()),
            textures: asset.map(|a| a.layers),
            alpha,
            scale,
            mode: cmd.mode,
            visible,
            alpha_from: from,
            alpha_to: to,
            alpha_elapsed: 0.0,
            alpha_duration: duration,
            hide_on_complete: to <= 0.001,
        }
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if self.alpha_duration > 0.0 {
            self.alpha_elapsed += dt_seconds.max(0.0);
            let t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if t >= 1.0 {
                self.alpha_duration = 0.0;
                if self.hide_on_complete {
                    self.visible = false;
                }
            }
        }
    }
}

/// Full-screen fade or flash color overlay (`OP 202` / `OP 203`).
#[derive(Debug, Clone)]
pub struct ScreenOverlayState {
    pub color_rgb: [f32; 3],
    pub alpha: f32,
    pub is_flash: bool,
    pub mode: i32,
    alpha_from: f32,
    alpha_to: f32,
    alpha_elapsed: f32,
    alpha_duration: f32,
}

impl Default for ScreenOverlayState {
    fn default() -> Self {
        Self {
            color_rgb: [0.0, 0.0, 0.0],
            alpha: 0.0,
            is_flash: false,
            mode: 0,
            alpha_from: 0.0,
            alpha_to: 0.0,
            alpha_elapsed: 0.0,
            alpha_duration: 0.0,
        }
    }
}

impl ScreenOverlayState {
    pub fn apply(
        &mut self,
        color_idx: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        mode: i32,
        is_flash: bool,
    ) {
        self.color_rgb = decode_fade_rgb(color_idx);
        self.is_flash = is_flash;
        self.mode = mode;
        let from = (alpha_from as f32 / 255.0).clamp(0.0, 1.0);
        let to = (alpha_to as f32 / 255.0).clamp(0.0, 1.0);
        self.alpha_from = from;
        self.alpha_to = to;
        self.alpha_elapsed = 0.0;
        self.alpha_duration = duration_ms as f32 / 1000.0;
        self.alpha = if duration_ms == 0 { to } else { from };
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if self.alpha_duration > 0.0 {
            self.alpha_elapsed += dt_seconds.max(0.0);
            let t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if t >= 1.0 {
                self.alpha_duration = 0.0;
            }
        }
    }
}

/// Decodes Guyzware's `OP 202`/`203` color operand (`0x00RRGGBB`, e.g. `0` = black, `16777215` = white).
pub fn decode_fade_rgb(color_idx: i32) -> [f32; 3] {
    let raw = color_idx.max(0) as u32;
    match raw {
        0 => [0.0, 0.0, 0.0],
        1 => [1.0, 1.0, 1.0],
        rgb => {
            let r = ((rgb >> 16) & 0xFF) as f32 / 255.0;
            let g = ((rgb >> 8) & 0xFF) as f32 / 255.0;
            let b = (rgb & 0xFF) as f32 / 255.0;
            [r, g, b]
        }
    }
}

/// Camera pan, zoom, and shake state in virtual `480×272` PSP space (`OP 400..407`).
#[derive(Debug, Clone)]
pub struct CameraState {
    pub offset_x: f32,
    pub offset_y: f32,
    pub zoom: f32,
    pub blur_strength: f32,
    pan_from: (f32, f32, f32),
    pan_to: (f32, f32, f32),
    pan_elapsed: f32,
    pan_duration: f32,
    shake_amp_x: f32,
    shake_amp_y: f32,
    shake_freq_hz: f32,
    shake_remaining: f32,
    shake_phase: f32,
}

impl Default for CameraState {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            zoom: 1.0,
            blur_strength: 0.0,
            pan_from: (0.0, 0.0, 1.0),
            pan_to: (0.0, 0.0, 1.0),
            pan_elapsed: 0.0,
            pan_duration: 0.0,
            shake_amp_x: 0.0,
            shake_amp_y: 0.0,
            shake_freq_hz: 18.0,
            shake_remaining: 0.0,
            shake_phase: 0.0,
        }
    }
}

impl CameraState {
    pub fn apply_effect(&mut self, opcode: u16, words: &[u32]) {
        match opcode {
            400 => {
                // CAMERA_PAN: words commonly hold [mode, x_from, y_from, x_to, y_to, duration_ms, ...]
                // or short-shake impulses when x_to/y_to are small deltas.
                let mode = words.first().copied().unwrap_or(0);
                let dur_ms = words.get(5).copied().unwrap_or(0);
                if mode == 0 && words.len() >= 8 {
                    let amp_x = (words.get(3).copied().unwrap_or(0) as i32).clamp(-24, 24) as f32;
                    let amp_y = (words.get(4).copied().unwrap_or(0) as i32).clamp(-24, 24) as f32;
                    let shake_ms = words.get(7).copied().unwrap_or(dur_ms).max(120);
                    self.start_shake(amp_x.abs().min(12.0), amp_y.abs().min(12.0), shake_ms);
                } else if words.len() >= 5 {
                    let tx = ((words[3] as i32).clamp(-120, 120)) as f32 * 0.25;
                    let ty = ((words[4] as i32).clamp(-80, 80)) as f32 * 0.25;
                    self.start_pan(tx, ty, 1.0, dur_ms);
                }
            }
            401 => {
                // SCREEN_EFFECT_START
                let dur_ms = words.get(2).copied().unwrap_or(400);
                self.start_shake(4.0, 3.0, dur_ms);
            }
            402 => {
                // SCREEN_EFFECT_STOP
                self.shake_remaining = 0.0;
                self.start_pan(0.0, 0.0, 1.0, 200);
            }
            406 => {
                // Gen 2.1 CAMERA_BLUR
                let strength = words.first().copied().unwrap_or(0) as f32 / 100.0;
                self.blur_strength = strength.clamp(0.0, 1.0);
            }
            407 => {
                // Gen 2.x float CAMERA_SHAKE
                let amp = words
                    .first()
                    .map(|&w| f32::from_bits(w))
                    .filter(|v| v.is_finite() && *v > 0.0 && *v < 64.0)
                    .unwrap_or(6.0);
                let dur_ms = words.get(2).copied().unwrap_or(350).clamp(50, 5000);
                self.start_shake(amp, amp * 0.75, dur_ms);
            }
            _ => {}
        }
    }

    pub fn start_pan(&mut self, to_x: f32, to_y: f32, to_zoom: f32, duration_ms: u32) {
        let zoom = to_zoom.clamp(0.5, 2.5);
        if duration_ms == 0 {
            self.offset_x = to_x;
            self.offset_y = to_y;
            self.zoom = zoom;
            self.pan_duration = 0.0;
        } else {
            self.pan_from = (self.offset_x, self.offset_y, self.zoom);
            self.pan_to = (to_x, to_y, zoom);
            self.pan_elapsed = 0.0;
            self.pan_duration = duration_ms as f32 / 1000.0;
        }
    }

    pub fn start_shake(&mut self, amp_x: f32, amp_y: f32, duration_ms: u32) {
        self.shake_amp_x = amp_x;
        self.shake_amp_y = amp_y;
        self.shake_remaining = duration_ms as f32 / 1000.0;
        self.shake_phase = 0.0;
    }

    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        if self.pan_duration > 0.0 {
            self.pan_elapsed += dt;
            let t = (self.pan_elapsed / self.pan_duration).clamp(0.0, 1.0);
            self.offset_x = self.pan_from.0 + (self.pan_to.0 - self.pan_from.0) * t;
            self.offset_y = self.pan_from.1 + (self.pan_to.1 - self.pan_from.1) * t;
            self.zoom = self.pan_from.2 + (self.pan_to.2 - self.pan_from.2) * t;
            if t >= 1.0 {
                self.pan_duration = 0.0;
            }
        }
        if self.shake_remaining > 0.0 {
            self.shake_remaining = (self.shake_remaining - dt).max(0.0);
            self.shake_phase += dt * self.shake_freq_hz * std::f32::consts::TAU;
        }
    }

    /// Returns the combined pan + shake offset in virtual `480×272` pixels.
    pub fn effective_offset(&self) -> [f32; 2] {
        if self.shake_remaining > 0.0 {
            let decay = (self.shake_remaining * 3.0).clamp(0.0, 1.0);
            let sx = self.shake_phase.sin() * self.shake_amp_x * decay;
            let sy = (self.shake_phase * 1.37).cos() * self.shake_amp_y * decay;
            [self.offset_x + sx, self.offset_y + sy]
        } else {
            [self.offset_x, self.offset_y]
        }
    }
}

/// Active dialogue box presentation state with typewriter reveal, auto-advance, and lip-sync.
#[derive(Debug, Clone)]
pub struct DialoguePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_msg_id: Option<usize>,
    pub already_read: bool,
    pub voice_id: i16,
    pub speaker_id: i16,
    pub speaker_name: Option<String>,
    pub line: DialogueLine,
    pub is_notice: bool,
    pub auto_wait_ms: Option<u32>,
    pub total_chars: usize,
    pub revealed_chars: usize,
    pub chars_per_second: f32,
    char_accum: f32,
    auto_elapsed_secs: f32,
    skip_elapsed_secs: f32,
    pub voicepack_entry: Option<VoicePackEntry>,
    pub voice_elapsed_ms: f32,
    pub voice_playing: bool,
}

impl DialoguePresentation {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        script_id: usize,
        insn_index: usize,
        global_msg_id: Option<usize>,
        already_read: bool,
        voice_id: i16,
        speaker_id: i16,
        speaker_name: Option<String>,
        line: DialogueLine,
        auto_wait_ms: Option<u32>,
        is_notice: bool,
        voicepack_entry: Option<VoicePackEntry>,
    ) -> Self {
        let total_chars = count_visible_chars(&line);
        let voice_playing = voice_id >= 0;
        Self {
            script_id,
            insn_index,
            global_msg_id,
            already_read,
            voice_id,
            speaker_id,
            speaker_name,
            line,
            is_notice,
            auto_wait_ms,
            total_chars,
            revealed_chars: 0,
            chars_per_second: 48.0,
            char_accum: 0.0,
            auto_elapsed_secs: 0.0,
            skip_elapsed_secs: 0.0,
            voicepack_entry,
            voice_elapsed_ms: 0.0,
            voice_playing,
        }
    }

    pub fn is_typewriter_complete(&self) -> bool {
        self.revealed_chars >= self.total_chars
    }

    pub fn reveal_all(&mut self) {
        self.revealed_chars = self.total_chars;
    }

    /// Evaluates lip-sync mouth openness (`0.0..=1.0`) from the companion `VoicePack` `.wav.vol`
    /// envelope, blended with optional live PCM RMS amplitude from the audio player.
    pub fn sample_mouth_open(&self, external_rms: f32) -> f32 {
        let vol_mouth = self
            .voicepack_entry
            .as_ref()
            .map(|e| e.sample_mouth_open(self.voice_elapsed_ms.max(0.0) as u32))
            .unwrap_or(0.0);
        let rms_mouth = (external_rms * 3.0).clamp(0.0, 1.0);
        vol_mouth.max(rms_mouth)
    }

    /// Advances typewriter reveal, voice lip-sync clock, and auto/skip timers.
    /// Returns `true` when Auto mode, script `mode == 2`, or Skip-Read triggers automatic advance.
    pub fn update(
        &mut self,
        dt_seconds: f32,
        auto_mode: bool,
        skip_read_mode: bool,
        auto_delay_secs: f32,
    ) -> bool {
        let dt = dt_seconds.max(0.0);
        if self.voice_playing {
            self.voice_elapsed_ms += dt * 1000.0;
            if let Some(ref vp) = self.voicepack_entry {
                if vp.duration_ms > 0 && self.voice_elapsed_ms >= vp.duration_ms as f32 {
                    self.voice_playing = false;
                }
            }
        }

        // Skip-Read immediately reveals already-read lines and advances rapidly.
        if skip_read_mode && self.already_read {
            self.reveal_all();
            self.skip_elapsed_secs += dt;
            return self.skip_elapsed_secs >= 0.05;
        }

        if !self.is_typewriter_complete() {
            self.char_accum += dt * self.chars_per_second;
            let step = self.char_accum.floor() as usize;
            if step > 0 {
                self.char_accum -= step as f32;
                self.revealed_chars = (self.revealed_chars + step).min(self.total_chars);
            }
            return false;
        }

        // Script-explicit auto-advance (`mode == 2` with `auto_wait_ms`)
        if let Some(wait_ms) = self.auto_wait_ms {
            self.auto_elapsed_secs += dt;
            return self.auto_elapsed_secs >= (wait_ms as f32 / 1000.0);
        }

        // User-toggled Auto mode: wait for voice clip (if any) + `auto_delay_secs`
        if auto_mode && !self.voice_playing {
            self.auto_elapsed_secs += dt;
            return self.auto_elapsed_secs >= auto_delay_secs;
        }

        false
    }
}

/// Counts visible glyph units across a `DialogueLine` for typewriter character reveal.
pub fn count_visible_chars(line: &DialogueLine) -> usize {
    line.segments
        .iter()
        .map(|seg| match seg {
            TextSegment::Text(t) => t.chars().count(),
            TextSegment::Ruby { base, .. } => base.chars().count(),
            TextSegment::Tag { content, .. } => content.chars().count(),
            TextSegment::LineBreak
            | TextSegment::Pause { .. }
            | TextSegment::VoiceSync { .. }
            | TextSegment::Color { .. } => 0,
        })
        .sum()
}

/// Interactive choice item presented to the UI, annotated with `zz2.tmp` visited status.
#[derive(Debug, Clone)]
pub struct ChoiceItemView {
    pub index: usize,
    pub text: String,
    pub target_insn: u32,
    pub visited: bool,
    pub enabled: bool,
}

/// Active choice menu presentation (`OP 103` / `OP 105`).
#[derive(Debug, Clone)]
pub struct ChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_choice_id: Option<usize>,
    pub is_debug_menu: bool,
    pub options: Vec<ChoiceItemView>,
    pub cancel_option: Option<ChoiceItemView>,
    pub selected: usize,
}

/// Active Oreimo O.I.S. icon choice presentation (`OP 1301`).
#[derive(Debug, Clone)]
pub struct OisChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub global_choice_id: Option<usize>,
    pub options: Vec<OisChoiceItemView>,
    pub selected: usize,
}

#[derive(Debug, Clone)]
pub struct OisChoiceItemView {
    pub index: usize,
    pub icon_id: u32,
    pub style: u32,
    pub target_insn: u32,
    pub visited: bool,
}

/// Active timed Oreimo Tsukkomi prompt (`OP 1400`).
#[derive(Debug, Clone)]
pub struct TsukkomiPresentation {
    pub kind: u32,
    pub cutin_id: u32,
    pub target_hit: usize,
    pub target_miss: usize,
    pub timeout_secs: f32,
    pub remaining_secs: f32,
    /// Interactive hit rectangle `[x, y, w, h]` in virtual `480×272` PSP space.
    pub rect: [i32; 4],
    pub cutin_texture: Option<Arc<Vec<DecodedGim>>>,
    pub cutin_asset_path: Option<String>,
}

/// Active full-screen Sony PSP `.pmf` movie handoff state (`OP 706`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieHandoff {
    pub filename: String,
    pub skippable: bool,
}

/// Audio cue emitted by `SceneRuntime` for live playback in `ogw-desktop` (or inspection in `ogw-cli`).
#[derive(Debug, Clone)]
pub enum AudioCue {
    PlayBgm {
        channel: u8,
        track_id: u32,
        volume: f32,
    },
    StopBgm {
        channel: u8,
        fade_ms: u32,
    },
    PlaySe {
        se_id: u32,
        volume: f32,
    },
    StopSe {
        fade_ms: u32,
    },
    PlayVoice {
        voice_id: u32,
        script_id: usize,
        insn_index: usize,
        lip_sync: Option<VoicePackEntry>,
    },
    StopVoice,
}

/// Current blocking presentation state of `SceneRuntime`.
#[derive(Debug, Clone, PartialEq)]
pub enum RuntimeBlock {
    Ready,
    Wait { remaining_secs: f32 },
    Dialogue,
    Choice,
    OisChoice,
    Tsukkomi,
    Movie,
    Halted,
}

/// Telemetry collected by `SceneHost` for headless smoke testing & asset verification.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssetResolutionStats {
    pub bg_resolved: usize,
    pub cg_resolved: usize,
    pub cutin_resolved: usize,
    pub effect_resolved: usize,
    pub portrait_resolved: usize,
    pub tukkomi_resolved: usize,
    pub live2d_models_loaded: usize,
    pub live2d_motions_loaded: usize,
    pub live2d_textures_loaded: usize,
    pub live2d_commands_handled: usize,
    pub live2d_meshes_evaluated: usize,
    pub mp_models_loaded: usize,
    pub mp_textures_loaded: usize,
    pub mp_commands_handled: usize,
    pub mp_meshes_evaluated: usize,
    pub bgm_headers_ok: usize,
    pub se_headers_ok: usize,
    pub voice_headers_ok: usize,
    pub voicepack_entries_synced: usize,
    pub resolution_errors: Vec<String>,
}

/// Complete live visual & presentation state owned by `SceneHost`.
pub struct SceneState {
    pub layers: BTreeMap<LayerSlot, VisualLayerState>,
    pub portraits: BTreeMap<u16, StaticSpritePortrait>,
    pub live2d_portraits: BTreeMap<u32, Live2dPortraitActor>,
    pub motion_portrait: Option<MotionPortraitActor>,
    pub mp_topics: BTreeMap<u32, MpTopicSlot>,
    pub mp_active_slots: Vec<u32>,
    pub portrait_tint: [f32; 3],
    pub screen_overlay: ScreenOverlayState,
    pub camera: CameraState,
    pub window_open: bool,
    pub window_alpha: f32,
    window_target_alpha: f32,
    window_fade_speed: f32,
    pub chapter_title: Option<String>,
    pub banner_text: Option<String>,
    pub banner_remaining_secs: f32,
    pub dialogue: Option<DialoguePresentation>,
    pub choice: Option<ChoicePresentation>,
    pub ois_choice: Option<OisChoicePresentation>,
    pub tsukkomi: Option<TsukkomiPresentation>,
    pub movie: Option<MovieHandoff>,
    pub backlog: VecDeque<BacklogEntry>,
    pub active_bgm_label: [Option<String>; 2],
    pub last_se_label: Option<String>,
    pub audio_cues: Vec<AudioCue>,
    pub stats: AssetResolutionStats,
}

impl Default for SceneState {
    fn default() -> Self {
        Self {
            layers: BTreeMap::new(),
            portraits: BTreeMap::new(),
            live2d_portraits: BTreeMap::new(),
            motion_portrait: None,
            mp_topics: BTreeMap::new(),
            mp_active_slots: Vec::new(),
            portrait_tint: [1.0, 1.0, 1.0],
            screen_overlay: ScreenOverlayState::default(),
            camera: CameraState::default(),
            window_open: true,
            window_alpha: 1.0,
            window_target_alpha: 1.0,
            window_fade_speed: 4.0,
            chapter_title: None,
            banner_text: None,
            banner_remaining_secs: 0.0,
            dialogue: None,
            choice: None,
            ois_choice: None,
            tsukkomi: None,
            movie: None,
            backlog: VecDeque::new(),
            active_bgm_label: [None, None],
            last_se_label: None,
            audio_cues: Vec::new(),
            stats: AssetResolutionStats::default(),
        }
    }
}

/// `VmHost` implementation backing `SceneRuntime` with live VFS asset resolution,
/// portrait actor state, layer transitions, camera effects, and audio cues.
pub struct SceneHost {
    vfs: MountedVfs,
    generation: EngineGeneration,
    disc_id: String,
    tables: DiscTextTables,
    zz1: Zz1Table,
    zz2: Zz2Table,
    zz3: Zz3Table,
    resolved_scripts: Vec<ResolvedScriptEntry>,
    assets: SceneAssetResolver,
    ir_cache: HashMap<usize, IrScript>,
    voicepack_cache: HashMap<usize, Option<VoicePack>>,
    voiced_ordinals: HashMap<usize, HashMap<usize, usize>>,
    current_script_stem: Option<String>,
    pending_mp_blink: Option<(u32, u32, u32)>,
    pending_mp_camera: Option<[f32; 3]>,
    pending_mp_sway: Option<[f32; 2]>,
    pub state: SceneState,
    /// When true, verifies CRI audio headers on every BGM/SE/Voice cue (used by `ogw-cli scene-smoke`).
    pub verify_audio_headers: bool,
}

impl SceneHost {
    /// Opens a `SceneHost` over an owned `MountedVfs`.
    pub fn open(mut vfs: MountedVfs) -> Result<Self> {
        let generation = vfs.features().generation;
        let disc_id = vfs.disc_id().unwrap_or("UNKNOWN").to_string();
        let tables = load_disc_text_tables(&mut vfs)?;

        let (zz1, zz2, zz3) = {
            let first = vfs.first_dat()?;
            let script_gpda = first.open_nested("script")?;
            let z1 = Zz1Table::parse(script_gpda.read_raw("zz1.tmp")?)?;
            let z2 = Zz2Table::parse(script_gpda.read_raw("zz2.tmp")?)?;
            let z3 = Zz3Table::parse(script_gpda.read_raw("zz3.tmp")?)?;
            (z1, z2, z3)
        };

        let resolved_scripts = resolve_scripts_from_vfs(&vfs, &tables.script_list)?;
        let assets = SceneAssetResolver::index(&vfs);

        Ok(Self {
            vfs,
            generation,
            disc_id,
            tables,
            zz1,
            zz2,
            zz3,
            resolved_scripts,
            assets,
            ir_cache: HashMap::new(),
            voicepack_cache: HashMap::new(),
            voiced_ordinals: HashMap::new(),
            current_script_stem: None,
            pending_mp_blink: None,
            pending_mp_camera: None,
            pending_mp_sway: None,
            state: SceneState::default(),
            verify_audio_headers: false,
        })
    }

    pub fn vfs(&self) -> &MountedVfs {
        &self.vfs
    }

    pub fn vfs_mut(&mut self) -> &mut MountedVfs {
        &mut self.vfs
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
    }

    pub fn disc_id(&self) -> &str {
        &self.disc_id
    }

    pub fn tables(&self) -> &DiscTextTables {
        &self.tables
    }

    pub fn zz1(&self) -> &Zz1Table {
        &self.zz1
    }

    pub fn zz2(&self) -> &Zz2Table {
        &self.zz2
    }

    pub fn zz3(&self) -> &Zz3Table {
        &self.zz3
    }

    pub fn resolved_scripts(&self) -> &[ResolvedScriptEntry] {
        &self.resolved_scripts
    }

    pub fn assets(&self) -> &SceneAssetResolver {
        &self.assets
    }

    pub fn assets_mut(&mut self) -> &mut SceneAssetResolver {
        &mut self.assets
    }

    pub fn find_script(&self, query: &str) -> Option<&ResolvedScriptEntry> {
        let entry = self.tables.script_list.find(query)?;
        self.resolved_scripts.get(entry.script_id)
    }

    pub fn entry_script_id(&self) -> usize {
        for candidate in ["STARTPOINT", "AASTARTPOINT", "_AASTARTPOINT"] {
            if let Some(found) = self.tables.script_list.find(candidate) {
                return found.script_id;
            }
        }
        0
    }

    /// Looks up the companion `VoicePackEntry` synced to `(script_id, insn_index)`.
    pub fn lookup_voicepack_entry(
        &self,
        script_id: usize,
        insn_index: usize,
    ) -> Option<VoicePackEntry> {
        let ordinal = *self.voiced_ordinals.get(&script_id)?.get(&insn_index)?;
        let pack = self.voicepack_cache.get(&script_id)?.as_ref()?;
        pack.entries.get(ordinal).cloned()
    }

    /// Resolves a speaker display name from inline prefix or Gen 1.1 `charaname.txt`.
    pub fn resolve_speaker_name(&self, speaker_id: i16, line: &DialogueLine) -> Option<String> {
        if let Some(ref name) = line.speaker_name {
            return Some(name.clone());
        }
        if speaker_id >= 0 {
            if let Some(ref charas) = self.tables.chara_names {
                if let Some(entry) = charas.entries.get(speaker_id as usize) {
                    return Some(entry.name.clone());
                }
            }
        }
        None
    }

    /// Loads a resident UI atlas from `first.dat/image_sharing` (e.g. `sg_megwin.gim`).
    pub fn load_ui_atlas(&mut self, name: &str) -> Result<Option<Arc<DecodedGim>>> {
        self.assets.load_ui_atlas(&mut self.vfs, name)
    }

    pub fn decode_bgm(&self, channel: u8, track_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        self.assets.decode_bgm(&self.vfs, channel, track_id)
    }

    pub fn decode_se(&mut self, se_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        let se_list = self.tables.se_list.as_ref();
        self.assets.decode_se(&mut self.vfs, se_id, se_list)
    }

    pub fn decode_voice(&self, voice_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        self.assets.decode_voice(&self.vfs, voice_id)
    }

    pub fn inspect_bgm_header(
        &self,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        self.assets.inspect_bgm_header(&self.vfs, channel, track_id)
    }

    pub fn inspect_se_header(&mut self, se_id: u32) -> Result<Option<ResolvedAudioHeader>> {
        let se_list = self.tables.se_list.as_ref();
        self.assets.inspect_se_header(&mut self.vfs, se_id, se_list)
    }

    pub fn inspect_voice_header(&self, voice_id: u32) -> Result<Option<ResolvedAudioHeader>> {
        self.assets.inspect_voice_header(&self.vfs, voice_id)
    }

    fn ensure_portrait_loaded(&mut self, slot: u16) -> &mut StaticSpritePortrait {
        let needs_load = self
            .state
            .portraits
            .get(&slot)
            .is_none_or(|p| p.layers.is_none());
        if needs_load {
            match self.assets.resolve_portrait_bundle(&mut self.vfs, slot) {
                Ok(Some(asset)) => {
                    self.state.stats.portrait_resolved += 1;
                    let entry = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    entry.set_asset(asset.path, asset.layers);
                }
                Ok(None) => {
                    self.state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                }
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("portrait slot {slot}: {err}"));
                    self.state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                }
            }
        }
        self.state
            .portraits
            .entry(slot)
            .or_insert_with(|| StaticSpritePortrait::new(slot))
    }

    /// Scans resolved scripts (skipping debug `AASTARTPOINT` index 0) to locate the first scenario
    /// script containing an `OP 1500` Live2D command (useful for `ogw-cli scene-smoke`).
    pub fn find_first_live2d_script(&mut self) -> Option<usize> {
        let count = self.resolved_scripts.len();
        for sid in 1..count {
            if let Ok(obj) = self.parse_obj(sid) {
                if obj.instructions.iter().any(|i| i.opcode == 1500) {
                    return Some(sid);
                }
            }
        }
        None
    }

    /// Scans resolved scripts to locate the first scenario script containing Toradora
    /// `OP 800..823` MotionPortrait commands (e.g. `_MP_AMI1`).
    pub fn find_first_motionportrait_script(&mut self) -> Option<usize> {
        let count = self.resolved_scripts.len();
        for sid in 0..count {
            if self.resolved_scripts[sid]
                .stem
                .to_ascii_uppercase()
                .starts_with("_MP_")
            {
                return Some(sid);
            }
        }
        for sid in 1..count {
            if let Ok(obj) = self.parse_obj(sid) {
                if obj
                    .instructions
                    .iter()
                    .any(|i| (800..=823).contains(&i.opcode))
                {
                    return Some(sid);
                }
            }
        }
        None
    }

    fn load_motionportrait_actor(
        &mut self,
        script_stem: Option<&str>,
        model_id: i16,
    ) -> Option<MotionPortraitActor> {
        match self
            .assets
            .resolve_mp_bundle(&mut self.vfs, script_stem, model_id)
        {
            Ok(Some((bundle, textures))) => {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += textures.len();
                Some(MotionPortraitActor::from_mp_bundle(
                    model_id,
                    script_stem.map(str::to_string),
                    bundle,
                    textures,
                ))
            }
            Ok(None) => None,
            Err(err) => {
                self.state
                    .stats
                    .resolution_errors
                    .push(format!("MotionPortrait model {model_id}: {err}"));
                None
            }
        }
    }

    fn restore_motionportrait_actor(&mut self, saved: &SavedMotionPortraitState) {
        if let Some(mut actor) =
            self.load_motionportrait_actor(saved.script_stem.as_deref(), saved.model_id)
        {
            actor.apply_saved_state(saved);
            actor.topics = self.state.mp_topics.clone();
            self.state.motion_portrait = Some(actor);
        }
    }

    fn handle_motionportrait_command(&mut self, opcode: u16, operands: &ObjOperands) {
        self.state.stats.mp_commands_handled += 1;
        match (opcode, operands) {
            // OP 800: MP_INIT (model_id, topic_count, _, pos_x, _, pos_y, _, width, _, height)
            (800, ObjOperands::FixedI16(vals)) => {
                let model_id = vals.first().copied().unwrap_or(0);
                let pos_x = vals.get(3).copied().unwrap_or(40) as f32;
                let pos_y = vals.get(5).copied().unwrap_or(-88) as f32;
                let width = vals.get(7).copied().unwrap_or(400).max(16) as f32;
                let height = vals.get(9).copied().unwrap_or(400).max(16) as f32;
                let stem = self.current_script_stem.clone();
                if let Some(mut actor) = self.load_motionportrait_actor(stem.as_deref(), model_id) {
                    actor.instance.set_viewport(pos_x, pos_y, width, height);
                    if let Some((min_ms, max_ms, rate)) = self.pending_mp_blink {
                        actor.instance.set_blink_params(min_ms, max_ms, rate);
                    }
                    if let Some([a, b, c]) = self.pending_mp_camera {
                        actor.instance.set_camera_mp(a, b, c);
                    }
                    if let Some([sx, sy]) = self.pending_mp_sway {
                        actor.instance.set_sway_scale(sx, sy);
                    }
                    actor.topics = self.state.mp_topics.clone();
                    actor.active_topic_slots = self.state.mp_active_slots.clone();
                    self.state.motion_portrait = Some(actor);
                }
            }
            // OP 803: MP_TOPIC_MENU
            (
                803,
                ObjOperands::ToradoraTopicMenu {
                    slot_id,
                    title,
                    options,
                    ..
                },
            ) => {
                let slot = MpTopicSlot {
                    slot_id: *slot_id,
                    title: title.clone(),
                    options: options.clone(),
                };
                self.state.mp_topics.insert(*slot_id, slot.clone());
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.topics.insert(*slot_id, slot);
                }
            }
            // OP 804: MP_SLOT_LIST (count, slot_ids[count])
            (804, ObjOperands::FixedI32(vals)) => {
                let count = vals.first().copied().unwrap_or(0).max(0) as usize;
                let slots: Vec<u32> = vals
                    .iter()
                    .skip(1)
                    .take(count)
                    .map(|&v| v.max(0) as u32)
                    .collect();
                self.state.mp_active_slots = slots.clone();
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.active_topic_slots = slots;
                }
            }
            // OP 805: MP_BEGIN
            (805, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.in_interactive_block = true;
                }
            }
            // OP 806: MP_END
            (806, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.in_interactive_block = false;
                }
            }
            // OP 807: MP_MODEL_SET (expression preset index 0..=10)
            (807, ObjOperands::FixedI32(vals)) => {
                let preset = vals.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_preset(preset);
                }
            }
            // OP 811: MP_GAZE_TARGET (f32 lx, f32 ly, f32 rx, f32 ry, i32 dur_ms, i32 wait)
            (811, ObjOperands::MixedWords { words }) => {
                if words.len() >= 4 {
                    let lx = f32::from_bits(words[0]);
                    let ly = f32::from_bits(words[1]);
                    let rx = f32::from_bits(words[2]);
                    let ry = f32::from_bits(words[3]);
                    let dur_ms = words.get(4).copied().unwrap_or(0);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_gaze_target(lx, ly, rx, ry, dur_ms);
                    }
                }
            }
            // OP 812 (MP_EXPR_WAIT) & OP 814 (MP_MOTION_WAIT): synchronization markers
            (812 | 814, _) => {}
            // OP 813: MP_HEAD_POSE (f32 pitch, f32 yaw, f32 roll, i32 dur_ms, i32 wait)
            (813, ObjOperands::MixedWords { words }) => {
                if words.len() >= 3 {
                    let pitch = f32::from_bits(words[0]);
                    let yaw = f32::from_bits(words[1]);
                    let roll = f32::from_bits(words[2]);
                    let dur_ms = words.get(3).copied().unwrap_or(0);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_head_pose(pitch, yaw, roll, dur_ms);
                    }
                }
            }
            // OP 815: MP_CAMERA_SET (f32 a, f32 b, f32 c)
            (815, ObjOperands::MixedWords { words }) => {
                if words.len() >= 3 {
                    let a = f32::from_bits(words[0]);
                    let b = f32::from_bits(words[1]);
                    let c = f32::from_bits(words[2]);
                    self.pending_mp_camera = Some([a, b, c]);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_camera_mp(a, b, c);
                    }
                }
            }
            // OP 816: MP_BLINK_PARAM (i32 min_ms, i32 max_ms, i32 rate)
            (816, ObjOperands::FixedI32(vals)) => {
                let min_ms = vals.first().copied().unwrap_or(2000).max(200) as u32;
                let max_ms = vals.get(1).copied().unwrap_or(4000).max(min_ms as i32) as u32;
                let rate = vals.get(2).copied().unwrap_or(40).max(1) as u32;
                self.pending_mp_blink = Some((min_ms, max_ms, rate));
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_blink_params(min_ms, max_ms, rate);
                }
            }
            // OP 818: MP_RESET
            (818, _) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.reset();
                }
            }
            // OP 820: MP_VISIBILITY (0 = visible, non-zero = hidden/alt)
            (820, ObjOperands::FixedI32(vals)) => {
                let flag = vals.first().copied().unwrap_or(0);
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.visible = flag == 0;
                }
            }
            // OP 821: MP_SCALE_F (f32 sx, f32 sy)
            (821, ObjOperands::MixedWords { words }) => {
                if words.len() >= 2 {
                    let sx = f32::from_bits(words[0]);
                    let sy = f32::from_bits(words[1]);
                    self.pending_mp_sway = Some([sx, sy]);
                    if let Some(ref mut actor) = self.state.motion_portrait {
                        actor.instance.set_sway_scale(sx, sy);
                    }
                }
            }
            // OP 822: MP_ALPHA (0..255)
            (822, ObjOperands::FixedI32(vals)) => {
                let alpha = (vals.first().copied().unwrap_or(255).clamp(0, 255) as f32) / 255.0;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.set_alpha(alpha);
                }
            }
            // OP 823: MP_FADE (mode [1=in, 0=out], duration_ms)
            (823, ObjOperands::FixedI32(vals)) => {
                let fade_in = vals.first().copied().unwrap_or(1) != 0;
                let dur_ms = vals.get(1).copied().unwrap_or(400).max(0) as u32;
                if let Some(ref mut actor) = self.state.motion_portrait {
                    actor.instance.fade(fade_in, dur_ms);
                }
            }
            _ => {}
        }
    }

    fn load_live2d_actor(
        &mut self,
        slot: u32,
        model_id: usize,
        texture_ids: &[usize],
    ) -> Option<Live2dPortraitActor> {
        let (model_path, model) = match self.assets.resolve_live2d_model(&mut self.vfs, model_id) {
            Ok(Some(pair)) => {
                self.state.stats.live2d_models_loaded += 1;
                pair
            }
            Ok(None) => {
                self.state
                    .stats
                    .resolution_errors
                    .push(format!("Live2D model #{model_id} not found"));
                return None;
            }
            Err(err) => {
                self.state
                    .stats
                    .resolution_errors
                    .push(format!("Live2D model #{model_id}: {err}"));
                return None;
            }
        };

        let mut tex_paths = Vec::with_capacity(texture_ids.len());
        let mut tex_imgs = Vec::with_capacity(texture_ids.len());
        for &tid in texture_ids {
            match self.assets.resolve_live2d_texture(&mut self.vfs, tid) {
                Ok(Some((path, img))) => {
                    self.state.stats.live2d_textures_loaded += 1;
                    tex_paths.push(path);
                    tex_imgs.push(img);
                }
                Ok(None) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("Live2D texture #{tid} not found"));
                }
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("Live2D texture #{tid}: {err}"));
                }
            }
        }

        Some(Live2dPortraitActor::new(
            slot,
            model_id,
            model_path,
            model,
            texture_ids.to_vec(),
            tex_paths,
            tex_imgs,
        ))
    }

    fn restore_live2d_actor(&mut self, saved: &SavedLive2dPortraitState) {
        let Some(mut actor) =
            self.load_live2d_actor(saved.slot, saved.model_id, &saved.texture_ids)
        else {
            return;
        };
        actor.apply_saved_state(saved);
        if let Some(idle_id) = saved.idle_motion_id {
            if let Ok(Some((_p, clip))) = self.assets.resolve_live2d_motion(&mut self.vfs, idle_id)
            {
                actor.set_idle_motion_clip(idle_id, clip);
            }
        }
        if let Some(act_id) = saved.active_motion_id {
            if let Ok(Some((path, clip))) = self.assets.resolve_live2d_motion(&mut self.vfs, act_id)
            {
                let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                actor.play_motion_clip(act_id, name, clip, false);
            }
        }
        self.state.live2d_portraits.insert(saved.slot, actor);
    }

    fn handle_live2d_command(
        &mut self,
        subcmd: u32,
        slot: u32,
        args_u32: &[u32],
        args_f32: &[f32],
    ) {
        self.state.stats.live2d_commands_handled += 1;
        match subcmd {
            // Subcmd 2: LOAD_MODELS
            // `slot` = model_count; `args_u32` = [model_ids[mc], tex_group_count (== mc), (tex_cnt, tex_ids[tex_cnt]) * mc]
            2 => {
                let model_count = slot as usize;
                if model_count == 0 || args_u32.len() <= model_count {
                    return;
                }
                self.state.live2d_portraits.clear();
                let mut cursor = model_count;
                let _tex_group_count = args_u32[cursor] as usize;
                cursor += 1;
                for m_idx in 0..model_count {
                    let model_id = args_u32[m_idx] as usize;
                    let tex_ids: Vec<usize> = if cursor < args_u32.len() {
                        let tc = args_u32[cursor] as usize;
                        cursor += 1;
                        let end = (cursor + tc).min(args_u32.len());
                        let ids = args_u32[cursor..end].iter().map(|&v| v as usize).collect();
                        cursor = end;
                        ids
                    } else {
                        Vec::new()
                    };
                    if let Some(actor) = self.load_live2d_actor(m_idx as u32, model_id, &tex_ids) {
                        self.state.live2d_portraits.insert(m_idx as u32, actor);
                    }
                }
            }
            // Subcmd 3: SET_VISIBLE (`args_u32[0] != 0`)
            3 => {
                let visible = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_visible(visible);
                }
            }
            // Subcmd 4: PLAY_MOTION (`args_u32[0]` = index in `live2d_motion`)
            4 => {
                let motion_id = args_u32.first().copied().unwrap_or(0) as usize;
                match self.assets.resolve_live2d_motion(&mut self.vfs, motion_id) {
                    Ok(Some((path, clip))) => {
                        self.state.stats.live2d_motions_loaded += 1;
                        let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                        if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                            let is_idle = name.to_ascii_lowercase().contains("idle");
                            actor.play_motion_clip(motion_id, name, clip, is_idle);
                        }
                    }
                    Ok(None) => {
                        self.state
                            .stats
                            .resolution_errors
                            .push(format!("Live2D motion #{motion_id} not found"));
                    }
                    Err(err) => {
                        self.state
                            .stats
                            .resolution_errors
                            .push(format!("Live2D motion #{motion_id}: {err}"));
                    }
                }
            }
            // Subcmd 5: SET_HINT (O.I.S. tell animation 0..=12)
            5 => {
                let hint_id = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_hint_id(hint_id);
                }
            }
            // Subcmd 6: SET_EXPRESSION (`args_u32[0]` = expr 0..=16, `args_f32[0]` = weight)
            6 => {
                let expr_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_expression_id(expr_id, weight);
                }
            }
            // Subcmd 7: SET_CHARACTER_ID (`args_u32[0]`)
            7 => {
                let char_id = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                }
            }
            // Subcmd 8: SET_POSE (`args_u32[0]` = pose 0..=4, `args_f32[0]` = weight)
            8 => {
                let pose_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_pose_id(pose_id, weight);
                }
            }
            // Subcmd 9: SET_DIRECTION (`args_u32[0]` = 0 front / 1 left / 2 right, `args_f32[0]` = weight)
            9 => {
                let dir_id = args_u32.first().copied().unwrap_or(0);
                let weight = args_f32
                    .first()
                    .copied()
                    .or_else(|| args_u32.get(1).map(|&w| f32::from_bits(w)))
                    .filter(|v| v.is_finite())
                    .unwrap_or(1.0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_direction_id(dir_id, weight);
                }
            }
            // Subcmd 10: SET_BLUSH (`PARAM_TERE`)
            10 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_blush(enabled);
                }
            }
            // Subcmd 11: SET_YANDERE (`PARAM_YAMI`)
            11 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_yandere(enabled);
                }
            }
            // Subcmd 12: SET_POSITION `(x, y)` in `480×272`, optional `duration_ms` at `args_u32[2]`
            12 => {
                if args_f32.len() >= 2 {
                    let dur_ms = args_u32.get(2).copied().unwrap_or(0);
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_position(args_f32[0], args_f32[1], dur_ms);
                    }
                }
            }
            // Subcmd 13: SET_SCALE `(sx, sy)`, optional `duration_ms` at `args_u32[2]`
            13 => {
                if args_f32.len() >= 2 {
                    let dur_ms = args_u32.get(2).copied().unwrap_or(0);
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_scale(args_f32[0], args_f32[1], dur_ms);
                    }
                }
            }
            // Subcmd 14: SET_PIVOT `(px, py)` in `.moc` canvas coordinates
            14 => {
                if args_f32.len() >= 2 {
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_pivot(args_f32[0], args_f32[1]);
                    }
                }
            }
            // Subcmd 16: SET_IDLE_MOTION (`args_u32[0]` = looping idle motion in `live2d_motion`)
            16 => {
                let motion_id = args_u32.first().copied().unwrap_or(0) as usize;
                match self.assets.resolve_live2d_motion(&mut self.vfs, motion_id) {
                    Ok(Some((_path, clip))) => {
                        self.state.stats.live2d_motions_loaded += 1;
                        if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                            actor.set_idle_motion_clip(motion_id, clip);
                        }
                    }
                    Ok(None) => {
                        self.state
                            .stats
                            .resolution_errors
                            .push(format!("Live2D idle motion #{motion_id} not found"));
                    }
                    Err(err) => {
                        self.state
                            .stats
                            .resolution_errors
                            .push(format!("Live2D idle motion #{motion_id}: {err}"));
                    }
                }
            }
            // Subcmd 20: SET_TWO_SHOT_MODE
            20 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.two_shot_mode = enabled;
                }
            }
            // Subcmd 21: SET_TINT `(r, g, b, a)` in `0..=255`
            21 => {
                let r = args_u32.first().copied().unwrap_or(255);
                let g = args_u32.get(1).copied().unwrap_or(255);
                let b = args_u32.get(2).copied().unwrap_or(255);
                let a = args_u32.get(3).copied().unwrap_or(255);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_tint_rgba8(r, g, b, a);
                }
            }
            _ => {}
        }
    }

    fn parse_obj(&mut self, script_id: usize) -> Result<ObjScript> {
        let entry = self
            .resolved_scripts
            .get(script_id)
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?
            .obj_entry
            .clone();
        let raw = self.vfs.read_seekmap_entry(&entry)?;
        Ok(ObjScript::parse(&raw, self.generation)?)
    }

    fn parse_voicepack(&mut self, script_id: usize) -> Result<Option<VoicePack>> {
        let vp_entry = self
            .resolved_scripts
            .get(script_id)
            .and_then(|r| r.voicepack_entry.clone());
        match vp_entry {
            Some(entry) => {
                let raw = self.vfs.read_seekmap_entry(&entry)?;
                Ok(Some(VoicePack::parse(&raw)?))
            }
            None => Ok(None),
        }
    }
}

impl VmHost for SceneHost {
    fn load_script(&mut self, script_id: usize) -> ogw_script::Result<IrScript> {
        if let Some(entry) = self.resolved_scripts.get(script_id) {
            self.current_script_stem = Some(entry.stem.clone());
        }
        if let Some(cached) = self.ir_cache.get(&script_id) {
            return Ok(cached.clone());
        }
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                ))
            })?;
        let obj = self.parse_obj(script_id).map_err(|e| match e {
            EngineError::Script(se) => se,
            EngineError::Vfs(ve) => ScriptError::Vfs(ve),
            other => ScriptError::VmError(other.to_string()),
        })?;
        let ir = IrScript::lower(&obj, Some(script_id), Some(stem));

        // Build O(1) mapping from `insn_index -> voicepack_entry_index` for all voiced lines.
        let mut ord_map = HashMap::new();
        let mut voiced_idx = 0usize;
        for insn in &ir.instructions {
            if let IrOp::ShowDialogue { voice_id, .. } = &insn.op {
                if *voice_id >= 0 {
                    ord_map.insert(insn.source_index, voiced_idx);
                    voiced_idx += 1;
                }
            }
        }
        self.voiced_ordinals.insert(script_id, ord_map);

        // Load companion voicepack lazily per script.
        if !self.voicepack_cache.contains_key(&script_id) {
            match self.parse_voicepack(script_id) {
                Ok(vp) => {
                    self.voicepack_cache.insert(script_id, vp);
                }
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("voicepack for script #{script_id}: {err}"));
                    self.voicepack_cache.insert(script_id, None);
                }
            }
        }

        self.ir_cache.insert(script_id, ir.clone());
        Ok(ir)
    }

    fn on_clear_message(&mut self) {
        self.state.dialogue = None;
    }

    fn on_window_transition(&mut self, open: bool, duration_ms: u32) {
        self.state.window_open = open;
        self.state.window_target_alpha = if open { 1.0 } else { 0.0 };
        if duration_ms == 0 {
            self.state.window_alpha = self.state.window_target_alpha;
            self.state.window_fade_speed = 0.0;
        } else {
            self.state.window_fade_speed = 1000.0 / duration_ms as f32;
        }
    }

    fn on_banner(&mut self, text: &str) {
        self.state.banner_text = Some(text.to_string());
        self.state.banner_remaining_secs = 4.0;
    }

    fn on_chapter_title(&mut self, title: &str) {
        self.state.chapter_title = Some(title.to_string());
        self.state.banner_text = Some(title.to_string());
        self.state.banner_remaining_secs = 3.0;
    }

    fn on_screen_fade(
        &mut self,
        color_idx: i32,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
        mode: i32,
        is_flash: bool,
    ) {
        self.state.screen_overlay.apply(
            color_idx,
            alpha_from,
            alpha_to,
            duration_ms,
            mode,
            is_flash,
        );
    }

    fn on_layer_image(&mut self, cmd: &LayerImageCmd) {
        if cmd.image_id < 0 {
            self.state.layers.remove(&cmd.layer);
            return;
        }
        match self
            .assets
            .resolve_layer_gim(&mut self.vfs, cmd.layer, cmd.image_id)
        {
            Ok(asset) => {
                if asset.is_some() {
                    match cmd.layer {
                        LayerSlot::Background
                        | LayerSlot::BackgroundOverlay
                        | LayerSlot::BackgroundSub => self.state.stats.bg_resolved += 1,
                        LayerSlot::EventCg | LayerSlot::EventCgDiff => {
                            self.state.stats.cg_resolved += 1
                        }
                        LayerSlot::CutIn | LayerSlot::CutInAlt => {
                            self.state.stats.cutin_resolved += 1
                        }
                        LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                            self.state.stats.effect_resolved += 1
                        }
                    }
                }
                let layer_state = VisualLayerState::from_cmd(cmd, asset);
                self.state.layers.insert(cmd.layer, layer_state);
            }
            Err(err) => {
                self.state
                    .stats
                    .resolution_errors
                    .push(format!("layer {:?} img={}: {err}", cmd.layer, cmd.image_id));
            }
        }
    }

    fn on_camera_effect(&mut self, opcode: u16, _mnemonic: &str, words: &[u32]) {
        self.state.camera.apply_effect(opcode, words);
    }

    fn on_portrait(&mut self, op: &PortraitOp) {
        match op {
            PortraitOp::Show {
                slot,
                alpha_from,
                alpha_to,
                duration_ms,
                ..
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.show(*alpha_from, *alpha_to, *duration_ms);
            }
            PortraitOp::Position { slot, x, y } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_position(f32::from(*x), f32::from(*y));
            }
            PortraitOp::Move {
                slot,
                x,
                y,
                duration_ms,
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.move_to(f32::from(*x), f32::from(*y), *duration_ms);
            }
            PortraitOp::Scale { slot, scale_pct } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_scale_pct(*scale_pct);
            }
            PortraitOp::Expression {
                slot,
                expression_id,
            } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.set_expression(&expression_id.to_string());
            }
            PortraitOp::Pose { slot, pose_id } => {
                let p = self.ensure_portrait_loaded(*slot);
                p.pose_id = *pose_id;
            }
            PortraitOp::Hide { slot } => {
                if let Some(p) = self.state.portraits.get_mut(slot) {
                    p.hide();
                }
            }
            PortraitOp::FadeOut {
                slot, duration_ms, ..
            } => {
                if let Some(p) = self.state.portraits.get_mut(slot) {
                    p.fade_out(*duration_ms);
                }
            }
            PortraitOp::Tint { r, g, b } => {
                self.state.portrait_tint = [
                    (f32::from(*r) / 255.0).clamp(0.0, 2.0),
                    (f32::from(*g) / 255.0).clamp(0.0, 2.0),
                    (f32::from(*b) / 255.0).clamp(0.0, 2.0),
                ];
            }
            PortraitOp::Live2d {
                subcmd,
                slot,
                args_u32,
                args_f32,
            } => {
                self.handle_live2d_command(*subcmd, *slot, args_u32, args_f32);
            }
            PortraitOp::MotionPortrait {
                opcode, operands, ..
            } => {
                self.handle_motionportrait_command(*opcode, operands);
            }
            PortraitOp::Sync { .. } => {}
        }
    }

    fn on_play_bgm(&mut self, channel: u8, track_id: u32, volume_pct: u32) {
        let volume = (volume_pct as f32 / 100.0).clamp(0.0, 1.5);
        if self.verify_audio_headers {
            match self.assets.inspect_bgm_header(&self.vfs, channel, track_id) {
                Ok(Some(hdr)) => {
                    self.state.stats.bgm_headers_ok += 1;
                    if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
                        *slot = Some(hdr.track_label);
                    }
                }
                Ok(None) => {}
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("BGM ch={channel} track={track_id}: {err}"));
                }
            }
        } else if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
            *slot = Some(format!("BGM #{track_id}"));
        }
        self.state.audio_cues.push(AudioCue::PlayBgm {
            channel,
            track_id,
            volume,
        });
    }

    fn on_stop_bgm(&mut self, channel: u8, fade_ms: u32) {
        if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
            *slot = None;
        }
        self.state
            .audio_cues
            .push(AudioCue::StopBgm { channel, fade_ms });
    }

    fn on_play_se(&mut self, se_id: u32, volume_pct: u32) {
        let volume = (volume_pct as f32 / 100.0).clamp(0.0, 1.5);
        if self.verify_audio_headers {
            let se_list = self.tables.se_list.as_ref();
            match self.assets.inspect_se_header(&mut self.vfs, se_id, se_list) {
                Ok(Some(hdr)) => {
                    self.state.stats.se_headers_ok += 1;
                    self.state.last_se_label = Some(hdr.track_label);
                }
                Ok(None) => {}
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("SE id={se_id}: {err}"));
                }
            }
        } else {
            let label = self
                .tables
                .se_list
                .as_ref()
                .and_then(|s| s.entries.get(se_id as usize))
                .cloned()
                .unwrap_or_else(|| format!("SE #{se_id}"));
            self.state.last_se_label = Some(label);
        }
        self.state
            .audio_cues
            .push(AudioCue::PlaySe { se_id, volume });
    }

    fn on_stop_se(&mut self, fade_ms: u32) {
        self.state.audio_cues.push(AudioCue::StopSe { fade_ms });
    }

    fn on_play_movie(&mut self, filename: &str, skippable: bool) {
        self.state.movie = Some(MovieHandoff {
            filename: filename.to_string(),
            skippable,
        });
    }

    fn on_game_command(&mut self, _opcode: u16, _mnemonic: &str, _operands: &ObjOperands) {}
}

/// Real-time frame-driven visual novel runtime owning `ScriptVm` + `SceneHost`.
pub struct SceneRuntime {
    vm: ScriptVm,
    host: SceneHost,
    block: RuntimeBlock,
    pub auto_mode: bool,
    pub skip_read_mode: bool,
    pub auto_delay_secs: f32,
    pub ui_hidden: bool,
    pub backlog_open: bool,
    pub backlog_scroll: usize,
    external_voice_rms: f32,
}

impl SceneRuntime {
    /// Opens a `SceneRuntime` over a mounted `MountedVfs`, starting at the disc entry script
    /// (`STARTPOINT` / `AASTARTPOINT`) unless `start_script` overrides it.
    pub fn open(vfs: MountedVfs, start_script: Option<&str>) -> Result<Self> {
        let mut host = SceneHost::open(vfs)?;
        let zz2 = host.zz2().clone();
        let zz3 = host.zz3().clone();
        let mut vm = ScriptVm::new(Some(&zz2), Some(&zz3));

        let initial_id = match start_script {
            Some(query) => host
                .find_script(query)
                .map(|r| r.script_id)
                .ok_or_else(|| {
                    EngineError::Runtime(format!(
                        "script {query:?} not found (available: {})",
                        host.resolved_scripts().len()
                    ))
                })?,
            None => host.entry_script_id(),
        };
        vm.start_script(&mut host, initial_id)?;

        Ok(Self {
            vm,
            host,
            block: RuntimeBlock::Ready,
            auto_mode: false,
            skip_read_mode: false,
            auto_delay_secs: 1.2,
            ui_hidden: false,
            backlog_open: false,
            backlog_scroll: 0,
            external_voice_rms: 0.0,
        })
    }

    pub fn vm(&self) -> &ScriptVm {
        &self.vm
    }

    pub fn host(&self) -> &SceneHost {
        &self.host
    }

    pub fn host_mut(&mut self) -> &mut SceneHost {
        &mut self.host
    }

    pub fn state(&self) -> &SceneState {
        &self.host.state
    }

    pub fn block(&self) -> &RuntimeBlock {
        &self.block
    }

    /// Enables or disables CRI audio header verification during headless smoke tests.
    pub fn set_verify_audio_headers(&mut self, enabled: bool) {
        self.host.verify_audio_headers = enabled;
    }

    /// Feeds live voice PCM RMS (`0.0..=1.0`) from the audio player to blend with `.wav.vol` lip-sync.
    pub fn set_external_voice_rms(&mut self, rms: f32) {
        self.external_voice_rms = rms.clamp(0.0, 1.0);
    }

    /// Returns the most recently reported live voice PCM RMS (`0.0..=1.0`).
    pub fn external_voice_rms(&self) -> f32 {
        self.external_voice_rms
    }

    /// Notifies the runtime whether the audio backend is still actively playing the active voice clip.
    pub fn set_voice_playback_active(&mut self, active: bool) {
        if let Some(ref mut dlg) = self.host.state.dialogue {
            if !active && dlg.voice_elapsed_ms > 50.0 {
                dlg.voice_playing = false;
            }
        }
    }

    /// Drains queued `AudioCue` events emitted during script execution.
    pub fn drain_audio_cues(&mut self) -> Vec<AudioCue> {
        std::mem::take(&mut self.host.state.audio_cues)
    }

    /// Jumps cleanly to a script by numeric ID or stem (e.g. `1`, `AKYO_0000A`, `_0000ESS1`).
    pub fn jump_to_script(&mut self, query: &str) -> Result<()> {
        let script_id = self
            .host
            .find_script(query)
            .map(|r| r.script_id)
            .ok_or_else(|| EngineError::Runtime(format!("script {query:?} not found")))?;
        self.start_script_id(script_id)
    }

    /// Jumps cleanly to `script_id`, resetting transient scene layers/dialogue/prompts.
    pub fn start_script_id(&mut self, script_id: usize) -> Result<()> {
        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.live2d_portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.mp_topics.clear();
        self.host.state.mp_active_slots.clear();
        self.host.pending_mp_blink = None;
        self.host.pending_mp_camera = None;
        self.host.pending_mp_sway = None;
        self.host.state.portrait_tint = [1.0, 1.0, 1.0];
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.camera = CameraState::default();
        self.host.state.dialogue = None;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.host.state.tsukkomi = None;
        self.host.state.movie = None;
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        self.vm.start_script(&mut self.host, script_id)?;
        self.block = RuntimeBlock::Ready;
        Ok(())
    }

    /// Advances the scene runtime by real frame delta-time `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) -> Result<()> {
        let dt = dt_seconds.clamp(0.0, 0.25);

        // 1. Interpolate visual layers, screen fade/flash, camera pan/shake, UI window & banner.
        for layer in self.host.state.layers.values_mut() {
            layer.update(dt);
        }
        self.host.state.screen_overlay.update(dt);
        self.host.state.camera.update(dt);

        if self.host.state.window_fade_speed > 0.0 {
            let target = self.host.state.window_target_alpha;
            let step = self.host.state.window_fade_speed * dt;
            if self.host.state.window_alpha < target {
                self.host.state.window_alpha = (self.host.state.window_alpha + step).min(target);
            } else {
                self.host.state.window_alpha = (self.host.state.window_alpha - step).max(target);
            }
        }

        if self.host.state.banner_remaining_secs > 0.0 {
            self.host.state.banner_remaining_secs =
                (self.host.state.banner_remaining_secs - dt).max(0.0);
            if self.host.state.banner_remaining_secs <= 0.0 {
                self.host.state.banner_text = None;
            }
        }

        // 2. Update portrait animations & audio-synced lip-sync mouth openness.
        let (speaker_slot, mouth_open) = if let Some(ref dlg) = self.host.state.dialogue {
            (
                dlg.speaker_id,
                dlg.sample_mouth_open(self.external_voice_rms),
            )
        } else {
            (-1, 0.0)
        };
        let visible_count = self
            .host
            .state
            .portraits
            .values()
            .filter(|p| p.visible)
            .count();
        for (&slot, portrait) in self.host.state.portraits.iter_mut() {
            let is_speaking = (speaker_slot >= 0 && slot == speaker_slot as u16)
                || (speaker_slot < 0 && visible_count == 1 && portrait.visible);
            portrait.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            portrait.update(dt);
        }

        // Update Live2D portrait actors (`OP 1500`) with audio-synced lip-sync (`PARAM_MOUTH_OPEN_Y`).
        let visible_l2d_count = self
            .host
            .state
            .live2d_portraits
            .values()
            .filter(|p| p.visible)
            .count();
        let target_l2d_slot: Option<u32> = if speaker_slot >= 200 {
            Some((speaker_slot - 200) as u32)
        } else if speaker_slot >= 0 {
            Some(speaker_slot as u32)
        } else {
            None
        };
        let target_l2d_exists =
            target_l2d_slot.is_some_and(|tgt| self.host.state.live2d_portraits.contains_key(&tgt));
        let mut meshes_evaluated = 0usize;
        for (&slot, actor) in self.host.state.live2d_portraits.iter_mut() {
            let is_speaking = match target_l2d_slot {
                Some(tgt) => {
                    tgt == slot || (visible_l2d_count == 1 && actor.visible && !target_l2d_exists)
                }
                None => false,
            };
            actor.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            actor.update(dt);
            if actor.visible && self.host.verify_audio_headers {
                meshes_evaluated += actor.evaluate_meshes_virtual().len();
            }
        }
        self.host.state.stats.live2d_meshes_evaluated += meshes_evaluated;

        // Update active MotionPortrait actor (`OP 800..823`) with audio-synced lip-sync.
        if let Some(ref mut mp_actor) = self.host.state.motion_portrait {
            let is_speaking = mouth_open > 0.001 && mp_actor.instance.visible;
            mp_actor.set_mouth_open(if is_speaking { mouth_open } else { 0.0 });
            mp_actor.update(dt);
            if mp_actor.instance.visible && self.host.verify_audio_headers {
                self.host.state.stats.mp_meshes_evaluated +=
                    mp_actor.evaluate_meshes_virtual().len();
            }
        }

        // 3. Advance blocking timers / presentation state.
        match self.block {
            RuntimeBlock::Wait {
                ref mut remaining_secs,
            } => {
                let speed = if self.skip_read_mode { 8.0 } else { 1.0 };
                *remaining_secs = (*remaining_secs - dt * speed).max(0.0);
                if *remaining_secs <= 0.0 {
                    self.block = RuntimeBlock::Ready;
                }
            }
            RuntimeBlock::Dialogue => {
                if let Some(ref mut dlg) = self.host.state.dialogue {
                    let should_advance = dlg.update(
                        dt,
                        self.auto_mode,
                        self.skip_read_mode,
                        self.auto_delay_secs,
                    );
                    if should_advance {
                        self.block = RuntimeBlock::Ready;
                    }
                } else {
                    self.block = RuntimeBlock::Ready;
                }
            }
            RuntimeBlock::Tsukkomi => {
                let timed_out = if let Some(ref mut tsuk) = self.host.state.tsukkomi {
                    tsuk.remaining_secs = (tsuk.remaining_secs - dt).max(0.0);
                    tsuk.remaining_secs <= 0.0
                } else {
                    false
                };
                if timed_out {
                    self.resolve_tsukkomi(false)?;
                }
            }
            RuntimeBlock::Ready
            | RuntimeBlock::Choice
            | RuntimeBlock::OisChoice
            | RuntimeBlock::Movie
            | RuntimeBlock::Halted => {}
        }

        // 4. Step the ScriptVm when unblocked until the next interactive yield.
        if self.block == RuntimeBlock::Ready {
            self.step_until_blocked(256)?;
        }

        Ok(())
    }

    /// Steps the VM until it hits a blocking yield (Dialogue, Choice, Wait, Movie, Tsukkomi, Halted).
    fn step_until_blocked(&mut self, max_steps: usize) -> Result<()> {
        for _ in 0..max_steps {
            match self.vm.step(&mut self.host)? {
                VmYield::Continue => continue,
                VmYield::Wait { duration_ms } => {
                    if duration_ms > 0 {
                        self.block = RuntimeBlock::Wait {
                            remaining_secs: duration_ms as f32 / 1000.0,
                        };
                        return Ok(());
                    }
                }
                VmYield::Dialogue {
                    script_id,
                    insn_index,
                    global_msg_id,
                    already_read,
                    voice_id,
                    speaker_id,
                    line,
                    auto_wait_ms,
                    is_notice,
                } => {
                    let speaker_name = self.host.resolve_speaker_name(speaker_id, &line);
                    let vp_entry = if voice_id >= 0 {
                        let entry = self.host.lookup_voicepack_entry(script_id, insn_index);
                        if entry.is_some() {
                            self.host.state.stats.voicepack_entries_synced += 1;
                        }
                        if self.host.verify_audio_headers {
                            match self.host.inspect_voice_header(voice_id as u32) {
                                Ok(Some(_)) => self.host.state.stats.voice_headers_ok += 1,
                                Ok(None) => {}
                                Err(err) => {
                                    self.host
                                        .state
                                        .stats
                                        .resolution_errors
                                        .push(format!("Voice id={voice_id}: {err}"));
                                }
                            }
                        }
                        self.host.state.audio_cues.push(AudioCue::PlayVoice {
                            voice_id: voice_id as u32,
                            script_id,
                            insn_index,
                            lip_sync: entry.clone(),
                        });
                        entry
                    } else {
                        self.host.state.audio_cues.push(AudioCue::StopVoice);
                        None
                    };

                    self.host.state.backlog.push_back(BacklogEntry {
                        script_id,
                        insn_index,
                        speaker: speaker_name.clone(),
                        line: line.clone(),
                        voice_id,
                    });
                    while self.host.state.backlog.len() > MAX_BACKLOG_ENTRIES {
                        self.host.state.backlog.pop_front();
                    }

                    self.host.state.dialogue = Some(DialoguePresentation::new(
                        script_id,
                        insn_index,
                        global_msg_id,
                        already_read,
                        voice_id,
                        speaker_id,
                        speaker_name,
                        line,
                        auto_wait_ms,
                        is_notice,
                        vp_entry,
                    ));
                    self.block = RuntimeBlock::Dialogue;
                    return Ok(());
                }
                VmYield::Choice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                    cancel_option,
                    is_debug_menu,
                } => {
                    let visited = global_choice_id
                        .and_then(|cid| self.vm.state().visited_choices.get(&cid))
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<ChoiceItemView> = options
                        .into_iter()
                        .enumerate()
                        .map(|(i, opt)| {
                            let enabled = opt
                                .condition
                                .as_deref()
                                .map(|c| self.vm.eval_choice_condition(c))
                                .unwrap_or(true);
                            ChoiceItemView {
                                index: i,
                                text: clean_choice_label(&opt),
                                target_insn: opt.target_insn,
                                visited: visited.contains(&i),
                                enabled,
                            }
                        })
                        .collect();
                    let cancel_idx = items.len();
                    let cancel_view = cancel_option.map(|c| ChoiceItemView {
                        index: cancel_idx,
                        text: clean_choice_label(&c),
                        target_insn: c.target_insn,
                        visited: visited.contains(&cancel_idx),
                        enabled: true,
                    });
                    let selected = items.iter().position(|o| o.enabled).unwrap_or(0);
                    self.host.state.choice = Some(ChoicePresentation {
                        script_id,
                        insn_index,
                        global_choice_id,
                        is_debug_menu,
                        options: items,
                        cancel_option: cancel_view,
                        selected,
                    });
                    self.block = RuntimeBlock::Choice;
                    return Ok(());
                }
                VmYield::OisChoice {
                    script_id,
                    insn_index,
                    global_choice_id,
                    options,
                } => {
                    let visited = global_choice_id
                        .and_then(|cid| self.vm.state().visited_choices.get(&cid))
                        .cloned()
                        .unwrap_or_default();
                    let items: Vec<OisChoiceItemView> = options
                        .into_iter()
                        .enumerate()
                        .map(|(i, opt): (usize, OisChoiceOption)| OisChoiceItemView {
                            index: i,
                            icon_id: opt.icon_id,
                            style: opt.style,
                            target_insn: opt.target_insn,
                            visited: visited.contains(&i),
                        })
                        .collect();
                    self.host.state.ois_choice = Some(OisChoicePresentation {
                        script_id,
                        insn_index,
                        global_choice_id,
                        options: items,
                        selected: 0,
                    });
                    self.block = RuntimeBlock::OisChoice;
                    return Ok(());
                }
                VmYield::OisTsukkomi {
                    kind,
                    cutin_id,
                    target_hit,
                    target_miss,
                    timeout_ms,
                    rect,
                } => {
                    let (cutin_texture, cutin_asset_path) = match self
                        .host
                        .assets
                        .resolve_tukkomi_gim(&mut self.host.vfs, cutin_id)
                    {
                        Ok(Some(asset)) => {
                            self.host.state.stats.tukkomi_resolved += 1;
                            (Some(asset.layers), Some(asset.path))
                        }
                        Ok(None) => (None, None),
                        Err(err) => {
                            self.host
                                .state
                                .stats
                                .resolution_errors
                                .push(format!("Tukkomi cutin={cutin_id}: {err}"));
                            (None, None)
                        }
                    };
                    let timeout_secs = (timeout_ms.max(1500) as f32) / 1000.0;
                    self.host.state.tsukkomi = Some(TsukkomiPresentation {
                        kind,
                        cutin_id,
                        target_hit,
                        target_miss,
                        timeout_secs,
                        remaining_secs: timeout_secs,
                        rect,
                        cutin_texture,
                        cutin_asset_path,
                    });
                    self.block = RuntimeBlock::Tsukkomi;
                    return Ok(());
                }
                VmYield::Movie {
                    filename,
                    skippable,
                } => {
                    self.host.state.movie = Some(MovieHandoff {
                        filename,
                        skippable,
                    });
                    self.block = RuntimeBlock::Movie;
                    return Ok(());
                }
                VmYield::Halted => {
                    self.block = RuntimeBlock::Halted;
                    return Ok(());
                }
                VmYield::StepLimitReached => return Ok(()),
            }
        }
        Ok(())
    }

    /// Handles player Confirm / Advance input:
    /// - If dialogue typewriter is still revealing, finishes revealing immediately.
    /// - If dialogue is complete, advances to the next script event.
    /// - If a Wait is active, skips the remaining wait.
    /// - If a Choice / O.I.S. Choice is active, confirms the highlighted option.
    /// - If a Tsukkomi prompt is active, triggers a hit.
    /// - If a Movie handoff is active, skips the movie handoff and resumes script execution.
    pub fn advance(&mut self) -> Result<()> {
        if self.ui_hidden {
            self.ui_hidden = false;
            return Ok(());
        }
        if self.backlog_open {
            self.backlog_open = false;
            return Ok(());
        }
        match self.block {
            RuntimeBlock::Dialogue => {
                if let Some(ref mut dlg) = self.host.state.dialogue {
                    if !dlg.is_typewriter_complete() {
                        dlg.reveal_all();
                        return Ok(());
                    }
                }
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::Wait { .. } => {
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::Choice => {
                let sel = self
                    .host
                    .state
                    .choice
                    .as_ref()
                    .map(|c| c.selected)
                    .unwrap_or(0);
                self.choose(sel)
            }
            RuntimeBlock::OisChoice => {
                let sel = self
                    .host
                    .state
                    .ois_choice
                    .as_ref()
                    .map(|c| c.selected)
                    .unwrap_or(0);
                self.choose(sel)
            }
            RuntimeBlock::Tsukkomi => self.resolve_tsukkomi(true),
            RuntimeBlock::Movie => self.skip_movie(),
            RuntimeBlock::Ready => self.step_until_blocked(256),
            RuntimeBlock::Halted => Ok(()),
        }
    }

    /// Selects a choice or O.I.S. choice option index and resumes execution.
    pub fn choose(&mut self, option_index: usize) -> Result<()> {
        self.vm.choose(option_index)?;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Tsukkomi prompt (`hit = true` on click/confirm inside window, `false` on timeout).
    pub fn resolve_tsukkomi(&mut self, hit: bool) -> Result<()> {
        self.vm.resolve_tsukkomi(hit)?;
        self.host.state.tsukkomi = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Checks whether a virtual `480×272` click lands inside the active Tsukkomi hit rectangle.
    pub fn click_tsukkomi_virtual(&mut self, vx: f32, vy: f32) -> Result<bool> {
        let Some(ref tsuk) = self.host.state.tsukkomi else {
            return Ok(false);
        };
        let [rx, ry, rw, rh] = tsuk.rect;
        let hit = if rw > 0 && rh > 0 {
            vx >= rx as f32 && vx <= (rx + rw) as f32 && vy >= ry as f32 && vy <= (ry + rh) as f32
        } else {
            vx >= 0.0
                && vx <= PSP_VIRTUAL_WIDTH as f32
                && vy >= 0.0
                && vy <= PSP_VIRTUAL_HEIGHT as f32
        };
        if hit {
            self.resolve_tsukkomi(true)?;
        }
        Ok(hit)
    }

    /// Completes or skips an active `.pmf` movie handoff and resumes the script.
    pub fn skip_movie(&mut self) -> Result<()> {
        if self.block == RuntimeBlock::Movie {
            self.host.state.movie = None;
            self.block = RuntimeBlock::Ready;
            self.step_until_blocked(256)?;
        }
        Ok(())
    }

    /// Moves choice highlight cursor up/down cleanly.
    pub fn move_choice_selection(&mut self, delta: isize) {
        if let Some(ref mut ch) = self.host.state.choice {
            let total = ch.options.len() + usize::from(ch.cancel_option.is_some());
            if total > 0 {
                let next = (ch.selected as isize + delta).rem_euclid(total as isize) as usize;
                ch.selected = next;
            }
        } else if let Some(ref mut ois) = self.host.state.ois_choice {
            let total = ois.options.len();
            if total > 0 {
                let next = (ois.selected as isize + delta).rem_euclid(total as isize) as usize;
                ois.selected = next;
            }
        }
    }

    pub fn toggle_auto(&mut self) {
        self.auto_mode = !self.auto_mode;
        if self.auto_mode {
            self.skip_read_mode = false;
        }
    }

    pub fn toggle_skip_read(&mut self) {
        self.skip_read_mode = !self.skip_read_mode;
        if self.skip_read_mode {
            self.auto_mode = false;
        }
    }

    pub fn toggle_ui_hidden(&mut self) {
        self.ui_hidden = !self.ui_hidden;
    }

    pub fn toggle_backlog(&mut self) {
        self.backlog_open = !self.backlog_open;
        if self.backlog_open {
            self.backlog_scroll = 0;
        }
    }

    /// Captures a complete serializable `SaveSnapshot` (VM state + visual layers + portraits + backlog).
    pub fn save_snapshot(&self) -> SaveSnapshot {
        let vm_state = self.vm.snapshot();
        let script_name = self
            .host
            .resolved_scripts()
            .get(vm_state.script_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("#{}", vm_state.script_id));
        let (last_speaker, last_dialogue) = self
            .host
            .state
            .dialogue
            .as_ref()
            .map(|d| (d.speaker_name.clone(), d.line.plain_text()))
            .or_else(|| {
                self.host
                    .state
                    .backlog
                    .back()
                    .map(|b| (b.speaker.clone(), b.line.plain_text()))
            })
            .unwrap_or((None, String::new()));

        let scene_layers: BTreeMap<LayerSlot, i32> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .map(|(&k, v)| (k, v.image_id))
            .collect();

        let portraits: Vec<SavedPortraitState> = self
            .host
            .state
            .portraits
            .values()
            .filter(|p| p.visible)
            .map(StaticSpritePortrait::to_saved)
            .collect();

        let live2d_portraits: Vec<SavedLive2dPortraitState> = self
            .host
            .state
            .live2d_portraits
            .values()
            .map(Live2dPortraitActor::to_saved)
            .collect();

        let motion_portrait = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(MotionPortraitActor::to_saved);

        SaveSnapshot {
            schema_version: 1,
            disc_id: self.host.disc_id().to_string(),
            script_name,
            chapter_title: self
                .host
                .state
                .chapter_title
                .clone()
                .or_else(|| vm_state.chapter_title.clone()),
            last_speaker,
            last_dialogue,
            saved_at_unix: SaveSnapshot::now_unix(),
            vm_state,
            scene_layers,
            portraits,
            live2d_portraits,
            motion_portrait,
            portrait_tint: self.host.state.portrait_tint,
            backlog: self.host.state.backlog.iter().cloned().collect(),
        }
    }

    /// Restores a previously saved `SaveSnapshot`, reloading scripts, GIM textures, portraits, and BGM.
    pub fn restore_snapshot(&mut self, snap: SaveSnapshot) -> Result<()> {
        let active_bgm = snap.vm_state.active_bgm;
        self.vm.restore(&mut self.host, snap.vm_state)?;

        self.host.state.layers.clear();
        for (layer, image_id) in snap.scene_layers {
            let cmd = LayerImageCmd {
                layer,
                image_id,
                alpha_from: 255,
                alpha_to: 255,
                duration_ms: 0,
                mode: 0,
                scale_pct: 100,
            };
            self.host.on_layer_image(&cmd);
        }

        self.host.state.portraits.clear();
        self.host.state.portrait_tint = snap.portrait_tint;
        for saved_p in &snap.portraits {
            let mut p = StaticSpritePortrait::from_saved(saved_p);
            if let Ok(Some(asset)) = self
                .host
                .assets
                .resolve_portrait_bundle(&mut self.host.vfs, saved_p.slot)
            {
                p.set_asset(asset.path, asset.layers);
            }
            self.host.state.portraits.insert(saved_p.slot, p);
        }

        self.host.state.live2d_portraits.clear();
        for saved_l2d in &snap.live2d_portraits {
            self.host.restore_live2d_actor(saved_l2d);
        }

        self.host.state.motion_portrait = None;
        if let Some(ref saved_mp) = snap.motion_portrait {
            self.host.restore_motionportrait_actor(saved_mp);
        }

        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.camera = CameraState::default();
        self.host.state.chapter_title = snap.chapter_title;
        self.host.state.dialogue = None;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.host.state.tsukkomi = None;
        self.host.state.movie = None;
        self.host.state.backlog = snap.backlog.into_iter().collect();

        // Re-emit active BGM playback cues
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        for (ch, track) in active_bgm.iter().enumerate() {
            if let Some(tid) = track {
                self.host.on_play_bgm(ch as u8, *tid, 80);
            } else {
                self.host.on_stop_bgm(ch as u8, 0);
            }
        }

        self.block = RuntimeBlock::Ready;
        // Re-step once if a pending branch was active so Choice/OisChoice UI re-populates.
        if self.vm.state().pending_branch.is_some() {
            self.step_until_blocked(4)?;
        }
        Ok(())
    }
}

fn clean_choice_label(opt: &ChoiceOption) -> String {
    opt.text.trim_start_matches('\t').trim().to_string()
}

fn resolve_scripts_from_vfs(
    vfs: &MountedVfs,
    script_list: &ogw_script::ScriptList,
) -> Result<Vec<ResolvedScriptEntry>> {
    let map = vfs
        .seekmap()
        .ok_or_else(|| EngineError::Vfs(ogw_vfs::VfsError::NotFound("seekmap".into())))?;

    let mut obj_by_stem: HashMap<String, ogw_vfs::SeekmapEntry> = HashMap::new();
    let mut vp_by_parent: HashMap<String, ogw_vfs::SeekmapEntry> = HashMap::new();

    for entry in map.leaf_entries() {
        let low = entry.name.to_ascii_lowercase();
        let parent = entry
            .path
            .rsplit_once('/')
            .map(|(p, _)| p.to_ascii_lowercase())
            .unwrap_or_default();

        if low.ends_with(".obj.gz") || low.ends_with(".obj") {
            let mut stem = low
                .strip_suffix(".obj.gz")
                .or_else(|| low.strip_suffix(".obj"))
                .unwrap_or(&low)
                .to_string();
            if let Some(stripped) = stem.strip_prefix("000script") {
                stem = stripped.to_string();
            }
            obj_by_stem.insert(stem, entry.clone());
        } else if low == "001voicepack.gz"
            || low == "001voicepack"
            || (low.ends_with(".dat.gz") && parent.contains("script"))
        {
            vp_by_parent.insert(parent, entry.clone());
        }
    }

    let mut resolved = Vec::with_capacity(script_list.entries.len());
    for s in &script_list.entries {
        let key = s.stem.to_ascii_lowercase();
        let obj_entry = obj_by_stem
            .get(&key)
            .or_else(|| obj_by_stem.get(key.trim_start_matches('_')))
            .cloned()
            .ok_or_else(|| {
                EngineError::Vfs(ogw_vfs::VfsError::NotFound(format!(
                    "script .obj.gz for {} (script_id={})",
                    s.stem, s.script_id
                )))
            })?;

        let parent = obj_entry
            .path
            .rsplit_once('/')
            .map(|(p, _)| p.to_ascii_lowercase())
            .unwrap_or_default();
        let voicepack_entry = vp_by_parent.get(&parent).cloned();

        resolved.push(ResolvedScriptEntry {
            script_id: s.script_id,
            stem: s.stem.clone(),
            obj_entry,
            voicepack_entry,
        });
    }

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::SaveManager;
    use ogw_audio::{build_synthetic_adx, build_synthetic_afs2};
    use ogw_script::build_synthetic_obj;
    use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_synthetic_gim(width: u16, height: u16) -> Vec<u8> {
        let pixel_bytes = usize::from(width) * usize::from(height) * 4;
        let img_data_len = 0x40 + pixel_bytes;
        let img_chunk_size = 16 + img_data_len;
        let pic_chunk_size = 16 + img_chunk_size;
        let root_chunk_size = 16 + pic_chunk_size;

        let mut out = Vec::with_capacity(16 + root_chunk_size);
        out.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");

        let push_chunk = |buf: &mut Vec<u8>, ctype: u16, next: u32, child: u32, data: u32| {
            buf.extend_from_slice(&ctype.to_le_bytes());
            buf.extend_from_slice(&0u16.to_le_bytes());
            buf.extend_from_slice(&next.to_le_bytes());
            buf.extend_from_slice(&child.to_le_bytes());
            buf.extend_from_slice(&data.to_le_bytes());
        };

        push_chunk(&mut out, 0x0002, root_chunk_size as u32, 16, 16);
        push_chunk(&mut out, 0x0003, pic_chunk_size as u32, 16, 16);
        push_chunk(
            &mut out,
            0x0004,
            img_chunk_size as u32,
            img_chunk_size as u32,
            16,
        );

        let mut hdr = [0u8; 0x40];
        hdr[0x00..0x02].copy_from_slice(&48u16.to_le_bytes());
        hdr[0x04..0x06].copy_from_slice(&3u16.to_le_bytes()); // RGBA8888
        hdr[0x06..0x08].copy_from_slice(&0u16.to_le_bytes()); // Linear
        hdr[0x08..0x0A].copy_from_slice(&width.to_le_bytes());
        hdr[0x0A..0x0C].copy_from_slice(&height.to_le_bytes());
        hdr[0x0C..0x0E].copy_from_slice(&32u16.to_le_bytes());
        hdr[0x0E..0x10].copy_from_slice(&4u16.to_le_bytes());
        hdr[0x10..0x12].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x12..0x14].copy_from_slice(&2u16.to_le_bytes());
        hdr[0x18..0x1C].copy_from_slice(&0x30u32.to_le_bytes());
        hdr[0x1C..0x20].copy_from_slice(&0x40u32.to_le_bytes());
        hdr[0x20..0x24].copy_from_slice(&(pixel_bytes as u32).to_le_bytes());
        hdr[0x2A..0x2C].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x2E..0x30].copy_from_slice(&1u16.to_le_bytes());
        hdr[0x30..0x34].copy_from_slice(&0x40u32.to_le_bytes());
        out.extend_from_slice(&hdr);

        for _ in 0..(usize::from(width) * usize::from(height)) {
            out.extend_from_slice(&[64, 128, 220, 255]);
        }
        out
    }

    #[test]
    fn drives_synthetic_scene_with_layers_portraits_lipsync_audio_choices_and_saves() {
        let unique = format!(
            "ogw_scene_runtime_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();

        // Build synthetic GIMs for BG0 and Portrait slot 0 (2-layer GPDA bundle)
        let bg_gim = build_synthetic_gim(16, 16);
        let chara_layer0 = build_synthetic_gim(8, 8);
        let chara_layer1 = build_synthetic_gim(8, 8);
        let chara_bundle =
            build_synthetic_gpda(&[("00.gim", &chara_layer0), ("01.gim", &chara_layer1)]);

        // Build synthetic CRI AWB banks wrapping ADX tracks
        let pcm = vec![1000i16; 128];
        let adx = build_synthetic_adx(
            &pcm,
            1,
            44100,
            Some(ogw_audio::LoopPoints {
                start_sample: 32,
                end_sample: 96,
            }),
            0,
        );
        let bgm_awb = build_synthetic_afs2(&[(0, &adx)], 32);
        let se_awb = build_synthetic_afs2(&[(0, &adx)], 32);
        let voice_awb = build_synthetic_afs2(&[(0, &adx)], 32);
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/se.awb"), &se_awb).unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/voice.awb"), &voice_awb).unwrap();

        // Build script #0:
        // [0] BG_SET img=0 alpha=0->255 dur=500ms
        // [1] CHARA_POS slot=0 (240, 10)
        // [2] CHARA_SHOW slot=0 alpha=0->255 dur=500ms
        // [3] BGM_PLAY track=0 vol=80
        // [4] SE_PLAY id=0 vol=100
        // [5] MSG voice=0 spk=0 "桐乃「テスト《漢字：かんじ》」"
        // [6] CHOICE ("Go" -> @7, "End" -> @8)
        // [7] MOVIE "OP.pmf" skippable=true
        // [8] RETURN
        let mut bg_cmd = Vec::new();
        for w in [0i32, 0, 255, 500, 0, 100] {
            bg_cmd.extend_from_slice(&w.to_le_bytes());
        }
        let mut c_pos = Vec::new();
        c_pos.extend_from_slice(&0u16.to_le_bytes());
        c_pos.extend_from_slice(&240i16.to_le_bytes());
        c_pos.extend_from_slice(&10i16.to_le_bytes());
        let mut c_show = Vec::new();
        c_show.extend_from_slice(&0u16.to_le_bytes());
        c_show.extend_from_slice(&0u32.to_le_bytes());
        c_show.extend_from_slice(&255u32.to_le_bytes());
        c_show.extend_from_slice(&500u32.to_le_bytes());
        c_show.extend_from_slice(&1u32.to_le_bytes());
        let mut bgm_play = Vec::new();
        bgm_play.extend_from_slice(&0i32.to_le_bytes());
        bgm_play.extend_from_slice(&80i32.to_le_bytes());
        let mut se_play = Vec::new();
        se_play.extend_from_slice(&0i32.to_le_bytes());
        se_play.extend_from_slice(&100i32.to_le_bytes());
        let mut msg = vec![0u8];
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed("桐乃「テスト《漢字：かんじ》」"));
        let mut choice = Vec::new();
        choice.extend_from_slice(&2u32.to_le_bytes());
        choice.extend_from_slice(&7u32.to_le_bytes());
        choice.extend_from_slice(&utf16_prefixed("Go"));
        choice.extend_from_slice(&0u32.to_le_bytes());
        choice.extend_from_slice(&8u32.to_le_bytes());
        choice.extend_from_slice(&utf16_prefixed("End"));
        choice.extend_from_slice(&0u32.to_le_bytes());
        let mut movie = utf16_prefixed("OP.pmf");
        movie.extend_from_slice(&1u32.to_le_bytes());

        let obj_bytes = build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[
                (204, &bg_cmd),
                (501, &c_pos),
                (500, &c_show),
                (600, &bgm_play),
                (604, &se_play),
                (100, &msg),
                (103, &choice),
                (706, &movie),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[("TEST_0000.wav.vol", b"1000,1110")]);

        // Pack into INSDIR/RES.DAT
        let mut archive = vec![0u8; 32768];
        archive[2048..2048 + bg_gim.len()].copy_from_slice(&bg_gim);
        archive[4096..4096 + chara_bundle.len()].copy_from_slice(&chara_bundle);
        archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "res.dat 0 32768 0 0 3 \r\n\
             \timage_bg 2048 2048 0 0 1 \r\n\
             \t\tBG00A.gim 2048 {} {} \r\n\
             \timage_charactor 4096 12288 0 0 1 \r\n\
             \t\tKI_00.gim 4096 {} {} \r\n\
             \tscript 16384 16384 0 0 1 \r\n\
             \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
             \t\t\t000 16384 16384 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
             \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
            bg_gim.len(),
            crc32_mpeg2(&bg_gim),
            chara_bundle.len(),
            crc32_mpeg2(&chara_bundle),
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[
            ("scriptname.txt", b"AASTARTPOINT.txt\r\n"),
            ("selist.txt", b"SE000.hca\r\n"),
        ]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&9u32.to_le_bytes());
        let mut z2 = Vec::new();
        z2.extend_from_slice(&1u32.to_le_bytes());
        z2.extend_from_slice(&0u32.to_le_bytes());
        z2.extend_from_slice(&6u32.to_le_bytes());
        z2.extend_from_slice(&0u32.to_le_bytes());
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&5u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        rt.set_verify_audio_headers(true);

        // Step frame 1: lands on Dialogue #5
        rt.update(0.1).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.state().stats.bg_resolved, 1);
        assert_eq!(rt.state().stats.portrait_resolved, 1);
        assert_eq!(rt.state().stats.bgm_headers_ok, 1);
        assert_eq!(rt.state().stats.se_headers_ok, 1);
        assert_eq!(rt.state().stats.voice_headers_ok, 1);
        assert_eq!(rt.state().stats.voicepack_entries_synced, 1);
        assert!(rt.state().stats.resolution_errors.is_empty());

        // Typewriter & fade interpolation + VoicePack lip-sync
        rt.update(0.25).unwrap();
        assert!(rt.state().portraits.get(&0).unwrap().mouth_open > 0.5);
        assert!(rt.state().layers.get(&LayerSlot::Background).unwrap().alpha > 0.4);

        // First advance finishes typewriter, second advances to Choice #6
        rt.advance().unwrap();
        if *rt.block() == RuntimeBlock::Dialogue {
            rt.advance().unwrap();
        }
        assert_eq!(*rt.block(), RuntimeBlock::Choice);

        // Save snapshot at Choice, reload via SaveManager, and verify round-trip
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded.vm_state, snap.vm_state);
        rt.restore_snapshot(loaded).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Choice);

        // Choose option 0 -> Movie "OP.pmf" -> skip -> Halted
        rt.choose(0).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Movie);
        assert_eq!(rt.state().movie.as_ref().unwrap().filename, "OP.pmf");
        rt.skip_movie().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Halted);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn drives_synthetic_op1500_live2d_scene_with_motion_lipsync_and_save_restore() {
        let unique = format!(
            "ogw_live2d_scene_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50569|0000000000000000|0002|G             |",
        )
        .unwrap();
        let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

        let moc_bytes = ogw_live2d::build_synthetic_moc(1280, 1380, ogw_live2d::BlendMode::Alpha);
        let mtn_bytes = b"# Live2D Animator Motion Data\r\n$fps=30\r\nPARAM_ANGLE_X=0,10,20,30\r\nPARAM_ANGLE_Z=0,5,10,15\r\n";
        let tex_gim = build_synthetic_gim(16, 16);

        let build_l2d_cmd = |sub: u32, slot: u32, words: &[u32]| -> Vec<u8> {
            let mut v = Vec::new();
            v.extend_from_slice(&sub.to_le_bytes());
            v.extend_from_slice(&slot.to_le_bytes());
            for &w in words {
                v.extend_from_slice(&w.to_le_bytes());
            }
            v
        };

        let load_cmd = build_l2d_cmd(2, 1, &[0, 1, 1, 0]);
        let pivot_cmd = build_l2d_cmd(14, 0, &[640.0f32.to_bits(), 690.0f32.to_bits()]);
        let scale_cmd = build_l2d_cmd(13, 0, &[0.32f32.to_bits(), 0.32f32.to_bits(), 0]);
        let pos_cmd = build_l2d_cmd(12, 0, &[240.0f32.to_bits(), 100.0f32.to_bits(), 0]);
        let idle_cmd = build_l2d_cmd(16, 0, &[0]);
        let expr_cmd = build_l2d_cmd(6, 0, &[1, 1.0f32.to_bits()]);
        let tint_cmd = build_l2d_cmd(21, 0, &[255, 200, 220, 255]);
        let show_cmd = build_l2d_cmd(3, 0, &[1]);
        let mut msg = vec![0u8];
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&200i16.to_le_bytes()); // Oreimo 2 D2 speaker 200 -> Live2D slot 0
        msg.extend_from_slice(&utf16_prefixed("桐乃「Live2Dテスト！」"));

        let obj_bytes = build_synthetic_obj(
            "2012/05/17 00:00:00",
            &[
                (1500, &load_cmd),
                (1500, &pivot_cmd),
                (1500, &scale_cmd),
                (1500, &pos_cmd),
                (1500, &idle_cmd),
                (1500, &expr_cmd),
                (1500, &tint_cmd),
                (1500, &show_cmd),
                (100, &msg),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[("L2D_0000.wav.vol", b"1000,1111")]);

        let mut archive = vec![0u8; 65536];
        archive[2048..2048 + moc_bytes.len()].copy_from_slice(&moc_bytes);
        archive[8192..8192 + mtn_bytes.len()].copy_from_slice(mtn_bytes);
        archive[12288..12288 + tex_gim.len()].copy_from_slice(&tex_gim);
        archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "res.dat 0 65536 0 0 2 \r\n\
             \tlive2d 2048 14336 0 0 3 \r\n\
             \t\tlive2d_model 2048 6144 0 0 1 \r\n\
             \t\t\ttest.moc 2048 {} {} \r\n\
             \t\tlive2d_motion 8192 4096 0 0 1 \r\n\
             \t\t\tidle.mtn 8192 {} {} \r\n\
             \t\tlive2d_texture 12288 4096 0 0 1 \r\n\
             \t\t\ttex0.gim 12288 {} {} \r\n\
             \tscript 16384 16384 0 0 1 \r\n\
             \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
             \t\t\t000 16384 16384 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
             \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
            moc_bytes.len(),
            crc32_mpeg2(&moc_bytes),
            mtn_bytes.len(),
            crc32_mpeg2(mtn_bytes),
            tex_gim.len(),
            crc32_mpeg2(&tex_gim),
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&10u32.to_le_bytes());
        let mut z2 = Vec::new();
        z2.extend_from_slice(&0u32.to_le_bytes());
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&8u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        rt.set_verify_audio_headers(true);

        rt.update(0.1).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.state().stats.live2d_models_loaded, 1);
        assert_eq!(rt.state().stats.live2d_motions_loaded, 1);
        assert_eq!(rt.state().stats.live2d_textures_loaded, 1);
        assert_eq!(rt.state().stats.live2d_commands_handled, 8);
        assert!(rt.state().stats.resolution_errors.is_empty());

        rt.update(0.1).unwrap();
        assert!(rt.state().stats.live2d_meshes_evaluated >= 2);
        let actor = rt.state().live2d_portraits.get(&0).unwrap();
        assert!(actor.visible);
        assert!(actor.instance.mouth_open() > 0.5);
        assert!((actor.tint[1] - 200.0 / 255.0).abs() < 1e-3);

        // Verify SaveManager JSON snapshot persists & restores Live2D actor cleanly
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        assert_eq!(snap.live2d_portraits.len(), 1);
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded, snap);
        rt.restore_snapshot(loaded).unwrap();
        assert!(rt.state().live2d_portraits.contains_key(&0));
        assert!(rt.state().live2d_portraits.get(&0).unwrap().visible);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn drives_synthetic_op8xx_motionportrait_scene_with_lipsync_and_save_restore() {
        let unique = format!(
            "ogw_mp_scene_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00186|0000000000000000|0001|G             |",
        )
        .unwrap();

        let face_dat = ogw_motionportrait::build_synthetic_itom();
        let zmap_dat = ogw_motionportrait::build_synthetic_zmap();
        let cl_dat = b"backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\nmayu01s.gim,,,,\r\n,,,,\r\nmayu01.gim,,,,\r\nkuti011.gim,kuti012.gim,kuti013.gim,,\r\nhoho.gim,,,,\r\n";
        let face_gim = build_synthetic_gim(16, 16);
        let kuti_gim = build_synthetic_gim(8, 8);

        let pack_i32 =
            |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let pack_i16 =
            |vals: &[i16]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let pack_f32_i32 = |fs: &[f32], is: &[i32]| -> Vec<u8> {
            let mut v: Vec<u8> = fs.iter().flat_map(|x| x.to_le_bytes()).collect();
            v.extend(is.iter().flat_map(|x| x.to_le_bytes()));
            v
        };

        let op816 = pack_i32(&[1500, 3500, 35]);
        let op815 = pack_f32_i32(&[0.8, 0.5, 2.0], &[]);
        let op821 = pack_f32_i32(&[0.01, 0.01], &[]);
        let op800 = pack_i16(&[16, 6, 0, 40, 0, -88, -1, 400, 0, 400]);
        let op807 = pack_i32(&[0]);
        let op822 = pack_i32(&[255]);
        let op820 = pack_i32(&[0]);
        let op813 = pack_f32_i32(&[-1.5, 1.0, 2.0], &[200, 1]);
        let op811 = pack_f32_i32(&[0.02, -0.01, 0.02, -0.01], &[200, 1]);
        let op805 = pack_i32(&[0]);
        // Gen 1.1 OP 100 dialogue: i16 voice_id, i16 speaker_id, utf16_prefixed
        let mut msg = Vec::new();
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&1i16.to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed("大河「モーションポートレートテスト！」"));

        let obj_bytes = build_synthetic_obj(
            "2009/03/23 00:00:00",
            &[
                (816, &op816),
                (815, &op815),
                (821, &op821),
                (800, &op800),
                (807, &op807),
                (822, &op822),
                (820, &op820),
                (813, &op813),
                (811, &op811),
                (805, &op805),
                (100, &msg),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[("", b"1000,1111")]);

        let mut archive = vec![0u8; 98304];
        archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        archive[16384..16384 + face_dat.len()].copy_from_slice(&face_dat);
        archive[36864..36864 + zmap_dat.len()].copy_from_slice(&zmap_dat);
        archive[53248..53248 + cl_dat.len()].copy_from_slice(cl_dat);
        archive[57344..57344 + face_gim.len()].copy_from_slice(&face_gim);
        archive[61440..61440 + kuti_gim.len()].copy_from_slice(&kuti_gim);
        std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();

        let sm_text = format!(
            "resource.dat 0 98304 0 0 1 \r\n\
             \tscript.dat 2048 96256 0 0 1 \r\n\
             \t\t_MP_TIG1.dat 2048 96256 0 0 1 \r\n\
             \t\t\t_MP_TIG1.dat 2048 96256 0 0 3 \r\n\
             \t\t\t\t_MP_TIG1.obj.gz 2048 {} {} \r\n\
             \t\t\t\t_MP_TIG1.dat.gz 8192 {} {} \r\n\
             \t\t\t\t_MP_TIG1.dat 16384 65536 0 0 1 \r\n\
             \t\t\t\t\tMP_TAIGA03.dat 16384 65536 0 0 5 \r\n\
             \t\t\t\t\t\tface.dat 16384 {} {} \r\n\
             \t\t\t\t\t\tzmap.dat 36864 {} {} \r\n\
             \t\t\t\t\t\tchangelist.dat 53248 {} {} \r\n\
             \t\t\t\t\t\tbase.dat 57344 4096 0 0 1 \r\n\
             \t\t\t\t\t\t\tface.gim.gz 57344 {} {} \r\n\
             \t\t\t\t\t\tlayer.dat 61440 4096 0 0 1 \r\n\
             \t\t\t\t\t\t\tkuti013.gim.gz 61440 {} {} \r\n",
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes),
            face_dat.len(),
            crc32_mpeg2(&face_dat),
            zmap_dat.len(),
            crc32_mpeg2(&zmap_dat),
            cl_dat.len(),
            crc32_mpeg2(cl_dat),
            face_gim.len(),
            crc32_mpeg2(&face_gim),
            kuti_gim.len(),
            crc32_mpeg2(&kuti_gim),
        );
        let text_gpda = build_synthetic_gpda(&[
            ("scriptlist.txt.gz", b"_MP_TIG1\r\n"),
            ("scriptname.txt.gz", b"_MP_TIG1.txt\r\n"),
        ]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&12u32.to_le_bytes());
        let mut z2 = Vec::new();
        z2.extend_from_slice(&0u32.to_le_bytes());
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&10u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap.dat", sm_text.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let mut rt = SceneRuntime::open(vfs, Some("_MP_TIG1")).unwrap();
        rt.set_verify_audio_headers(true);

        rt.update(0.1).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.state().stats.mp_models_loaded, 1);
        assert_eq!(rt.state().stats.mp_textures_loaded, 2);
        assert_eq!(rt.state().stats.mp_commands_handled, 10);
        assert!(rt.state().stats.resolution_errors.is_empty());

        rt.update(0.25).unwrap();
        assert!(rt.state().stats.mp_meshes_evaluated >= 2);
        let mp = rt.state().motion_portrait.as_ref().unwrap();
        assert!(mp.instance.visible);
        assert!(mp.in_interactive_block);
        assert!(mp.instance.mouth_open > 0.5);
        assert_eq!(mp.instance.blink_min_ms, 1500);
        assert!((mp.instance.head_pose[0] + 1.5).abs() < 0.05);

        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        assert!(snap.motion_portrait.is_some());
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded, snap);
        rt.restore_snapshot(loaded).unwrap();
        let restored = rt.state().motion_portrait.as_ref().unwrap();
        assert_eq!(restored.bundle_name, "MP_TAIGA03");
        assert!(restored.instance.visible);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&save_dir);
    }
}
