use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use ogw_gfx::{ColorFilterKind, DecodedGim, PostEffectState, TransitionKind};
use ogw_motionportrait::MpEmotionLevel;
use ogw_script::{
    ChoiceOption, DialogueLine, IrOp, IrScript, LayerImageCmd, LayerSlot, ObjOperands, ObjScript,
    OisChoiceOption, PortraitOp, ScriptError, ScriptVm, TextSegment, VmHost, VmYield, VoicePack,
    VoicePackEntry, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{format_disc_id, DiscSlot, EngineGeneration, MountedVfs, MultiDiscMount};
use serde::{Deserialize, Serialize};

use crate::assets::{
    ResolvedAudioHeader, ResolvedAudioTrack, ResolvedGimAsset, SceneAssetResolver,
};
use crate::fingerprint::{EngineError, Result};
use crate::portrait::{
    Live2dPortraitActor, MotionPortraitActor, MpTopicSlot, SavedLive2dPortraitState,
    SavedMotionPortraitState, SavedPortraitState, StaticSpritePortrait,
};
use crate::profile::{
    canonical_series_save_id, PortraitActor, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH,
};
use crate::save::{
    build_dialogue_preview, BacklogEntry, InventoryItem, OreimoDocumentKind, OreimoDocumentPopup,
    SaveSnapshot, SystemSave, TownMapPin, SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH,
};
use crate::script_host::{load_disc_text_tables, DiscTextTables, ResolvedScriptEntry};
use crate::settings::UserSettings;
use crate::translation::{
    apply_translation_overrides, resolve_translation_override_file, ScriptTranslationOverrides,
};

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

/// GPU-accelerated scene transition timer (crossfade, wipes, iris, curtain) driven by
/// `OP 202` and `OP 204..220` background/CG layer transitions.
#[derive(Debug, Clone)]
pub struct SceneTransitionState {
    pub kind: TransitionKind,
    pub progress: f32,
    pub softness: f32,
    pub to_color: bool,
    pub color_rgb: [f32; 3],
    elapsed: f32,
    duration: f32,
    needs_snapshot: bool,
}

impl Default for SceneTransitionState {
    fn default() -> Self {
        Self {
            kind: TransitionKind::None,
            progress: 1.0,
            softness: 0.06,
            to_color: false,
            color_rgb: [0.0, 0.0, 0.0],
            elapsed: 0.0,
            duration: 0.0,
            needs_snapshot: false,
        }
    }
}

impl SceneTransitionState {
    pub fn start(
        &mut self,
        kind: TransitionKind,
        duration_ms: u32,
        to_color: bool,
        color_rgb: [f32; 3],
    ) {
        if kind == TransitionKind::None || duration_ms == 0 {
            self.kind = TransitionKind::None;
            self.progress = 1.0;
            self.elapsed = 0.0;
            self.duration = 0.0;
            self.needs_snapshot = false;
            return;
        }
        self.kind = kind;
        self.progress = 0.0;
        self.elapsed = 0.0;
        self.duration = (duration_ms as f32 / 1000.0).max(0.05);
        self.to_color = to_color;
        self.color_rgb = color_rgb;
        self.needs_snapshot = !to_color;
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if self.duration > 0.0 {
            self.elapsed += dt_seconds.max(0.0);
            self.progress = (self.elapsed / self.duration).clamp(0.0, 1.0);
            if self.progress >= 1.0 {
                self.duration = 0.0;
                self.kind = TransitionKind::None;
            }
        }
    }

    pub fn is_active(&self) -> bool {
        self.kind != TransitionKind::None && self.progress < 0.999
    }

    pub fn take_snapshot_flag(&mut self) -> bool {
        std::mem::take(&mut self.needs_snapshot)
    }
}

/// GPU color-grading post-filter state (sepia, monochrome, mood tint) for flashbacks & dreams.
#[derive(Debug, Clone)]
pub struct ColorGradingState {
    pub kind: ColorFilterKind,
    pub strength: f32,
    pub target_strength: f32,
    pub tint_rgb: [f32; 3],
    pub vignette_strength: f32,
    fade_speed: f32,
}

impl Default for ColorGradingState {
    fn default() -> Self {
        Self {
            kind: ColorFilterKind::None,
            strength: 0.0,
            target_strength: 0.0,
            tint_rgb: [1.0, 1.0, 1.0],
            vignette_strength: 0.0,
            fade_speed: 0.0,
        }
    }
}

impl ColorGradingState {
    pub fn set(
        &mut self,
        kind: ColorFilterKind,
        strength: f32,
        tint_rgb: [f32; 3],
        duration_ms: u32,
    ) {
        self.kind = kind;
        self.tint_rgb = tint_rgb;
        let clamped = strength.clamp(0.0, 1.0);
        self.target_strength = if kind == ColorFilterKind::None {
            0.0
        } else {
            clamped
        };
        if duration_ms == 0 {
            self.strength = self.target_strength;
            self.fade_speed = 0.0;
        } else {
            self.fade_speed = 1000.0 / duration_ms as f32;
        }
    }

    pub fn clear(&mut self, duration_ms: u32) {
        self.target_strength = 0.0;
        self.vignette_strength = 0.0;
        if duration_ms == 0 {
            self.strength = 0.0;
            self.kind = ColorFilterKind::None;
            self.fade_speed = 0.0;
        } else {
            self.fade_speed = 1000.0 / duration_ms as f32;
        }
    }

    pub fn update(&mut self, dt_seconds: f32) {
        if self.fade_speed > 0.0 {
            let step = self.fade_speed * dt_seconds.max(0.0);
            if self.strength < self.target_strength {
                self.strength = (self.strength + step).min(self.target_strength);
            } else {
                self.strength = (self.strength - step).max(self.target_strength);
            }
            if (self.strength - self.target_strength).abs() <= 1e-4 {
                self.strength = self.target_strength;
                self.fade_speed = 0.0;
                if self.strength <= 0.001 {
                    self.kind = ColorFilterKind::None;
                }
            }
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
        let shake = self.shake_delta();
        [self.offset_x + shake[0], self.offset_y + shake[1]]
    }

    /// Returns only the active camera shake delta `[dx, dy]` in virtual `480×272` pixels.
    pub fn shake_delta(&self) -> [f32; 2] {
        if self.shake_remaining > 0.0 {
            let decay = (self.shake_remaining * 3.0).clamp(0.0, 1.0);
            let sx = self.shake_phase.sin() * self.shake_amp_x * decay;
            let sy = (self.shake_phase * 1.37).cos() * self.shake_amp_y * decay;
            [sx, sy]
        } else {
            [0.0, 0.0]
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
    /// Returns `true` when Auto mode, script `mode == 2`, or Skip mode triggers automatic advance.
    pub fn update(
        &mut self,
        dt_seconds: f32,
        auto_mode: bool,
        skip_read_mode: bool,
        skip_unread: bool,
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

        // Skip mode immediately reveals already-read lines (or all lines when `skip_unread == true`).
        if skip_read_mode && (self.already_read || skip_unread) {
            self.reveal_all();
            self.skip_elapsed_secs += dt;
            return self.skip_elapsed_secs >= 0.05;
        }

        if !self.is_typewriter_complete() {
            if self.chars_per_second >= 220.0 {
                self.reveal_all();
            } else {
                self.char_accum += dt * self.chars_per_second;
                let step = self.char_accum.floor() as usize;
                if step > 0 {
                    self.char_accum -= step as f32;
                    self.revealed_chars = (self.revealed_chars + step).min(self.total_chars);
                }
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

/// Active Toradora! Portable! `OP 803` / `OP 804` MotionPortrait conversation topic & intensity menu,
/// backed by `mptable.dat` emotion lookup.
#[derive(Debug, Clone)]
pub struct MpTopicPresentation {
    pub character_key: String,
    pub emotion_level: MpEmotionLevel,
    pub emotion_state_index: usize,
    pub slots: Vec<MpTopicSlot>,
    pub selected_topic: usize,
    /// When `Some(idx)`, shows the intensity/dialogue options of `slots[idx]`;
    /// when `None`, shows the top-level topic cards.
    pub expanded_topic: Option<usize>,
    pub selected_option: usize,
}

/// Result of hit-testing a virtual `480×272` pointer/touch coordinate against Live2D `hit*.txt` masks.
#[derive(Debug, Clone, PartialEq)]
pub struct Live2dHitResult {
    pub slot: u32,
    pub character_id: u32,
    pub mask_name: String,
    pub zone_index: usize,
    pub u: f32,
    pub v: f32,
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
    Wait {
        remaining_secs: f32,
    },
    Dialogue,
    Choice,
    OisChoice,
    Tsukkomi,
    /// Toradora! Portable! `OP 803` / `OP 804` MotionPortrait topic & intensity selector.
    MpTopicMenu,
    /// Oreimo `OP 1600` (Clue/Chat) or `OP 1700` (Mail/BBS) document popup waiting confirmation.
    DocumentPopup,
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
    pub translation_overrides_applied: usize,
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
    pub mp_topic_menu: Option<MpTopicPresentation>,
    pub active_speaker_slots: Vec<u16>,
    pub location_name: Option<String>,
    pub location_bg_id: Option<String>,
    pub calendar_date: Option<(u8, u8, u8)>,
    pub map_pins: Vec<TownMapPin>,
    pub map_event_labels: Vec<String>,
    pub map_overlay_active: bool,
    pub inventory: Vec<InventoryItem>,
    pub ois_active: bool,
    pub last_ois_hit: Option<Live2dHitResult>,
    pub last_ois_hit_remaining_secs: f32,
    pub document_popup: Option<OreimoDocumentPopup>,
    pub unlocked_cgs: BTreeSet<String>,
    pub unlocked_bgms: BTreeSet<String>,
    pub cleared_endings: BTreeSet<String>,
    pub visited_flowchart_nodes: BTreeSet<String>,
    pub portrait_tint: [f32; 3],
    pub screen_overlay: ScreenOverlayState,
    pub scene_transition: SceneTransitionState,
    pub color_grading: ColorGradingState,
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
            mp_topic_menu: None,
            active_speaker_slots: Vec::new(),
            location_name: None,
            location_bg_id: None,
            calendar_date: None,
            map_pins: Vec::new(),
            map_event_labels: Vec::new(),
            map_overlay_active: false,
            inventory: Vec::new(),
            ois_active: false,
            last_ois_hit: None,
            last_ois_hit_remaining_secs: 0.0,
            document_popup: None,
            unlocked_cgs: BTreeSet::new(),
            unlocked_bgms: BTreeSet::new(),
            cleared_endings: BTreeSet::new(),
            visited_flowchart_nodes: BTreeSet::new(),
            portrait_tint: [1.0, 1.0, 1.0],
            screen_overlay: ScreenOverlayState::default(),
            scene_transition: SceneTransitionState::default(),
            color_grading: ColorGradingState::default(),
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

impl SceneState {
    /// Builds the GPU [`PostEffectState`] combining active scene transition, flash, camera shake,
    /// blur vignette, and color-grading filters (sepia, monochrome, mood tint).
    pub fn build_post_effect_state(&self) -> PostEffectState {
        let shake_px = self.camera.shake_delta();
        let shake_uv = [
            shake_px[0] / PSP_VIRTUAL_WIDTH as f32,
            shake_px[1] / PSP_VIRTUAL_HEIGHT as f32,
        ];
        let flash_alpha = if self.screen_overlay.is_flash {
            self.screen_overlay.alpha
        } else {
            0.0
        };
        let vignette = self
            .color_grading
            .vignette_strength
            .max(self.camera.blur_strength * 0.45)
            .clamp(0.0, 1.0);

        PostEffectState {
            transition_kind: self.scene_transition.kind,
            transition_progress: self.scene_transition.progress,
            transition_softness: self.scene_transition.softness,
            transition_to_color: self.scene_transition.to_color,
            transition_color: self.scene_transition.color_rgb,
            flash_color: self.screen_overlay.color_rgb,
            flash_alpha,
            filter_kind: self.color_grading.kind,
            filter_strength: self.color_grading.strength,
            filter_tint: self.color_grading.tint_rgb,
            vignette_strength: vignette,
            shake_offset_uv: shake_uv,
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
    pending_mp_topic_yield: bool,
    pending_document_yield: bool,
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
            pending_mp_topic_yield: false,
            pending_document_yield: false,
            state: SceneState::default(),
            verify_audio_headers: false,
        })
    }

    pub fn vfs(&self) -> &MountedVfs {
        &self.vfs
    }

    /// Pushes a loose-file mod / translation override directory onto the active VFS and clears
    /// cached scripts so translation overrides take effect immediately.
    pub fn push_override_dir(&mut self, dir: PathBuf) {
        self.vfs.push_override_dir(dir);
        self.ir_cache.clear();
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

    /// Returns the first playable story script ID (`1` when script `0` is a debug jump menu
    /// `STARTPOINT`/`AASTARTPOINT`/`_AASTARTPOINT` and script `1` exists, else `entry_script_id()`).
    pub fn first_story_script_id(&self) -> usize {
        let entry = self.entry_script_id();
        if let Some(r) = self.resolved_scripts.get(entry) {
            let up = r.stem.to_ascii_uppercase();
            if matches!(up.as_str(), "STARTPOINT" | "AASTARTPOINT" | "_AASTARTPOINT")
                && self.resolved_scripts.len() > 1
            {
                return 1;
            }
        }
        entry
    }

    /// Parses the raw `.obj` bytecode for `script_id` (used by `FlowchartGraph` and CLI tools).
    pub fn parse_obj_public(&mut self, script_id: usize) -> Result<ObjScript> {
        self.parse_obj(script_id)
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

    pub fn resolve_title_backdrop_asset(&mut self) -> Option<ResolvedGimAsset> {
        self.assets
            .resolve_title_backdrop(&mut self.vfs)
            .ok()
            .flatten()
    }

    pub fn resolve_title_logo_asset(&mut self) -> Option<ResolvedGimAsset> {
        self.assets.resolve_title_logo(&mut self.vfs).ok().flatten()
    }

    pub fn decode_ui_sfx_asset(
        &mut self,
        kind: crate::assets::UiSfxKind,
    ) -> Option<ogw_audio::DecodedAudio> {
        self.assets
            .decode_ui_sfx(&mut self.vfs, kind)
            .ok()
            .flatten()
    }

    pub fn build_gallery_catalog(&mut self) -> crate::gallery::GalleryCatalog {
        crate::gallery::GalleryCatalog::build(&mut self.vfs, &self.assets)
    }

    pub fn resolve_event_cg_asset(&mut self, image_id: i32) -> Option<ResolvedGimAsset> {
        self.assets
            .resolve_layer_gim(&mut self.vfs, LayerSlot::EventCg, image_id)
            .ok()
            .flatten()
    }

    pub fn decode_seekmap_gim_asset(&mut self, path: &str) -> Option<ResolvedGimAsset> {
        self.assets
            .decode_seekmap_gim_path(&mut self.vfs, path)
            .ok()
            .flatten()
    }

    pub fn decode_seekmap_audio_asset(&mut self, path: &str) -> Option<ogw_audio::DecodedAudio> {
        self.assets
            .decode_seekmap_audio_path(&mut self.vfs, path)
            .ok()
            .flatten()
    }

    pub fn assemble_toradora_card_rig(
        &mut self,
        char_id: &str,
    ) -> Option<(
        ogw_motionportrait::MotionPortraitInstance,
        crate::assets::DecodedTextureMap,
    )> {
        let manifest = self.assets.card_manifest()?.clone();
        self.assets
            .assemble_3d_character_rig(&mut self.vfs, &manifest, char_id, 0, 0)
            .ok()
            .flatten()
    }

    pub fn resolve_fmot_asset(&mut self, stem: &str) -> Option<Arc<ogw_motionportrait::FmotClip>> {
        self.assets.resolve_fmot(&mut self.vfs, stem).ok().flatten()
    }

    pub fn resolve_fgeo2_asset(
        &mut self,
        stem: &str,
    ) -> Option<Arc<ogw_motionportrait::Fgeo2Geometry>> {
        self.assets
            .resolve_fgeo2(&mut self.vfs, stem)
            .ok()
            .flatten()
    }

    pub fn load_mp_bundle_by_name_asset(
        &mut self,
        bundle_name: &str,
    ) -> Option<(
        ogw_motionportrait::MpBundleAssets,
        crate::assets::DecodedTextureMap,
    )> {
        self.assets
            .resolve_mp_bundle_by_name(&mut self.vfs, bundle_name)
            .ok()
            .flatten()
    }

    fn take_pending_mp_topic_yield(&mut self) -> bool {
        std::mem::take(&mut self.pending_mp_topic_yield)
    }

    fn take_pending_document_yield(&mut self) -> bool {
        std::mem::take(&mut self.pending_document_yield)
    }

    fn update_location_from_bg_path(&mut self, asset_path: &str) {
        let Some(ref places) = self.tables.place_names else {
            return;
        };
        let fname = asset_path.rsplit('/').next().unwrap_or(asset_path);
        let stem = fname
            .strip_suffix(".gim.gz")
            .or_else(|| fname.strip_suffix(".GIM.GZ"))
            .or_else(|| fname.strip_suffix(".gim"))
            .or_else(|| fname.strip_suffix(".GIM"))
            .unwrap_or(fname);
        if let Some(entry) = places
            .entries
            .iter()
            .find(|p| p.bg_id.eq_ignore_ascii_case(stem))
        {
            self.state.location_bg_id = Some(entry.bg_id.clone());
            self.state.location_name = Some(entry.name.clone());
        }
    }

    fn set_location_by_place_index(&mut self, place_idx: i32) {
        if place_idx < 0 {
            self.state.location_bg_id = None;
            self.state.location_name = None;
            return;
        }
        if let Some(ref places) = self.tables.place_names {
            if let Some(entry) = places.entries.get(place_idx as usize) {
                self.state.location_bg_id = Some(entry.bg_id.clone());
                self.state.location_name = Some(entry.name.clone());
            }
        }
    }

    fn record_toradora_item_event(&mut self, tag: &str) {
        let trimmed = tag.trim();
        let digits: String = trimmed
            .rsplit('_')
            .next()
            .unwrap_or(trimmed)
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let Ok(item_id) = digits.parse::<usize>() else {
            return;
        };
        if self.state.inventory.iter().any(|i| i.item_id == item_id) {
            return;
        }
        let (name, description) = self
            .tables
            .item_list
            .as_ref()
            .and_then(|tbl| tbl.entries.get(item_id))
            .map(|e| (e.name.clone(), e.description.clone()))
            .unwrap_or_else(|| (trimmed.to_string(), String::new()));

        self.state.banner_text = Some(format!("アイテム入手: {name}"));
        self.state.banner_remaining_secs = 3.5;
        self.state.inventory.push(InventoryItem {
            item_id,
            tag: trimmed.to_string(),
            name,
            description,
        });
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
        let mut actor_opt =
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
            };

        // Attach companion animated 3D `.fmdl`+`.fskl`+`.fmot` rig (or instantiate it directly
        // when no 2.5D MP_*.dat bundle exists for this model_id) and attach `.fgeo2` stage prop!
        let bundle_hint = actor_opt.as_ref().map(|a| a.bundle_name.clone());
        if let Ok(Some((rig_name, rig_inst, rig_textures, active_mot))) = self
            .assets
            .resolve_3d_rig_for_mp_model(&mut self.vfs, model_id, bundle_hint.as_deref())
        {
            if let Some(ref mut actor) = actor_opt {
                if actor.active_motion_name.is_none() {
                    actor.active_motion_name = active_mot;
                }
                actor.attach_companion_3d_rig(rig_inst, rig_textures);
            } else {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += rig_textures.len();
                let mut rig_actor =
                    MotionPortraitActor::from_3d_rig(model_id, rig_name, rig_inst, rig_textures);
                rig_actor.active_motion_name = active_mot;
                actor_opt = Some(rig_actor);
            }
        }

        if let Some(ref mut actor) = actor_opt {
            if let Some((prop_name, geo)) =
                self.assets.resolve_default_stage_fgeo2(&mut self.vfs, None)
            {
                actor.set_stage_prop(prop_name, geo);
            }
        }
        actor_opt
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
            // OP 804: MP_SLOT_LIST (count, slot_ids[count]) -> triggers interactive OP 803 topic menu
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
                    actor.active_topic_slots = slots.clone();
                }
                let has_registered = slots.iter().any(|s| self.state.mp_topics.contains_key(s));
                if has_registered {
                    self.pending_mp_topic_yield = true;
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
        self.state
            .visited_flowchart_nodes
            .insert(format!("SCRIPT_{script_id:03}"));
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
        let mut ir = IrScript::lower(&obj, Some(script_id), Some(stem.clone()));

        // Apply optional loose-file script translation overrides (`<override_dir>/<GAME_ID>/translations/<stem>.json`)
        if let Some(tr_path) =
            resolve_translation_override_file(self.vfs.override_dirs(), &self.disc_id, &stem)
        {
            match std::fs::read_to_string(&tr_path)
                .map_err(|e| EngineError::Runtime(e.to_string()))
                .and_then(|json| ScriptTranslationOverrides::from_json_str(&json))
            {
                Ok(overrides) => {
                    let count = apply_translation_overrides(&mut ir, &overrides);
                    self.state.stats.translation_overrides_applied += count;
                }
                Err(err) => {
                    self.state
                        .stats
                        .resolution_errors
                        .push(format!("translation override {}: {err}", tr_path.display()));
                }
            }
        }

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
        // Mode 1..=6 on OP 202 drives GPU wipe / iris / curtain transition against fade color
        if !is_flash && mode > 0 && duration_ms > 0 {
            let kind = TransitionKind::from_script_mode(mode);
            self.state
                .scene_transition
                .start(kind, duration_ms, true, decode_fade_rgb(color_idx));
        }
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
                if let Some(ref resolved) = asset {
                    match cmd.layer {
                        LayerSlot::Background
                        | LayerSlot::BackgroundOverlay
                        | LayerSlot::BackgroundSub => {
                            self.state.stats.bg_resolved += 1;
                            if cmd.layer == LayerSlot::Background {
                                self.update_location_from_bg_path(&resolved.path);
                            }
                        }
                        LayerSlot::EventCg | LayerSlot::EventCgDiff => {
                            self.state.stats.cg_resolved += 1;
                            let cg_key =
                                format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                            self.state.unlocked_cgs.insert(cg_key);
                        }
                        LayerSlot::CutIn | LayerSlot::CutInAlt => {
                            self.state.stats.cutin_resolved += 1
                        }
                        LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                            self.state.stats.effect_resolved += 1
                        }
                    }
                }
                if matches!(
                    cmd.layer,
                    LayerSlot::Background | LayerSlot::EventCg | LayerSlot::EventCgDiff
                ) && cmd.duration_ms > 0
                {
                    let kind = TransitionKind::from_script_mode(cmd.mode);
                    self.state.scene_transition.start(
                        kind,
                        cmd.duration_ms,
                        false,
                        [0.0, 0.0, 0.0],
                    );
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
        match opcode {
            402 => {
                // SCREEN_EFFECT_STOP resets active color-grading filters smoothly
                self.state.color_grading.clear(200);
            }
            403..=405 => {
                // Screen color-grading filter opcodes (0=off, 1=sepia, 2=monochrome, 3=tint)
                let mode = words.first().copied().unwrap_or(0);
                let color_word = words.get(1).copied().unwrap_or(0) as i32;
                let strength_raw = words.get(2).copied().unwrap_or(255);
                let strength = if strength_raw == 0 {
                    1.0
                } else {
                    (strength_raw.min(255) as f32) / 255.0
                };
                let dur_ms = words.get(3).copied().unwrap_or(250).min(5000);
                match mode {
                    0 => self.state.color_grading.clear(dur_ms),
                    1 => self.state.color_grading.set(
                        ColorFilterKind::Sepia,
                        strength,
                        [1.0, 0.9, 0.78],
                        dur_ms,
                    ),
                    2 => self.state.color_grading.set(
                        ColorFilterKind::Monochrome,
                        strength,
                        [1.0, 1.0, 1.0],
                        dur_ms,
                    ),
                    _ => {
                        let tint = if color_word > 1 {
                            decode_fade_rgb(color_word)
                        } else {
                            // Warm sunset/dream default tint
                            [1.05, 0.86, 0.74]
                        };
                        self.state
                            .color_grading
                            .set(ColorFilterKind::Tint, strength, tint, dur_ms);
                    }
                }
            }
            406 => {
                self.state.color_grading.vignette_strength =
                    (self.state.camera.blur_strength * 0.45).clamp(0.0, 1.0);
            }
            _ => {}
        }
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
        let bgm_key = format!("{}:{track_id}", format_disc_id(&self.disc_id));
        self.state.unlocked_bgms.insert(bgm_key);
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

    fn on_game_command(&mut self, opcode: u16, _mnemonic: &str, operands: &ObjOperands) {
        match (opcode, operands) {
            // OP 712: SLOT_MASK — Toradora multi-speaker lip-sync mask `[1, slotA, slotB, ...]`
            // or `[0, -1, ...]` to clear; also supports explicit place_id display when `mode == 2`.
            (712, ObjOperands::FixedI16(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                if mode == 0 {
                    self.state.active_speaker_slots.clear();
                } else if mode == 1 {
                    self.state.active_speaker_slots = vals
                        .iter()
                        .skip(1)
                        .copied()
                        .filter(|&s| s >= 0)
                        .map(|s| s as u16)
                        .collect();
                } else if mode == 2 {
                    if let Some(&place_idx) = vals.get(1) {
                        self.set_location_by_place_index(i32::from(place_idx));
                    }
                }
            }
            // OP 713: PLACE_DISPLAY — explicit `placename.txt.gz` location index (`< 0` clears).
            (713, ObjOperands::FixedI32(vals)) => {
                let place_idx = vals.first().copied().unwrap_or(-1);
                self.set_location_by_place_index(place_idx);
            }
            // OP 900: FLOW_LINK — Toradora flowchart edge visited.
            (900, ObjOperands::DualStringTag { first, second, .. }) => {
                if !first.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(first.trim().to_string());
                }
                if !second.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(second.trim().to_string());
                }
            }
            // OP 901: FLOW_NODE — Toradora flowchart node reached.
            (901, ObjOperands::SingleString { text, .. }) => {
                if !text.trim().is_empty() {
                    self.state
                        .visited_flowchart_nodes
                        .insert(text.trim().to_string());
                }
            }
            // OP 902: FLOW_REQ — Toradora flowchart requirement checkpoint reached.
            (902, ObjOperands::SingleString { text, .. }) => {
                let t = text.trim();
                if let Some(stripped) = t.strip_prefix("RQ_") {
                    if !stripped.is_empty() {
                        self.state
                            .visited_flowchart_nodes
                            .insert(stripped.to_string());
                    }
                }
            }
            // OP 904: ITEM_EVENT — Toradora item acquisition (`D_ITM_NNN` -> `ItemList.csv.gz`).
            (904, ObjOperands::SingleString { text, .. }) => {
                self.record_toradora_item_event(text);
            }
            // OP 1004: SYS_CALENDAR — Toradora calendar date `[period, month, day, ...]`.
            (1004, ObjOperands::FixedI32(vals)) => {
                let period = vals.first().copied().unwrap_or(0).clamp(0, 255) as u8;
                let month = vals.get(1).copied().unwrap_or(0).clamp(0, 12) as u8;
                let day = vals.get(2).copied().unwrap_or(0).clamp(0, 31) as u8;
                if month > 0 && day > 0 {
                    self.state.calendar_date = Some((period, month, day));
                }
            }
            // OP 1005: SYS_ROUTE_FLAG — Toradora route/ending completion flag.
            (1005, ObjOperands::FixedI32(vals)) => {
                if let Some(&flag) = vals.first() {
                    if flag > 0 {
                        self.state
                            .cleared_endings
                            .insert(format!("{}:ROUTE_{flag:03}", format_disc_id(&self.disc_id)));
                    }
                }
            }
            // OP 1100: MAP_COMMIT — activates Toradora town map pin display.
            (1100, _) => {
                self.state.map_overlay_active = !self.state.map_pins.is_empty();
            }
            // OP 1101: MAP_EVENT_LABEL — adds character/event marker on Toradora town map.
            (1101, ObjOperands::SingleString { text, .. }) => {
                if !text.is_empty() && !self.state.map_event_labels.contains(text) {
                    self.state.map_event_labels.push(text.clone());
                }
            }
            // OP 1102: MAP_PIN — places a Toradora town map location pin `(name, x, y)`.
            (1102, ObjOperands::MapLocation { name, x, y }) => {
                if !self
                    .state
                    .map_pins
                    .iter()
                    .any(|p| p.name == *name && p.x == *x && p.y == *y)
                {
                    self.state.map_pins.push(TownMapPin {
                        name: name.clone(),
                        x: *x,
                        y: *y,
                    });
                }
                if !name.is_empty() {
                    self.state.location_name = Some(name.clone());
                }
            }
            // OP 1300: OIS_MODE — Oreimo Interactive System active state.
            (1300, ObjOperands::FixedI32(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                // Mode 0/2/5 configure active O.I.S. topics/prompts; mode 1/3/99 end O.I.S.
                self.state.ois_active = !matches!(mode, 1 | 3 | 99);
            }
            // OP 1600 (OREIMO_CLUE_UI) & OP 1700 (OREIMO_MAIL_UI): Oreimo document popups.
            (1600 | 1700, ObjOperands::OreimoDocumentUi { subcmd, strings }) => {
                let kind = if opcode == 1700 {
                    OreimoDocumentKind::MailBbs
                } else {
                    OreimoDocumentKind::ClueChat
                };
                match *subcmd {
                    0 => {
                        let popup =
                            self.state
                                .document_popup
                                .get_or_insert_with(|| OreimoDocumentPopup {
                                    kind,
                                    visible: true,
                                    title: None,
                                    author: None,
                                    date: None,
                                    lines: Vec::new(),
                                });
                        popup.kind = kind;
                        popup.visible = true;
                        if kind == OreimoDocumentKind::MailBbs {
                            popup.title = None;
                            popup.author = None;
                            popup.date = None;
                            popup.lines.clear();
                        }
                    }
                    1 => {
                        if let Some(ref mut popup) = self.state.document_popup {
                            popup.visible = false;
                        }
                    }
                    2 => {
                        let popup =
                            self.state
                                .document_popup
                                .get_or_insert_with(|| OreimoDocumentPopup {
                                    kind,
                                    visible: true,
                                    title: None,
                                    author: None,
                                    date: None,
                                    lines: Vec::new(),
                                });
                        popup.kind = kind;
                        popup.visible = true;
                        if kind == OreimoDocumentKind::MailBbs && strings.len() >= 4 {
                            popup.title = Some(strings[0].clone());
                            popup.author = Some(strings[1].clone());
                            popup.date = Some(strings[2].clone());
                            popup.lines = strings[3..]
                                .iter()
                                .flat_map(|s| s.split(['\n', '＿']).map(str::to_string))
                                .collect();
                        } else {
                            for s in strings {
                                if !s.is_empty() {
                                    popup.lines.push(s.clone());
                                }
                            }
                        }
                        if !strings.is_empty() {
                            self.pending_document_yield = true;
                        }
                    }
                    3 => {
                        if let Some(ref mut popup) = self.state.document_popup {
                            popup.lines.clear();
                        }
                    }
                    _ => {}
                }
            }
            // OP 1800: OREIMO_SYS_MODE — records reached Oreimo flowchart chapter node ID.
            (1800, ObjOperands::FixedI32(vals)) => {
                if let Some(&cid) = vals.first() {
                    if cid >= 0 {
                        self.state
                            .visited_flowchart_nodes
                            .insert(format!("CH_{cid:03}"));
                    }
                }
            }
            _ => {}
        }
    }
}

/// Real-time frame-driven visual novel runtime owning `ScriptVm` + `SceneHost`
/// with optional multi-disc hot-swap (`MultiDiscMount`) and shared `SystemSave` persistence.
pub struct SceneRuntime {
    vm: ScriptVm,
    host: SceneHost,
    block: RuntimeBlock,
    disc_slots: Vec<DiscSlot>,
    active_disc_index: usize,
    logical_series_id: String,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    pub auto_mode: bool,
    pub skip_read_mode: bool,
    pub skip_unread: bool,
    pub typewriter_chars_per_sec: f32,
    pub auto_delay_secs: f32,
    pub ui_hidden: bool,
    pub backlog_open: bool,
    pub backlog_scroll: usize,
    external_voice_rms: f32,
    play_time_secs: f64,
}

impl SceneRuntime {
    /// Opens a `SceneRuntime` over an owned `MountedVfs`, starting at the disc entry script
    /// (`STARTPOINT` / `AASTARTPOINT`) unless `start_script` overrides it.
    pub fn open(vfs: MountedVfs, start_script: Option<&str>) -> Result<Self> {
        let override_dirs = vfs.override_dirs().to_vec();
        let verify_crc = vfs.verify_crc();
        let host = SceneHost::open(vfs)?;
        let logical_series_id = host
            .tables()
            .envpsp
            .as_ref()
            .and_then(|e| e.multi_disc_save.as_ref())
            .map(|m| format_disc_id(&m.disc1_id))
            .unwrap_or_else(|| canonical_series_save_id(host.disc_id()));
        Self::from_host(
            host,
            Vec::new(),
            0,
            logical_series_id,
            override_dirs,
            verify_crc,
            start_script,
        )
    }

    /// Opens a `SceneRuntime` over a [`MultiDiscMount`] (supporting seamless Disc 1 ↔ Disc 2
    /// hot-swapping under one logical library session, e.g. *Oreimo Tsuzuku*).
    pub fn open_multi_disc(mount: MultiDiscMount, start_script: Option<&str>) -> Result<Self> {
        let slots = mount.discs().to_vec();
        let active_index = mount.active_index();
        let series_id = mount.logical_series_id().to_string();
        let override_dirs = mount.override_dirs().to_vec();
        let verify_crc = mount.verify_crc();
        let host = SceneHost::open(mount.into_active_vfs())?;
        Self::from_host(
            host,
            slots,
            active_index,
            series_id,
            override_dirs,
            verify_crc,
            start_script,
        )
    }

    fn from_host(
        mut host: SceneHost,
        disc_slots: Vec<DiscSlot>,
        active_disc_index: usize,
        logical_series_id: String,
        override_dirs: Vec<PathBuf>,
        verify_crc: bool,
        start_script: Option<&str>,
    ) -> Result<Self> {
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
            disc_slots,
            active_disc_index,
            logical_series_id,
            override_dirs,
            verify_crc,
            auto_mode: false,
            skip_read_mode: false,
            skip_unread: false,
            typewriter_chars_per_sec: 48.0,
            auto_delay_secs: 1.2,
            ui_hidden: false,
            backlog_open: false,
            backlog_scroll: 0,
            external_voice_rms: 0.0,
            play_time_secs: 0.0,
        })
    }

    pub fn play_time_secs(&self) -> u64 {
        self.play_time_secs.max(0.0).floor() as u64
    }

    pub fn reset_play_time(&mut self) {
        self.play_time_secs = 0.0;
    }

    pub fn disc_slots(&self) -> &[DiscSlot] {
        &self.disc_slots
    }

    pub fn disc_count(&self) -> usize {
        self.disc_slots.len().max(1)
    }

    pub fn active_disc_index(&self) -> usize {
        self.active_disc_index
    }

    pub fn can_switch_disc(&self) -> bool {
        self.disc_slots.len() > 1
    }

    pub fn logical_series_id(&self) -> &str {
        &self.logical_series_id
    }

    /// Dynamically adds a loose-file mod / translation override directory at runtime (e.g. Android SAF picker).
    pub fn push_override_dir(&mut self, dir: PathBuf) {
        if !self.override_dirs.iter().any(|p| p == &dir) {
            self.override_dirs.push(dir.clone());
        }
        self.host.push_override_dir(dir);
    }

    /// Dynamically attaches another disc image/folder (e.g. Disc 2 chosen at runtime on Android).
    pub fn attach_disc(&mut self, path: PathBuf) -> Result<usize> {
        let mut mount = MultiDiscMount::open_single(&path, &self.override_dirs, self.verify_crc)?;
        let slot = mount.active_slot().clone();
        if self.disc_slots.is_empty() {
            // Seed slot 0 with the currently mounted disc metadata so slot indices stay consistent.
            self.disc_slots.push(DiscSlot {
                disc_number: 1,
                path: PathBuf::new(),
                disc_id: format_disc_id(self.host.disc_id()),
                title: self
                    .host
                    .tables()
                    .envpsp
                    .as_ref()
                    .map(|e| e.active_title().to_string()),
                generation: self.host.generation(),
                envpsp_flags: self
                    .host
                    .tables()
                    .envpsp
                    .as_ref()
                    .and_then(|e| e.disc_flags),
                partner_disc_ids: Vec::new(),
            });
        }
        if !mount.logical_series_id().is_empty() && mount.logical_series_id() != "UNKNOWN" {
            self.logical_series_id = mount.logical_series_id().to_string();
        }
        let _ = mount.active_vfs_mut();
        self.disc_slots.push(slot);
        Ok(self.disc_slots.len() - 1)
    }

    /// Applies shared cross-disc [`SystemSave`] progress (`global_vars`, current disc's
    /// `zz2.tmp` visited choices, `zz3.tmp` read messages, unlocked CGs/BGMs, and cleared endings).
    pub fn apply_system_save(&mut self, sys: &SystemSave) {
        let disc_id = self.host.disc_id().to_string();
        let vm_state = self.vm.state_mut();
        for (&k, &v) in &sys.global_vars {
            vm_state.global_vars.insert(k, v);
        }
        for (cid, chosen) in sys.visited_choices_for_disc(&disc_id) {
            vm_state
                .visited_choices
                .entry(cid)
                .or_default()
                .extend(chosen);
        }
        vm_state
            .read_messages
            .extend(sys.read_messages_for_disc(&disc_id));

        self.host
            .state
            .unlocked_cgs
            .extend(sys.unlocked_cgs.iter().cloned());
        self.host
            .state
            .unlocked_bgms
            .extend(sys.unlocked_bgms.iter().cloned());
        self.host
            .state
            .cleared_endings
            .extend(sys.cleared_endings.iter().cloned());
        self.host
            .state
            .visited_flowchart_nodes
            .extend(sys.visited_flowchart_nodes_for_disc(&disc_id));
    }

    /// Applies [`UserSettings`] playback preferences (`typewriter_chars_per_sec`, `auto_delay_secs`, `skip_unread`).
    pub fn apply_settings(&mut self, settings: &UserSettings) {
        self.typewriter_chars_per_sec = settings.typewriter_chars_per_sec.clamp(10.0, 240.0);
        self.auto_delay_secs = settings.auto_advance_delay_secs.clamp(0.2, 6.0);
        self.skip_unread = settings.skip_unread;
        if let Some(ref mut dlg) = self.host.state.dialogue {
            dlg.chars_per_second = self.typewriter_chars_per_sec;
        }
    }

    /// Exports an updated [`SystemSave`] merging current global flags, `zz2`/`zz3` progress,
    /// and unlocked CG/BGM/ending flags into `existing` (preserving other discs' data).
    pub fn export_system_save(&self, existing: Option<&SystemSave>) -> SystemSave {
        let mut sys = existing
            .cloned()
            .unwrap_or_else(|| SystemSave::new(&self.logical_series_id));
        if sys.series_id.is_empty() {
            sys.series_id = self.logical_series_id.clone();
        }
        let vm_state = self.vm.state();
        sys.merge_disc_progress(
            self.host.disc_id(),
            &vm_state.global_vars,
            &vm_state.visited_choices,
            &vm_state.read_messages,
        );
        sys.unlocked_cgs
            .extend(self.host.state.unlocked_cgs.iter().cloned());
        sys.unlocked_bgms
            .extend(self.host.state.unlocked_bgms.iter().cloned());
        sys.cleared_endings
            .extend(self.host.state.cleared_endings.iter().cloned());
        sys.merge_flowchart_nodes(
            self.host.disc_id(),
            &self.host.state.visited_flowchart_nodes,
        );
        sys
    }

    /// Hot-swaps seamlessly to another mounted disc (`disc_index`), preserving shared
    /// [`SystemSave`] flags (`global_vars`, `zz2`/`zz3` per disc, unlocked CGs/endings).
    pub fn switch_disc(
        &mut self,
        disc_index: usize,
        start_script: Option<&str>,
        system_save: &mut SystemSave,
    ) -> Result<String> {
        let Some(slot) = self.disc_slots.get(disc_index).cloned() else {
            return Err(EngineError::Runtime(format!(
                "disc index {disc_index} not mounted (count={})",
                self.disc_slots.len()
            )));
        };
        if slot.path.as_os_str().is_empty() {
            return Err(EngineError::Runtime(
                "cannot hot-swap back to a disc without a filesystem path".into(),
            ));
        }

        // Capture current disc's progress into SystemSave before unmounting.
        *system_save = self.export_system_save(Some(system_save));

        let mut vfs = MountedVfs::open(&slot.path)?;
        vfs.set_verify_crc(self.verify_crc);
        for dir in &self.override_dirs {
            vfs.push_override_dir(dir);
        }

        let verify_audio = self.host.verify_audio_headers;
        let mut new_host = SceneHost::open(vfs)?;
        new_host.verify_audio_headers = verify_audio;
        let zz2 = new_host.zz2().clone();
        let zz3 = new_host.zz3().clone();
        let mut new_vm = ScriptVm::new(Some(&zz2), Some(&zz3));

        let initial_id = match start_script {
            Some(query) => new_host
                .find_script(query)
                .map(|r| r.script_id)
                .ok_or_else(|| {
                    EngineError::Runtime(format!(
                        "script {query:?} not found on disc {}",
                        slot.disc_id
                    ))
                })?,
            None => new_host.entry_script_id(),
        };
        new_vm.start_script(&mut new_host, initial_id)?;

        self.host = new_host;
        self.vm = new_vm;
        self.active_disc_index = disc_index;
        self.block = RuntimeBlock::Ready;
        self.backlog_open = false;
        self.backlog_scroll = 0;

        // Re-apply carried-over shared SystemSave onto the newly mounted disc!
        self.apply_system_save(system_save);
        Ok(self.host.disc_id().to_string())
    }

    /// Hot-swaps to the next mounted disc (`Disc 1` ↔ `Disc 2`), persisting `system_save`.
    pub fn switch_next_disc(
        &mut self,
        start_script: Option<&str>,
        system_save: &mut SystemSave,
    ) -> Result<String> {
        if self.disc_slots.len() <= 1 {
            return Err(EngineError::Runtime(
                "only one disc is mounted; pass --disc2 to enable disc switching".into(),
            ));
        }
        let next = (self.active_disc_index + 1) % self.disc_slots.len();
        self.switch_disc(next, start_script, system_save)
    }

    pub fn vm(&self) -> &ScriptVm {
        &self.vm
    }

    pub fn vm_mut(&mut self) -> &mut ScriptVm {
        &mut self.vm
    }

    pub fn vm_mut_global_sentinel(&mut self, var_id: u32, value: i32) {
        self.vm.set_var(ogw_script::VarScope::Global, var_id, value);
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

    /// Jumps cleanly to `(script_id, insn_index)` (used by Route Flowchart node jumps).
    pub fn start_script_at_insn(&mut self, script_id: usize, insn_index: usize) -> Result<()> {
        self.start_script_id(script_id)?;
        if insn_index > 0 {
            self.vm.state_mut().pc = insn_index;
        }
        Ok(())
    }

    /// Launches a standalone `.pmf` cutscene (used by the Extras Movie Theater) via the shared
    /// `RuntimeBlock::Movie` pipeline so Desktop `PmfVideoPlayer` or fallback card handles it.
    pub fn launch_standalone_movie(&mut self, filename: String) {
        self.host.state.movie = Some(MovieHandoff {
            filename,
            skippable: true,
        });
        self.block = RuntimeBlock::Movie;
    }

    /// Jumps cleanly to `script_id`, resetting transient scene layers/dialogue/prompts.
    pub fn start_script_id(&mut self, script_id: usize) -> Result<()> {
        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.live2d_portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.mp_topics.clear();
        self.host.state.mp_active_slots.clear();
        self.host.state.mp_topic_menu = None;
        self.host.state.active_speaker_slots.clear();
        self.host.state.map_pins.clear();
        self.host.state.map_event_labels.clear();
        self.host.state.map_overlay_active = false;
        self.host.state.ois_active = false;
        self.host.state.last_ois_hit = None;
        self.host.state.last_ois_hit_remaining_secs = 0.0;
        self.host.state.document_popup = None;
        self.host.pending_mp_blink = None;
        self.host.pending_mp_camera = None;
        self.host.pending_mp_sway = None;
        self.host.pending_mp_topic_yield = false;
        self.host.pending_document_yield = false;
        self.host.state.portrait_tint = [1.0, 1.0, 1.0];
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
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
        self.play_time_secs += f64::from(dt);

        // 1. Interpolate visual layers, screen fade/flash, GPU transitions, color filters, camera, UI window & banner.
        for layer in self.host.state.layers.values_mut() {
            layer.update(dt);
        }
        self.host.state.screen_overlay.update(dt);
        self.host.state.scene_transition.update(dt);
        self.host.state.color_grading.update(dt);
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
        if self.host.state.last_ois_hit_remaining_secs > 0.0 {
            self.host.state.last_ois_hit_remaining_secs =
                (self.host.state.last_ois_hit_remaining_secs - dt).max(0.0);
            if self.host.state.last_ois_hit_remaining_secs <= 0.0 {
                self.host.state.last_ois_hit = None;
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
        let active_mask = self.host.state.active_speaker_slots.clone();
        for (&slot, portrait) in self.host.state.portraits.iter_mut() {
            let is_speaking = (!active_mask.is_empty() && active_mask.contains(&slot))
                || (speaker_slot >= 0 && slot == speaker_slot as u16)
                || (speaker_slot < 0
                    && active_mask.is_empty()
                    && visible_count == 1
                    && portrait.visible);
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
                    dlg.chars_per_second = self.typewriter_chars_per_sec;
                    let should_advance = dlg.update(
                        dt,
                        self.auto_mode,
                        self.skip_read_mode,
                        self.skip_unread,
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
            | RuntimeBlock::MpTopicMenu
            | RuntimeBlock::DocumentPopup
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
                VmYield::Continue => {
                    if self.host.take_pending_mp_topic_yield() {
                        if let Some(pres) = self.build_mp_topic_presentation() {
                            self.host.state.mp_topic_menu = Some(pres);
                            self.block = RuntimeBlock::MpTopicMenu;
                            return Ok(());
                        }
                    }
                    if self.host.take_pending_document_yield() {
                        self.block = RuntimeBlock::DocumentPopup;
                        return Ok(());
                    }
                    continue;
                }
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

                    let mut dlg = DialoguePresentation::new(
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
                    );
                    dlg.chars_per_second = self.typewriter_chars_per_sec;
                    if self.typewriter_chars_per_sec >= 220.0 {
                        dlg.reveal_all();
                    }
                    self.host.state.dialogue = Some(dlg);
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
                    self.host.state.ois_active = true;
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
            RuntimeBlock::MpTopicMenu => {
                let (expanded, sel_topic, sel_opt) = self
                    .host
                    .state
                    .mp_topic_menu
                    .as_ref()
                    .map(|m| (m.expanded_topic, m.selected_topic, m.selected_option))
                    .unwrap_or((None, 0, 0));
                if let Some(topic_idx) = expanded {
                    self.choose_mp_topic_option(topic_idx, sel_opt)?;
                    Ok(())
                } else {
                    self.expand_mp_topic(sel_topic);
                    Ok(())
                }
            }
            RuntimeBlock::DocumentPopup => {
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::Tsukkomi => self.resolve_tsukkomi(true),
            RuntimeBlock::Movie => self.skip_movie(),
            RuntimeBlock::Ready => self.step_until_blocked(256),
            RuntimeBlock::Halted => Ok(()),
        }
    }

    /// Selects a choice, O.I.S. choice, or Toradora `OP 803` MotionPortrait topic/option index.
    pub fn choose(&mut self, option_index: usize) -> Result<()> {
        if self.block == RuntimeBlock::MpTopicMenu {
            let expanded = self
                .host
                .state
                .mp_topic_menu
                .as_ref()
                .and_then(|m| m.expanded_topic);
            if let Some(topic_idx) = expanded {
                self.choose_mp_topic_option(topic_idx, option_index)?;
                return Ok(());
            } else {
                self.expand_mp_topic(option_index);
                return Ok(());
            }
        }
        self.vm.choose(option_index)?;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    fn build_mp_topic_presentation(&self) -> Option<MpTopicPresentation> {
        let slots: Vec<MpTopicSlot> = self
            .host
            .state
            .mp_active_slots
            .iter()
            .filter_map(|id| self.host.state.mp_topics.get(id).cloned())
            .collect();
        if slots.is_empty() {
            return None;
        }
        let bundle_name = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(|mp| mp.bundle_name.as_str())
            .unwrap_or("MP_TAIGA01");
        let character_key = character_key_for_mp_bundle(bundle_name);
        let mood = self.vm.get_var(ogw_script::VarScope::Local, 197).max(0) as usize;
        let turn = self.vm.get_var(ogw_script::VarScope::Local, 254).max(0) as usize;
        let preset = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(|mp| mp.instance.preset_id)
            .unwrap_or(0);
        let emotion_state_index = mood.saturating_add(turn).saturating_add(preset);
        let emotion_level = self
            .host
            .assets
            .mp_emotion_table()
            .and_then(|t| t.lookup(&character_key, emotion_state_index))
            .unwrap_or(MpEmotionLevel::Joy1);

        Some(MpTopicPresentation {
            character_key,
            emotion_level,
            emotion_state_index,
            slots,
            selected_topic: 0,
            expanded_topic: None,
            selected_option: 0,
        })
    }

    /// Expands a Toradora `OP 803` MotionPortrait topic slot to show its intensity options.
    pub fn expand_mp_topic(&mut self, topic_idx: usize) {
        if let Some(ref mut menu) = self.host.state.mp_topic_menu {
            if topic_idx < menu.slots.len() {
                menu.selected_topic = topic_idx;
                menu.expanded_topic = Some(topic_idx);
                menu.selected_option = 0;
            }
        }
    }

    /// Returns from the Toradora `OP 803` intensity submenu back to the topic list.
    pub fn collapse_mp_topic(&mut self) -> bool {
        if let Some(ref mut menu) = self.host.state.mp_topic_menu {
            if menu.expanded_topic.is_some() {
                menu.expanded_topic = None;
                menu.selected_option = 0;
                return true;
            }
        }
        false
    }

    /// Dispatches a Toradora `OP 803` MotionPortrait `(topic_idx, option_idx)` selection through
    /// `mptable.dat` emotion lookup to its jump target instruction and resumes script execution.
    pub fn choose_mp_topic_option(&mut self, topic_idx: usize, option_idx: usize) -> Result<usize> {
        let Some(menu) = self.host.state.mp_topic_menu.take() else {
            return Err(EngineError::Runtime(
                "no active MotionPortrait topic menu".into(),
            ));
        };
        let Some(slot) = menu.slots.get(topic_idx) else {
            self.host.state.mp_topic_menu = Some(menu);
            return Err(EngineError::Runtime(format!(
                "MP topic index {topic_idx} out of bounds"
            )));
        };
        let Some(opt) = slot
            .options
            .get(option_idx)
            .or_else(|| slot.options.first())
        else {
            self.block = RuntimeBlock::Ready;
            self.step_until_blocked(256)?;
            return Ok(self.vm.state().pc);
        };

        // Look up the target emotion level in `mptable.dat` using `(character_key, state + option_idx)`.
        let emotion = self
            .host
            .assets
            .mp_emotion_table()
            .and_then(|tbl| {
                tbl.lookup(
                    &menu.character_key,
                    menu.emotion_state_index.saturating_add(option_idx),
                )
            })
            .unwrap_or(menu.emotion_level);

        let mut target = opt.emotion_targets[emotion.as_slot_index()] as usize;
        if target == 0 {
            if let Some(&fallback) = opt.emotion_targets.iter().find(|&&t| t > 0) {
                target = fallback as usize;
            }
        }

        if target > 0 {
            self.vm.state_mut().pc = target;
        }
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)?;
        Ok(target)
    }

    /// Hit-tests a virtual `480×272` pointer/touch coordinate against active Live2D portraits
    /// using Oreimo's `hit*.txt` interaction masks (during O.I.S. `OP 130x` scenes).
    pub fn hit_test_live2d_virtual(&mut self, vx: f32, vy: f32) -> Option<Live2dHitResult> {
        // Iterate visible Live2D actors from highest slot (frontmost) to lowest.
        let candidates: Vec<(u32, u32, [f32; 2])> = self
            .host
            .state
            .live2d_portraits
            .iter()
            .rev()
            .filter(|(_, a)| a.visible && a.tint[3] > 0.01)
            .filter_map(|(&slot, actor)| {
                let uv = actor.virtual_to_normalized_uv(vx, vy)?;
                Some((slot, actor.character_id, uv))
            })
            .collect();

        for (slot, char_id, [u, v]) in candidates {
            let masks = self
                .host
                .assets
                .resolve_hit_masks_for_character(&mut self.host.vfs, char_id)
                .ok()?;
            for (zone_index, mask_name, mask) in masks {
                if mask.hit_test_normalized(u, v) {
                    let result = Live2dHitResult {
                        slot,
                        character_id: char_id,
                        mask_name,
                        zone_index,
                        u,
                        v,
                    };
                    // Trigger subtle Live2D O.I.S. feedback reaction on the hit portrait
                    if let Some(actor) = self.host.state.live2d_portraits.get_mut(&slot) {
                        match zone_index {
                            0 => actor.set_blush(true),
                            1 => actor.set_hint_id(3), // MAYU_PIKUPIKU
                            _ => actor.set_hint_id(1), // MESEN_HAZUSHI
                        }
                    }
                    self.host.state.last_ois_hit = Some(result.clone());
                    self.host.state.last_ois_hit_remaining_secs = 2.0;
                    return Some(result);
                }
            }
        }
        None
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
        } else if let Some(ref mut mp) = self.host.state.mp_topic_menu {
            if let Some(topic_idx) = mp.expanded_topic {
                let total = mp.slots.get(topic_idx).map_or(0, |s| s.options.len());
                if total > 0 {
                    let next =
                        (mp.selected_option as isize + delta).rem_euclid(total as isize) as usize;
                    mp.selected_option = next;
                }
            } else {
                let total = mp.slots.len();
                if total > 0 {
                    let next =
                        (mp.selected_topic as isize + delta).rem_euclid(total as isize) as usize;
                    mp.selected_topic = next;
                }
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

        let dialogue_preview = build_dialogue_preview(last_speaker.as_deref(), &last_dialogue);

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
            dialogue_preview,
            play_time_secs: self.play_time_secs(),
            saved_at_unix: SaveSnapshot::now_unix(),
            vm_state,
            scene_layers,
            portraits,
            live2d_portraits,
            motion_portrait,
            portrait_tint: self.host.state.portrait_tint,
            backlog: self.host.state.backlog.iter().cloned().collect(),
            location_name: self.host.state.location_name.clone(),
            location_bg_id: self.host.state.location_bg_id.clone(),
            calendar_date: self.host.state.calendar_date,
            map_pins: self.host.state.map_pins.clone(),
            inventory: self.host.state.inventory.clone(),
            document_popup: self.host.state.document_popup.clone(),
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
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
        self.host.state.camera = CameraState::default();
        self.host.state.chapter_title = snap.chapter_title;
        self.host.state.location_name = snap.location_name;
        self.host.state.location_bg_id = snap.location_bg_id;
        self.host.state.calendar_date = snap.calendar_date;
        self.host.state.map_pins = snap.map_pins;
        self.host.state.map_overlay_active = false;
        self.host.state.inventory = snap.inventory;
        self.host.state.document_popup = snap.document_popup;
        self.host.state.mp_topic_menu = None;
        self.host.state.dialogue = None;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.host.state.tsukkomi = None;
        self.host.state.movie = None;
        self.host.state.backlog = snap.backlog.into_iter().collect();
        self.play_time_secs = snap.play_time_secs as f64;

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

    /// Software-composites a `160×90` RGBA8888 scene thumbnail directly from active layers,
    /// portraits, and screen overlays (used as an instant headless / background-pause fallback
    /// whenever GPU readback isn't available).
    pub fn capture_thumbnail_rgba(&self) -> Vec<u8> {
        let tw = SAVE_THUMB_WIDTH as usize;
        let th = SAVE_THUMB_HEIGHT as usize;
        let mut fb = vec![0u8; tw * th * 4];
        // Deep navy default backdrop
        for px in fb.as_chunks_mut::<4>().0 {
            *px = [14, 18, 30, 255];
        }

        let state = &self.host.state;
        let blit_layer = |fb: &mut [u8],
                          src_w: u32,
                          src_h: u32,
                          src_rgba: &[u8],
                          dest_virtual: [f32; 4],
                          tint: [f32; 4]| {
            if src_w == 0 || src_h == 0 || tint[3] <= 0.005 {
                return;
            }
            let sx_scale = tw as f32 / PSP_VIRTUAL_WIDTH as f32;
            let sy_scale = th as f32 / PSP_VIRTUAL_HEIGHT as f32;
            let dx0 = (dest_virtual[0] * sx_scale).floor().max(0.0) as usize;
            let dy0 = (dest_virtual[1] * sy_scale).floor().max(0.0) as usize;
            let dx1 = ((dest_virtual[0] + dest_virtual[2]) * sx_scale)
                .ceil()
                .clamp(0.0, tw as f32) as usize;
            let dy1 = ((dest_virtual[1] + dest_virtual[3]) * sy_scale)
                .ceil()
                .clamp(0.0, th as f32) as usize;
            if dx1 <= dx0 || dy1 <= dy0 || dest_virtual[2] <= 0.0 || dest_virtual[3] <= 0.0 {
                return;
            }
            for py in dy0..dy1 {
                let vy = (py as f32 + 0.5) / sy_scale;
                let v = ((vy - dest_virtual[1]) / dest_virtual[3]).clamp(0.0, 0.9999);
                let src_y = (v * src_h as f32) as usize;
                for px in dx0..dx1 {
                    let vx = (px as f32 + 0.5) / sx_scale;
                    let u = ((vx - dest_virtual[0]) / dest_virtual[2]).clamp(0.0, 0.9999);
                    let src_x = (u * src_w as f32) as usize;
                    let soff = (src_y * src_w as usize + src_x) * 4;
                    if soff + 3 >= src_rgba.len() {
                        continue;
                    }
                    let sr = (f32::from(src_rgba[soff]) * tint[0]).clamp(0.0, 255.0);
                    let sg = (f32::from(src_rgba[soff + 1]) * tint[1]).clamp(0.0, 255.0);
                    let sb = (f32::from(src_rgba[soff + 2]) * tint[2]).clamp(0.0, 255.0);
                    let sa = ((f32::from(src_rgba[soff + 3]) / 255.0) * tint[3]).clamp(0.0, 1.0);
                    let doff = (py * tw + px) * 4;
                    let inv = 1.0 - sa;
                    fb[doff] = (sr * sa + f32::from(fb[doff]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 1] =
                        (sg * sa + f32::from(fb[doff + 1]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 2] =
                        (sb * sa + f32::from(fb[doff + 2]) * inv).clamp(0.0, 255.0) as u8;
                    fb[doff + 3] = 255;
                }
            }
        };

        // 1. Background & Event CG layers
        for slot in [
            LayerSlot::Background,
            LayerSlot::BackgroundOverlay,
            LayerSlot::BackgroundSub,
            LayerSlot::EventCg,
            LayerSlot::EventCgDiff,
        ] {
            if let Some(layer) = state.layers.get(&slot) {
                if layer.visible && layer.alpha > 0.005 {
                    if let Some(img) = layer.textures.as_ref().and_then(|t| t.first()) {
                        let w = PSP_VIRTUAL_WIDTH as f32 * layer.scale;
                        let h = PSP_VIRTUAL_HEIGHT as f32 * layer.scale;
                        let x = (PSP_VIRTUAL_WIDTH as f32 - w) * 0.5;
                        let y = (PSP_VIRTUAL_HEIGHT as f32 - h) * 0.5;
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            [x, y, w, h],
                            [1.0, 1.0, 1.0, layer.alpha],
                        );
                    }
                }
            }
        }

        // 2. Static character portraits
        let tint = state.portrait_tint;
        for portrait in state.portraits.values() {
            if !portrait.visible || portrait.alpha <= 0.005 {
                continue;
            }
            if let Some(ref layers) = portrait.layers {
                for lidx in portrait.active_layer_indices() {
                    if let Some(img) = layers.get(lidx) {
                        let rect = portrait.dest_rect_virtual(img.width, img.height);
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            rect,
                            [tint[0], tint[1], tint[2], portrait.alpha],
                        );
                    }
                }
            }
        }

        // 3. Foreground Cut-Ins / Effect overlays
        for slot in [
            LayerSlot::CutIn,
            LayerSlot::CutInAlt,
            LayerSlot::EffectOverlay,
        ] {
            if let Some(layer) = state.layers.get(&slot) {
                if layer.visible && layer.alpha > 0.005 {
                    if let Some(img) = layer.textures.as_ref().and_then(|t| t.first()) {
                        let w = PSP_VIRTUAL_WIDTH as f32 * layer.scale;
                        let h = PSP_VIRTUAL_HEIGHT as f32 * layer.scale;
                        let x = (PSP_VIRTUAL_WIDTH as f32 - w) * 0.5;
                        let y = (PSP_VIRTUAL_HEIGHT as f32 - h) * 0.5;
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            [x, y, w, h],
                            [1.0, 1.0, 1.0, layer.alpha],
                        );
                    }
                }
            }
        }

        // 4. Screen fade/flash overlay tint
        if state.screen_overlay.alpha > 0.005 {
            let a = state.screen_overlay.alpha.clamp(0.0, 1.0);
            let inv = 1.0 - a;
            let [r, g, b] = state.screen_overlay.color_rgb;
            for px in fb.as_chunks_mut::<4>().0 {
                px[0] = (r * 255.0 * a + f32::from(px[0]) * inv).clamp(0.0, 255.0) as u8;
                px[1] = (g * 255.0 * a + f32::from(px[1]) * inv).clamp(0.0, 255.0) as u8;
                px[2] = (b * 255.0 * a + f32::from(px[2]) * inv).clamp(0.0, 255.0) as u8;
                px[3] = 255;
            }
        }

        fb
    }
}

fn clean_choice_label(opt: &ChoiceOption) -> String {
    opt.text.trim_start_matches('\t').trim().to_string()
}

/// Derives the `mptable.dat.gz` character CSV key from a MotionPortrait bundle name
/// (e.g. `"MP_AMI_TIWAWA00"` -> `"ami_tiwawa"`, `"MP_TAIGA03"` -> `"taiga"`).
pub fn character_key_for_mp_bundle(bundle_name: &str) -> String {
    let low = bundle_name.trim().to_ascii_lowercase();
    let stripped = low.strip_prefix("mp_").unwrap_or(&low);
    let no_digits = stripped.trim_end_matches(|c: char| c.is_ascii_digit());
    let clean = no_digits.trim_end_matches('_');
    if clean.is_empty() {
        "taiga".to_string()
    } else {
        clean.to_string()
    }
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

    #[test]
    fn drives_toradora_op803_topic_emotion_routing_location_and_inventory() {
        let unique = format!(
            "ogw_td_m6_test_{}_{}",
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
        let cl_dat = b"backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\nkuti011.gim,,,,\r\n,,,,\r\n";
        let face_gim = build_synthetic_gim(16, 16);

        // Build mptable.dat (taiga.csv: index 0 = 喜① [slot 0], index 1 = 怒② [slot 3])
        let (taiga_csv, _, _) = encoding_rs::SHIFT_JIS.encode("喜①\r\n怒②\r\n哀①\r\n楽②\r\n");
        let mptable_gpda = build_synthetic_gpda(&[("taiga.csv", taiga_csv.as_ref())]);

        let (place_sjis, _, _) =
            encoding_rs::SHIFT_JIS.encode("BG007,２年Ｃ組教室,360,150,120,30,\r\n");
        let (item_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("木刀,手乗りタイガーの愛用品\r\n");

        let pack_i32 =
            |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let pack_i16 =
            |vals: &[i16]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };

        // OP 803: slot=0, entry_count=2, title="見つめる"
        // Option 0 ("熱く見つめる"): slot 0 (喜①) -> @9, slot 3 (怒②) -> @10
        // Option 1 ("そっと見つめる"): slot 0 (喜①) -> @9, slot 3 (怒②) -> @10
        let mut op803 = Vec::new();
        op803.extend_from_slice(&0u32.to_le_bytes());
        op803.extend_from_slice(&2u32.to_le_bytes());
        op803.extend_from_slice(&utf16_prefixed("見つめる"));
        for label in ["熱く見つめる", "そっと見つめる"] {
            op803.extend_from_slice(&utf16_prefixed(label));
            op803.extend_from_slice(&0u32.to_le_bytes()); // flag
            let targets: [u32; 8] = [9, 9, 9, 10, 9, 9, 9, 9];
            for t in targets {
                op803.extend_from_slice(&t.to_le_bytes());
            }
        }

        let op1004 = pack_i32(&[1, 12, 30]); // Calendar 12/30
        let op713 = pack_i32(&[0]); // Place index 0 -> ２年Ｃ組教室
        let op712 = pack_i16(&[1, 10, 20, -1, -1, -1]); // Multi-speaker mask
        let op904 = utf16_prefixed("D_ITM_000"); // Acquire item #0 (木刀)
        let mut op1102 = utf16_prefixed("駅前");
        op1102.extend_from_slice(&144i32.to_le_bytes());
        op1102.extend_from_slice(&82i32.to_le_bytes());
        let op1100 = pack_i32(&[0]);
        let op800 = pack_i16(&[16, 1, 0, 40, 0, -88, -1, 400, 0, 400]); // MP_TAIGA03
        let op804 = pack_i32(&[1, 0]); // Present slot 0

        let mut msg_joy = Vec::new();
        msg_joy.extend_from_slice(&(-1i16).to_le_bytes());
        msg_joy.extend_from_slice(&(-1i16).to_le_bytes());
        msg_joy.extend_from_slice(&utf16_prefixed("大河「喜①ルート！」"));

        let mut msg_anger = Vec::new();
        msg_anger.extend_from_slice(&(-1i16).to_le_bytes());
        msg_anger.extend_from_slice(&(-1i16).to_le_bytes());
        msg_anger.extend_from_slice(&utf16_prefixed("大河「怒②ルート！」"));

        let obj_bytes = build_synthetic_obj(
            "2009/03/23 00:00:00",
            &[
                (803, &op803),     // 0
                (1004, &op1004),   // 1
                (713, &op713),     // 2
                (712, &op712),     // 3
                (904, &op904),     // 4
                (1102, &op1102),   // 5
                (1100, &op1100),   // 6
                (800, &op800),     // 7
                (804, &op804),     // 8 -> yields MpTopicMenu!
                (100, &msg_joy),   // 9
                (100, &msg_anger), // 10
                (705, &[0; 4]),    // 11
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[]);

        let mut archive = vec![0u8; 98304];
        archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        archive[16384..16384 + face_dat.len()].copy_from_slice(&face_dat);
        archive[36864..36864 + zmap_dat.len()].copy_from_slice(&zmap_dat);
        archive[53248..53248 + cl_dat.len()].copy_from_slice(cl_dat);
        archive[57344..57344 + face_gim.len()].copy_from_slice(&face_gim);
        std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();

        let sm_text = format!(
            "resource.dat 0 98304 0 0 1 \r\n\
             \tscript.dat 2048 96256 0 0 1 \r\n\
             \t\t_MP_TIG1.dat 2048 96256 0 0 1 \r\n\
             \t\t\t_MP_TIG1.dat 2048 96256 0 0 3 \r\n\
             \t\t\t\t_MP_TIG1.obj.gz 2048 {} {} \r\n\
             \t\t\t\t_MP_TIG1.dat.gz 8192 {} {} \r\n\
             \t\t\t\t_MP_TIG1.dat 16384 65536 0 0 1 \r\n\
             \t\t\t\t\tMP_TAIGA03.dat 16384 65536 0 0 4 \r\n\
             \t\t\t\t\t\tface.dat 16384 {} {} \r\n\
             \t\t\t\t\t\tzmap.dat 36864 {} {} \r\n\
             \t\t\t\t\t\tchangelist.dat 53248 {} {} \r\n\
             \t\t\t\t\t\tbase.dat 57344 4096 0 0 1 \r\n\
             \t\t\t\t\t\t\tface.gim.gz 57344 {} {} \r\n",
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
        );
        let text_gpda = build_synthetic_gpda(&[
            ("scriptlist.txt.gz", b"_MP_TIG1\r\n"),
            ("scriptname.txt.gz", b"_MP_TIG1.txt\r\n"),
            ("placename.txt.gz", place_sjis.as_ref()),
            ("ItemList.csv.gz", item_sjis.as_ref()),
            ("mptable.dat.gz", &mptable_gpda),
        ]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&12u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&2u32.to_le_bytes());
        for insn in [9u32, 10u32] {
            z3.extend_from_slice(&0u32.to_le_bytes());
            z3.extend_from_slice(&insn.to_le_bytes());
        }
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
        rt.update(0.05).unwrap();

        // Stopped cleanly at OP 804 interactive MotionPortrait topic menu
        assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
        assert_eq!(rt.state().calendar_date, Some((1, 12, 30)));
        assert_eq!(rt.state().active_speaker_slots, vec![10, 20]);
        assert_eq!(rt.state().inventory.len(), 1);
        assert_eq!(rt.state().inventory[0].name, "木刀");
        assert_eq!(rt.state().map_pins.len(), 1);
        assert_eq!(rt.state().map_pins[0].name, "駅前");
        assert!(rt.state().map_overlay_active);

        let menu = rt.state().mp_topic_menu.as_ref().unwrap();
        assert_eq!(menu.character_key, "taiga");
        assert_eq!(menu.emotion_level, MpEmotionLevel::Joy1);
        assert_eq!(menu.slots.len(), 1);
        assert_eq!(menu.slots[0].title, "見つめる");

        // Expand topic 0 and pick intensity option 1 -> state_index(0) + option(1) = 1 -> 怒② (slot 3 -> @10!)
        rt.expand_mp_topic(0);
        let jumped = rt.choose_mp_topic_option(0, 1).unwrap();
        assert_eq!(jumped, 10);
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert!(rt
            .state()
            .dialogue
            .as_ref()
            .unwrap()
            .line
            .plain_text()
            .contains("怒②ルート"));

        // SaveSnapshot round-trips Toradora location, calendar, map pins, and inventory cleanly
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded.calendar_date, Some((1, 12, 30)));
        assert_eq!(loaded.inventory.len(), 1);
        assert_eq!(loaded.inventory[0].name, "木刀");
        rt.restore_snapshot(loaded).unwrap();
        assert_eq!(rt.state().inventory[0].name, "木刀");
        assert_eq!(rt.state().map_pins[0].name, "駅前");

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn drives_oreimo_ois_hit_mask_and_op1600_op1700_document_popups() {
        let unique = format!(
            "ogw_oreimo_m6_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();
        let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

        let moc_bytes = ogw_live2d::build_synthetic_moc(1000, 1000, ogw_live2d::BlendMode::Alpha);
        let tex_gim = build_synthetic_gim(16, 16);
        let hit_txt = b"0000\r\n0110\r\n0110\r\n0000\r\n";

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
        let pivot_cmd = build_l2d_cmd(14, 0, &[500.0f32.to_bits(), 500.0f32.to_bits()]);
        let scale_cmd = build_l2d_cmd(13, 0, &[0.20f32.to_bits(), 0.20f32.to_bits(), 0]);
        let pos_cmd = build_l2d_cmd(12, 0, &[240.0f32.to_bits(), 136.0f32.to_bits(), 0]);
        let show_cmd = build_l2d_cmd(3, 0, &[1]);

        let ois_mode = [0i32, 63]
            .iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        let doc_open = 0u32.to_le_bytes().to_vec();
        let mut doc_clue = 2u32.to_le_bytes().to_vec();
        doc_clue.extend_from_slice(&utf16_prefixed("ＤＶＤの持ち主は桐乃"));
        let doc_close = 1u32.to_le_bytes().to_vec();

        let mut doc_mail = 2u32.to_le_bytes().to_vec();
        for s in ["件名テスト", "黒猫", "2010年7月20日", "本文です"] {
            doc_mail.extend_from_slice(&utf16_prefixed(s));
        }

        let obj_bytes = build_synthetic_obj(
            "2012/05/17 00:00:00",
            &[
                (1500, &load_cmd),
                (1500, &pivot_cmd),
                (1500, &scale_cmd),
                (1500, &pos_cmd),
                (1500, &show_cmd),
                (1300, &ois_mode),
                (1600, &doc_open),
                (1600, &doc_clue),
                (1600, &doc_close),
                (1700, &doc_open),
                (1700, &doc_mail),
                (1700, &doc_close),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[]);

        let mut archive = vec![0u8; 65536];
        archive[2048..2048 + moc_bytes.len()].copy_from_slice(&moc_bytes);
        archive[8192..8192 + tex_gim.len()].copy_from_slice(&tex_gim);
        archive[12288..12288 + hit_txt.len()].copy_from_slice(hit_txt);
        archive[16384..16384 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[24576..24576 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "res.dat 0 65536 0 0 3 \r\n\
             \tlive2d 2048 10240 0 0 2 \r\n\
             \t\tlive2d_model 2048 6144 0 0 1 \r\n\
             \t\t\tkirino.moc 2048 {} {} \r\n\
             \t\tlive2d_texture 8192 4096 0 0 1 \r\n\
             \t\t\ttex0.gim 8192 {} {} \r\n\
             \timage_block 12288 4096 0 0 1 \r\n\
             \t\tblock_data 12288 4096 0 0 1 \r\n\
             \t\t\thit00.txt 12288 {} {} \r\n\
             \tscript 16384 16384 0 0 1 \r\n\
             \t\tAASTARTPOINT 16384 16384 0 0 1 \r\n\
             \t\t\t000 16384 16384 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 16384 {} {} \r\n\
             \t\t\t\t001voicepack.gz 24576 {} {} \r\n",
            moc_bytes.len(),
            crc32_mpeg2(&moc_bytes),
            tex_gim.len(),
            crc32_mpeg2(&tex_gim),
            hit_txt.len(),
            crc32_mpeg2(hit_txt),
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&13u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let z3 = 0u32.to_le_bytes().to_vec();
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

        // Step 1: stops at OP 1600 Clue popup
        rt.update(0.05).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
        assert!(rt.state().ois_active);
        let popup = rt.state().document_popup.as_ref().unwrap();
        assert!(popup.visible);
        assert_eq!(popup.kind, OreimoDocumentKind::ClueChat);
        assert_eq!(popup.lines, vec!["ＤＶＤの持ち主は桐乃"]);

        // Test Live2D hit*.txt hit-testing: center (240, 136) maps to (u=0.5, v=0.5) -> HIT!
        let hit = rt.hit_test_live2d_virtual(240.0, 136.0).unwrap();
        assert_eq!(hit.mask_name, "hit00.txt");
        assert_eq!(hit.zone_index, 0);
        assert!(rt.state().live2d_portraits.get(&0).unwrap().blush);
        // Edge corner (145, 45) maps to (u~0.025, v~0.045) -> MISS!
        assert!(rt.hit_test_live2d_virtual(145.0, 45.0).is_none());

        // Advance past Clue popup -> OP 1700 Mail/BBS popup
        rt.advance().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
        let mail = rt.state().document_popup.as_ref().unwrap();
        assert!(mail.visible);
        assert_eq!(mail.kind, OreimoDocumentKind::MailBbs);
        assert_eq!(mail.title.as_deref(), Some("件名テスト"));
        assert_eq!(mail.author.as_deref(), Some("黒猫"));
        assert_eq!(mail.date.as_deref(), Some("2010年7月20日"));
        assert_eq!(mail.lines, vec!["本文です"]);

        // Advance past Mail popup -> closes & halts
        rt.advance().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Halted);
        assert!(!rt.state().document_popup.as_ref().unwrap().visible);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn hot_swaps_multi_disc_preserving_shared_system_save() {
        let base = std::env::temp_dir().join(format!(
            "ogw_multidisc_runtime_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let save_dir = base.join("saves");
        let d1 = base.join("disc1");
        let d2 = base.join("disc2");

        let build_disc =
            |root: &std::path::Path, disc_num: u8, g_var: u32, g_val: i32, line: &str| {
                std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
                std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
                let (disc_id, flags) = if disc_num == 1 {
                    ("NPJH-50568", [1u8, 0u8])
                } else {
                    ("NPJH-50569", [0u8, 1u8])
                };
                let active_no_dash = disc_id.replace('-', "");
                std::fs::write(
                    root.join("UMD_DATA.BIN"),
                    format!("{disc_id}|0000000000000000|0001|G             |"),
                )
                .unwrap();
                std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

                let mut env = Vec::new();
                env.extend_from_slice(&1u16.to_le_bytes());
                env.extend_from_slice(&flags);
                for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
                    env.extend_from_slice(&utf16_prefixed(s));
                }
                env.extend_from_slice(&5u32.to_le_bytes());
                for s in [
                    "NPJH50568",
                    "NPJH50569",
                    &active_no_dash,
                    &format!("Oreimo Tsuzuku Disc {disc_num}"),
                    "Save",
                    "Detail",
                ] {
                    env.extend_from_slice(&utf16_prefixed(s));
                }
                env.extend_from_slice(&7u32.to_le_bytes());
                std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

                // OP 0: G[g_var] = g_val; OP 100: MSG; OP 705: RETURN
                let mut set_g = Vec::new();
                set_g.extend_from_slice(&1u32.to_le_bytes()); // Global
                set_g.extend_from_slice(&g_var.to_le_bytes());
                set_g.extend_from_slice(&0u32.to_le_bytes()); // Set
                set_g.extend_from_slice(&g_val.to_le_bytes());

                let mut msg = vec![0u8];
                msg.extend_from_slice(&(-1i16).to_le_bytes());
                msg.extend_from_slice(&(-1i16).to_le_bytes());
                msg.extend_from_slice(&utf16_prefixed(line));

                let obj = build_synthetic_obj(
                    "2012/05/17 00:00:00",
                    &[(0, &set_g), (100, &msg), (705, &[0; 4])],
                );
                let vp = build_synthetic_gpda(&[]);
                let mut archive = vec![0u8; 16384];
                archive[2048..2048 + obj.len()].copy_from_slice(&obj);
                archive[8192..8192 + vp.len()].copy_from_slice(&vp);
                std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

                let sm = format!(
                    "res.dat 0 16384 0 0 1 \r\n\
                 \tscript 2048 12288 0 0 1 \r\n\
                 \t\tAASTARTPOINT 2048 12288 0 0 1 \r\n\
                 \t\t\t000 2048 12288 0 0 2 \r\n\
                 \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
                 \t\t\t\t001voicepack.gz 8192 {} {} \r\n",
                    obj.len(),
                    crc32_mpeg2(&obj),
                    vp.len(),
                    crc32_mpeg2(&vp),
                );
                let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
                let text_gpda =
                    build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
                let mut z1 = Vec::new();
                z1.extend_from_slice(&1u32.to_le_bytes());
                z1.extend_from_slice(&3u32.to_le_bytes());
                let z2 = 0u32.to_le_bytes().to_vec();
                let mut z3 = Vec::new();
                z3.extend_from_slice(&1u32.to_le_bytes());
                z3.extend_from_slice(&0u32.to_le_bytes());
                z3.extend_from_slice(&1u32.to_le_bytes());
                let script_gpda =
                    build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
                let first_dat = build_synthetic_gpda(&[
                    ("seekmap", &sm_gpda),
                    ("text", &text_gpda),
                    ("script", &script_gpda),
                ]);
                std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
            };

        build_disc(&d1, 1, 7, 42, "ディスク１のテスト");
        build_disc(&d2, 2, 8, 99, "ディスク２のテスト");

        let mount = MultiDiscMount::open_discs(&[d1.clone(), d2.clone()], &[], true).unwrap();
        let mut rt = SceneRuntime::open_multi_disc(mount, None).unwrap();
        assert_eq!(rt.logical_series_id(), "NPJH-50568");
        assert!(rt.can_switch_disc());

        let mgr = SaveManager::new(&save_dir);
        let mut sys = mgr
            .load_or_init_system_save(rt.logical_series_id())
            .unwrap();

        // Execute Disc 1: sets G[7]=42 and marks Disc 1 msg #0 read
        rt.update(0.05).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);
        assert!(rt.vm().state().read_messages.contains(&0));

        // Hot-swap to Disc 2 and persist system.json
        let new_disc = rt.switch_next_disc(None, &mut sys).unwrap();
        assert_eq!(new_disc, "NPJH-50569");
        mgr.save_system_save(&sys).unwrap();
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);

        // Execute Disc 2: sets G[8]=99 and marks Disc 2 msg #0 read
        rt.update(0.05).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 8), 99);
        sys = rt.export_system_save(Some(&sys));
        mgr.save_system_save(&sys).unwrap();

        // Reload system.json fresh from disk & hot-swap back to Disc 1
        let mut reloaded_sys = mgr.load_system_save().unwrap().unwrap();
        let back_disc = rt.switch_disc(0, None, &mut reloaded_sys).unwrap();
        assert_eq!(back_disc, "NPJH-50568");
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 7), 42);
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Global, 8), 99);
        assert!(rt.vm().state().read_messages.contains(&0));

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn drives_gpu_transitions_flash_shake_and_color_grading_filters() {
        let mut state = SceneState::default();
        assert!(state.build_post_effect_state().is_identity());

        // Trigger iris transition to black (`OP 202` mode 5)
        state
            .scene_transition
            .start(TransitionKind::IrisIn, 400, true, [0.0, 0.0, 0.0]);
        state.scene_transition.update(0.2);
        let eff = state.build_post_effect_state();
        assert_eq!(eff.transition_kind, TransitionKind::IrisIn);
        assert!((eff.transition_progress - 0.5).abs() < 0.02);
        assert!(eff.transition_to_color);

        // Trigger crossfade snapshot flag (`OP 204` BG transition)
        state
            .scene_transition
            .start(TransitionKind::WipeLeft, 500, false, [0.0; 3]);
        assert!(state.scene_transition.take_snapshot_flag());
        assert!(!state.scene_transition.take_snapshot_flag());

        // Trigger full-screen white flash (`OP 203`), camera shake (`OP 407`), and sepia flashback filter (`OP 403`)
        state.screen_overlay.apply(0xFFFFFF, 255, 0, 500, 0, true);
        state.camera.start_shake(10.0, 6.0, 500);
        state
            .color_grading
            .set(ColorFilterKind::Sepia, 0.9, [1.0, 0.9, 0.78], 0);
        state.screen_overlay.update(0.1);
        state.camera.update(0.05);
        state.color_grading.update(0.05);

        let pe = state.build_post_effect_state();
        assert!(!pe.is_identity());
        assert_eq!(pe.filter_kind, ColorFilterKind::Sepia);
        assert!((pe.filter_strength - 0.9).abs() < 1e-4);
        assert!(pe.flash_alpha > 0.5);
        assert!(pe.shake_offset_uv[0].abs() > 0.0 || pe.shake_offset_uv[1].abs() > 0.0);

        // Monochrome and tint switches + clear
        state
            .color_grading
            .set(ColorFilterKind::Monochrome, 1.0, [1.0; 3], 0);
        assert_eq!(
            state.build_post_effect_state().filter_kind,
            ColorFilterKind::Monochrome
        );
        state
            .color_grading
            .set(ColorFilterKind::Tint, 0.75, [0.7, 0.8, 1.2], 0);
        assert_eq!(
            state.build_post_effect_state().filter_kind,
            ColorFilterKind::Tint
        );
        state.color_grading.clear(0);
        assert_eq!(
            state.build_post_effect_state().filter_kind,
            ColorFilterKind::None
        );
    }
}
