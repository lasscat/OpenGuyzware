use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;

use ogw_gfx::{
    blend_pose_layer, blend_poses, ColorFilterKind, DecodedGim, Mat4, PhyreAnimEase,
    PhyreAnimationSet, PhyreCamera, PhyreCameraParams, PhyreTransform, PostEffectState,
    TransitionKind,
};
use ogw_motionportrait::MpEmotionLevel;
use ogw_script::{
    AaaChoiceEntry, AnoMesTable, AnoScript, ChoiceOption, DialogueLine, Gen3Event, IrOp, IrScript,
    LayerImageCmd, LayerSlot, ModelCsv, ObjOperands, ObjScript, ObjV1Script, OisChoiceOption,
    PortraitOp, ScriptError, ScriptVm, Sos2TopicGroup, SsbScript, TextSegment, TopicMenuOption,
    VarScope, VmHost, VmYield, VoicePack, VoicePackEntry, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{
    format_disc_id, maybe_gunzip, CpkArchive, DiscSlot, EngineGeneration, GpdaArchive, MountedVfs,
    MultiDiscMount,
};
use serde::{Deserialize, Serialize};

use crate::assets::{
    Gen3PhyreModelBundle, Gen3PhyreMotionBundle, Gen3PhyrePartRole, ResolvedAudioHeader,
    ResolvedAudioTrack, ResolvedGimAsset, SceneAssetResolver,
};
use crate::diagnostics::{
    DiagnosticCategory as Category, DiagnosticConfig, DiagnosticSeverity as Severity,
    RuntimeDiagnostics,
};
use crate::fingerprint::{EngineError, Result};
use crate::portrait::{
    smoothstep01, Live2dPortraitActor, MotionPortraitActor, MpTopicSlot, SavedLive2dPortraitState,
    SavedMotionPortraitState, SavedPortraitState, StaticSpritePortrait,
};
use crate::profile::{
    canonical_series_save_id, PortraitActor, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH,
};
use crate::save::{
    build_dialogue_preview, build_dialogue_preview_clean, AnohanaSubsystemState, BacklogEntry,
    HaganaiAaaBubbleState, HaganaiAaaSlotBinding, HaganaiKeywordRecord, HaganaiSubsystemState,
    HennekoSubsystemState, InventoryItem, OokamiSubsystemState, OreimoDocumentKind,
    OreimoDocumentPopup, SaveSnapshot, SavedGen3ActorState, SavedGen3ChatPanelState,
    SavedGen3State, SavedLayerState, Sos2State, SosState, SystemSave, ToaruSubsystemState,
    TownMapPin, SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH,
};
use crate::script_host::{
    gen3_speaker_name, gen3_speaker_name_from_asset, load_disc_text_tables, ookami_speaker_name,
    resolve_disc_scripts, DiscTextTables, ResolvedScriptEntry,
};
use crate::settings::UserSettings;
use crate::translation::{
    apply_translation_overrides, resolve_translation_override_file, ScriptTranslationOverrides,
};

const MAX_BACKLOG_ENTRIES: usize = 200;
const GEN3_TO_PSP_SCALE_X: f32 = PSP_VIRTUAL_WIDTH as f32 / 1280.0;
const GEN3_CAMERA_ASPECT: f32 = 1280.0 / 720.0;

/// Source UV rect for a full-screen image layer texture. Toradora/Ookami 512×272 GIMs
/// store left-aligned 480×272 artwork followed by 32 px of padding (white/black); sampling
/// the left `480/512` of the texture avoids squishing the art and showing a white edge strip.
pub(crate) fn layer_source_uv(img: &DecodedGim) -> [f32; 4] {
    if img.width == 512 && img.height == 272 {
        [0.0, 0.0, PSP_VIRTUAL_WIDTH as f32 / img.width as f32, 1.0]
    } else {
        [0.0, 0.0, 1.0, 1.0]
    }
}

/// Whether a visual layer slot belongs to the background composite (drawn behind
/// character portraits) instead of the foreground pass.
///
/// Gen 1.1 (*Toradora! Portable!*) uses `OP 214` (`EFFECT_IMG_SET`) and `OP 215`
/// (`BG_EXTRA_TD`) for background prop/scene extras from `image_event.dat`
/// (e.g. the room lamp overlay `BG017E`, full-frame `EF*` weather/scene layers,
/// `CG090A`/`CG091A`), which the PSP draws underneath the 2D character sprites.
/// Gen 1.1b shares the slot mapping, while later generations use `OP 214` for
/// foreground ornament/effect overlays, so those remain in the foreground pass.
pub(crate) fn layer_renders_behind_portraits(
    generation: EngineGeneration,
    slot: LayerSlot,
) -> bool {
    matches!(
        generation,
        EngineGeneration::Gen1_1 | EngineGeneration::Gen1_1b
    ) && matches!(slot, LayerSlot::EffectOverlay | LayerSlot::Auxiliary(215))
}

/// Ordered background-pass layer slots for `generation`.
pub(crate) fn background_layer_slots(generation: EngineGeneration) -> Vec<LayerSlot> {
    let mut slots = vec![
        LayerSlot::Background,
        LayerSlot::BackgroundOverlay,
        LayerSlot::BackgroundSub,
    ];
    if layer_renders_behind_portraits(generation, LayerSlot::EffectOverlay) {
        slots.push(LayerSlot::EffectOverlay);
    }
    if layer_renders_behind_portraits(generation, LayerSlot::Auxiliary(215)) {
        slots.push(LayerSlot::Auxiliary(215));
    }
    slots.push(LayerSlot::EventCg);
    slots.push(LayerSlot::EventCgDiff);
    slots
}

/// Ordered foreground-pass layer slots for `generation` (excluding auxiliary slots,
/// which callers filter separately when they are not part of the background composite).
pub(crate) fn foreground_layer_slots(generation: EngineGeneration) -> Vec<LayerSlot> {
    let mut slots = vec![LayerSlot::CutIn, LayerSlot::CutInAlt];
    if !layer_renders_behind_portraits(generation, LayerSlot::EffectOverlay) {
        slots.push(LayerSlot::EffectOverlay);
    }
    slots
}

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
            let raw_t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if raw_t >= 1.0 {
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
            let raw_t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if raw_t >= 1.0 {
                self.alpha_duration = 0.0;
                self.is_flash = false;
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
            let raw_t = (self.elapsed / self.duration).clamp(0.0, 1.0);
            self.progress = smoothstep01(raw_t);
            if raw_t >= 1.0 {
                self.progress = 1.0;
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
    shake_total_secs: f32,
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
            shake_total_secs: 0.0,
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
        let total = (duration_ms as f32 / 1000.0).max(0.0);
        self.shake_remaining = total;
        self.shake_total_secs = total;
        self.shake_phase = 0.0;
    }

    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        if self.pan_duration > 0.0 {
            self.pan_elapsed += dt;
            let raw_t = (self.pan_elapsed / self.pan_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.offset_x = self.pan_from.0 + (self.pan_to.0 - self.pan_from.0) * t;
            self.offset_y = self.pan_from.1 + (self.pan_to.1 - self.pan_from.1) * t;
            self.zoom = self.pan_from.2 + (self.pan_to.2 - self.pan_from.2) * t;
            if raw_t >= 1.0 {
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
        if self.shake_remaining > 0.0 && self.shake_total_secs > 1e-4 {
            let decay = (self.shake_remaining / self.shake_total_secs).clamp(0.0, 1.0);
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

/// Returns `true` when `line` contains only silence/ellipsis/punctuation/quotes/whitespace
/// and no spoken alphanumeric, kana, or CJK characters (e.g. `"「……」"`).
pub(crate) fn is_silence_only_dialogue(line: &DialogueLine) -> bool {
    let mut saw_char = false;
    for seg in &line.segments {
        let text = match seg {
            TextSegment::Text(t) => t.as_str(),
            TextSegment::Ruby { base, .. } => base.as_str(),
            TextSegment::Tag { content, .. } => content.as_str(),
            TextSegment::LineBreak
            | TextSegment::Pause { .. }
            | TextSegment::VoiceSync { .. }
            | TextSegment::Color { .. } => continue,
        };
        for ch in text.chars() {
            if ch.is_whitespace() {
                continue;
            }
            saw_char = true;
            if is_spoken_char(ch) {
                return false;
            }
        }
    }
    saw_char
}

fn is_spoken_char(ch: char) -> bool {
    if ch.is_ascii_alphanumeric() {
        return true;
    }
    matches!(
        ch as u32,
        0x3041..=0x309F // Hiragana
            | 0x30A1..=0x30FA // Katakana (excludes middle dot ・ and prolonged ー)
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFF10..=0xFF19 // Fullwidth digits
            | 0xFF21..=0xFF3A // Fullwidth uppercase
            | 0xFF41..=0xFF5A // Fullwidth lowercase
            | 0xFF66..=0xFF9F // Halfwidth Katakana
    )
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

/// Dispatch strategy backing an active [`MpTopicPresentation`] interactive topic menu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TopicMenuDispatch {
    /// Toradora! Portable! (Gen 1.1) `OP 803` + `mptable.dat` emotion target lookup.
    ToradoraMp,
    /// *Suzumiya Haruhi no Yakusoku* (Gen 1.0) `0x20` S.O.S. `BTD\0` topic menu -> script jump + mood delta.
    YakusokuSos {
        /// Parallel to `slots[topic_idx].options[opt_idx]`: `(target_script, mood_deltas)`.
        targets: Vec<Vec<(String, [i8; 4])>>,
    },
    /// *Suzumiya Haruhi no Tsuisou* (Gen 2.0b) `OP 1700` S.O.S. II topic menu -> `ScriptVm::choose(flat_index)`.
    TsuisouSos2 {
        /// Parallel to `slots[topic_idx].options[opt_idx]`: flat option index into `PendingBranch::Sos2TopicMenu`.
        flat_indices: Vec<Vec<usize>>,
    },
}

/// Active MotionPortrait / S.O.S. / S.O.S. II interactive conversation topic menu:
/// - Toradora! Portable! `OP 803` / `OP 804` backed by `mptable.dat`
/// - *Haruhi no Yakusoku* `0x20` S.O.S. backed by `data/mp/*.btd`
/// - *Haruhi no Tsuisou* `OP 1700` S.O.S. II multi-group topic menu
#[derive(Debug, Clone)]
pub struct MpTopicPresentation {
    pub character_key: String,
    pub emotion_level: MpEmotionLevel,
    pub emotion_state_index: usize,
    pub custom_header: Option<String>,
    pub dispatch: TopicMenuDispatch,
    pub slots: Vec<MpTopicSlot>,
    pub selected_topic: usize,
    /// When `Some(idx)`, shows the intensity/dialogue options of `slots[idx]`;
    /// when `None`, shows the top-level topic cards.
    pub expanded_topic: Option<usize>,
    pub selected_option: usize,
}

impl MpTopicPresentation {
    pub fn header_label(&self) -> &str {
        self.custom_header
            .as_deref()
            .unwrap_or_else(|| self.emotion_level.label())
    }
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
        fade_ms: u32,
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
    /// Gen 1.0 loose-file BGM cue (`sound/bgm/<name>.adx`).
    PlayNamedBgm {
        path: String,
        volume: f32,
        fade_ms: u32,
    },
    /// Gen 1.0 loose-file SE cue (`sound/se/**/<name>.adx`).
    PlayNamedSe {
        path: String,
        volume: f32,
    },
    /// Gen 1.0 loose-file voice cue (`sound/voice/<name>.dat` with 60 Hz lip-sync envelope).
    PlayNamedVoice {
        path: String,
        lip_sync: Option<VoicePackEntry>,
    },
    StopVoice,
}

/// Single visible destination pin inside a Gen 2.0c `OP 1005` or Gen 2.2 `OP 1003` Map Select prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct MapSelectPlaceView {
    /// Original 0-based `SET_PLACE` index in `map*.csv` (or entry index in Gen 2.2 `OP 1003`).
    pub raw_index: usize,
    pub map_name: String,
    pub place_name: String,
    pub x: i32,
    pub y: i32,
    pub script_stem: String,
    pub chara_image: String,
    pub scale: f32,
    /// Populated on Gen 2.2 (*Henneko*) `OP 1003` where targets are numeric script IDs.
    pub target_script_id: Option<usize>,
    /// Populated on Gen 2.2 (*Henneko*) `OP 1003` (`sharing_data.csv` `data_id`).
    pub place_id: Option<i32>,
}

/// Active Gen 2.0c `OP 1005` interactive destination map selection overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct MapSelectPresentation {
    pub map_id: String,
    pub hide_flags: Vec<u32>,
    pub places: Vec<MapSelectPlaceView>,
    pub selected: usize,
}

/// Active Gen 2.0c `OP 1010` Neighbor's Club `AAA` real-time choice prompt.
#[derive(Debug, Clone, PartialEq)]
pub struct AaaChoicePresentation {
    pub script_id: usize,
    pub insn_index: usize,
    pub options: Vec<AaaChoiceEntry>,
    pub default_target: usize,
    pub targets: Vec<usize>,
    pub mode: u32,
    pub flag: u32,
    pub voice_id: u32,
    pub selected: usize,
    pub timeout_secs: f32,
    pub remaining_secs: f32,
}

/// Transient toast notification displayed when Gen 2.0c `OP 1004` unlocks a keyword.
#[derive(Debug, Clone, PartialEq)]
pub struct HaganaiKeywordToast {
    pub keyword_id: u32,
    pub symbol: String,
    pub display_name: String,
    pub remaining_secs: f32,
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
    /// Gen 2.0c (*Haganai Portable*) `OP 1005` interactive destination map selector.
    MapSelect,
    /// Gen 2.0c (*Haganai Portable*) `OP 1010` Neighbor's Club `AAA` timed choice prompt.
    AaaChoice,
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

/// Evaluated FK world matrices for one multi-part Gen 3.0 PhyreEngine actor rig.
#[derive(Debug, Clone, Default)]
pub struct EvaluatedGen3ActorRig {
    pub body_world: Option<Vec<Mat4>>,
    pub head_world: Option<Mat4>,
    pub hair_world: Option<Vec<Mat4>>,
    pub face_world: Option<Vec<Mat4>>,
    pub accessory_roots: Vec<Mat4>,
}

/// Center-anchored 2D Chat-ADV panel state (`script_chat_bg` slot 99 / `script_character` slot 0)
/// stored in native `1280×720` coordinates with explicit virtual `480×272` projection helper.
#[derive(Debug, Clone)]
pub struct Gen3ChatPanelState {
    pub slot: u16,
    pub visible: bool,
    pub image_id: i32,
    pub center_x_1280: f32,
    pub center_y_1280: f32,
    pub native_w: f32,
    pub native_h: f32,
    pub scale_pct: f32,
    pub alpha: f32,
    pub texture_path: Option<String>,
    pub texture: Option<Arc<Vec<DecodedGim>>>,
}

impl Gen3ChatPanelState {
    /// Returns the panel rectangle `[x, y, w, h]` in native `1280×720` virtual coordinates,
    /// centered at `(center_x_1280, center_y_1280)`.
    pub fn rect_1280(&self) -> [f32; 4] {
        let s = (self.scale_pct / 100.0).max(0.01);
        let w = self.native_w * s;
        let h = self.native_h * s;
        [
            self.center_x_1280 - w * 0.5,
            self.center_y_1280 - h * 0.5,
            w,
            h,
        ]
    }

    /// Returns the panel rectangle `[x, y, w, h]` mapped into compositor `480×272` virtual coordinates.
    pub fn rect_virtual(&self) -> [f32; 4] {
        let [x, y, w, h] = self.rect_1280();
        let sx = PSP_VIRTUAL_WIDTH as f32 / 1280.0;
        let sy = PSP_VIRTUAL_HEIGHT as f32 / 720.0;
        [x * sx, y * sy, w * sx, h * sy]
    }
}

/// Maps a Gen 3.0 `OP 1009` Japanese stage name or `ENV_FREE_PHOTO_SESSION` / `free_photo_bg_image`
/// alias to its canonical `RESOURCE.DAT/stage.dat/<stem>.dat` container stem.
pub fn gen3_stage_bundle_for_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    match trimmed {
        "山" => return Some("stage007_mountain"),
        "洋館" => return Some("stage006_gosic"),
        "神社" => return Some("stage012_temple"),
        "教会" => return Some("stage014_church"),
        "教室" => return Some("stage001_classroom"),
        "花見" => return Some("stage013_cherry"),
        _ => {}
    }
    let norm = trimmed
        .to_ascii_lowercase()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dds")
        .trim_end_matches(".dae")
        .trim_end_matches(".dat")
        .to_string();
    match norm.as_str() {
        "stage001_classroom" => Some("stage001_classroom"),
        "stage001_classroom_e" => Some("stage001_classroom_e"),
        "stage002_myroom" => Some("stage002_myroom"),
        "stage002_myroom_n" => Some("stage002_myroom_n"),
        "stage003_park" => Some("stage003_park"),
        "stage003_park_e" => Some("stage003_park_e"),
        "stage004_city" => Some("stage004_city"),
        "stage004_city_n" | "stage004_city_n_w" => Some("stage004_city_n"),
        "stage005_sea" => Some("stage005_sea"),
        "stage005_sea_e" => Some("stage005_sea_e"),
        "stage005_sea_w" => Some("stage005_sea_w"),
        "stage005_sea_we" | "stage005_sea_e_w" => Some("stage005_sea_we"),
        "stage006_gosic" => Some("stage006_gosic"),
        "stage006_gosic_n" => Some("stage006_gosic_n"),
        "stage007_mountain" | "stage007_maunten" => Some("stage007_mountain"),
        "stage008_pool" => Some("stage008_pool"),
        "stage009_akiba" => Some("stage009_akiba"),
        "stage010_stage1" => Some("stage010_stage1"),
        "stage011_stage2" => Some("stage011_stage2"),
        "stage012_temple" | "stage14_temple" => Some("stage012_temple"),
        "stage013_cherry" | "stage15_cherry" => Some("stage013_cherry"),
        "stage013_cherry_l" | "stage15_cherry_l" => Some("stage013_cherry_l"),
        "stage014_church" | "stage16_church" => Some("stage014_church"),
        "stage015_studio" | "stage17_studio" => Some("stage015_studio"),
        "stage015_studio_q" | "stage17_studio_q" => Some("stage015_studio_q"),
        "stage016_photostudio" | "stage17_photostudio" => Some("stage016_photostudio"),
        "stagexxx_2d_floor" => Some("stagexxx_2d_floor"),
        _ => None,
    }
}

/// Applies verified `OP 1007` motion name typo aliases in `BLJS-10238`.
pub fn gen3_motion_name_alias(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("KAN_A1_C_DAT") {
        "KAN_A1_C"
    } else {
        trimmed
    }
}

/// Applies verified `OP 1023` facial expression typo aliases in `BLJS-10238`.
pub fn gen3_face_expr_alias(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("ayase_unique") {
        "ayase_unipue"
    } else {
        trimmed
    }
}

fn find_gen3_anim_clip<'a>(
    anim_set: &'a PhyreAnimationSet,
    stem: &str,
    part_suffix: &str,
) -> Option<&'a ogw_gfx::PhyreAnimationClip> {
    let candidates = [
        format!("{stem}_{part_suffix}"),
        stem.to_string(),
        format!("./ADV/exp/{stem}_{part_suffix}"),
    ];
    for c in &candidates {
        if let Some(found) = anim_set.find_clip(c) {
            return Some(found);
        }
    }
    let low_stem = stem.to_ascii_lowercase();
    let low_part = format!("{low_stem}_{part_suffix}");
    anim_set.clips.iter().find(|c| {
        let sn = c.short_name().to_ascii_lowercase();
        sn == low_part || sn == low_stem
    })
}

fn find_gen3_face_clip<'a>(
    anim_set: &'a PhyreAnimationSet,
    expr_name: &str,
    layer_suffix: &str,
) -> Option<&'a ogw_gfx::PhyreAnimationClip> {
    let base = gen3_face_expr_alias(expr_name);
    let mut base_candidates = vec![base.to_string()];
    let pairs = [
        ("normal", "nomal"),
        ("nomal", "normal"),
        ("laugh", "laght"),
        ("laght", "laugh"),
        ("serious", "seriou"),
        ("seriou", "serious"),
        ("unique", "unipue"),
        ("unipue", "unique"),
    ];
    for (from, to) in pairs {
        if base.contains(from) {
            base_candidates.push(base.replace(from, to));
        }
    }
    for b in base_candidates {
        let target = format!("{b}{layer_suffix}");
        if let Some(clip) = anim_set.find_clip(&target) {
            return Some(clip);
        }
    }
    None
}

/// Single active Gen 3.0 PS3 PhyreEngine 3D actor tracked via `OP 1003..1028`.
#[derive(Debug, Clone)]
pub struct Gen3ActorState {
    pub name: String,
    pub visible: bool,
    pub x_offset: f32,
    pub yaw_rad: f32,
    pub scale: f32,
    pub motion_id: Option<i32>,
    pub motion_name: Option<String>,
    pub motion_is_behave: bool,
    pub idle_motion_name: Option<String>,
    pub motion_bundle_name: Option<String>,
    pub motion_bundle: Option<Arc<Gen3PhyreMotionBundle>>,
    pub active_body_clip: Option<String>,
    pub active_hair_clip: Option<String>,
    pub clip_time_secs: f32,
    pub prev_body_pose: Option<Vec<PhyreTransform>>,
    pub prev_hair_pose: Option<Vec<PhyreTransform>>,
    pub blend_elapsed_secs: f32,
    pub blend_duration_secs: f32,
    pub blend_ease: PhyreAnimEase,
    pub expression: Option<String>,
    pub face_clip_name: Option<String>,
    pub face_clip_time_secs: f32,
    pub blink_timer_secs: f32,
    pub costume_var: Option<String>,
    pub costume_labels: Vec<String>,
    pub bundle_name: Option<String>,
    pub bundle: Option<Arc<Gen3PhyreModelBundle>>,
    pub accessories: Vec<Arc<Gen3PhyreModelBundle>>,
    pub fallback_sprite_slot: Option<u16>,
}

impl Gen3ActorState {
    /// Advances real-time `.ags.phyre` skeletal playback, cross-fade blending, blink, and
    /// `BEHAVE -> IDLE` return transitions.
    pub fn advance_animation(&mut self, dt: f32, _mouth_open: f32) {
        if !self.visible || dt <= 0.0 {
            return;
        }
        self.clip_time_secs += dt;
        self.face_clip_time_secs += dt;
        self.blink_timer_secs = (self.blink_timer_secs + dt) % 4.2;

        if self.blend_duration_secs > 0.0 && self.blend_elapsed_secs < self.blend_duration_secs {
            self.blend_elapsed_secs = (self.blend_elapsed_secs + dt).min(self.blend_duration_secs);
            if self.blend_elapsed_secs >= self.blend_duration_secs {
                self.prev_body_pose = None;
                self.prev_hair_pose = None;
            }
        }

        if self.motion_is_behave {
            let clip_dur = self
                .motion_bundle
                .as_ref()
                .and_then(|mb| mb.body_anim.as_ref())
                .and_then(|a| {
                    self.active_body_clip
                        .as_deref()
                        .and_then(|n| a.find_clip(n))
                })
                .map(|c| c.duration());
            if let Some(dur) = clip_dur {
                if dur > 0.0 && self.clip_time_secs >= dur {
                    if let Some(idle_name) = self.idle_motion_name.clone() {
                        let prev_body = self.sample_current_body_pose();
                        let prev_hair = self.sample_current_hair_pose();
                        self.prev_body_pose = prev_body;
                        self.prev_hair_pose = prev_hair;
                        self.blend_elapsed_secs = 0.0;
                        self.blend_duration_secs = 0.25;
                        self.blend_ease = PhyreAnimEase::EaseInOut;
                        self.motion_name = Some(idle_name.clone());
                        self.motion_is_behave = false;
                        self.motion_id = Some(0);
                        self.clip_time_secs = 0.0;
                        if let Some(ref mb) = self.motion_bundle {
                            if let Some(ref body_set) = mb.body_anim {
                                self.active_body_clip =
                                    find_gen3_anim_clip(body_set, &idle_name, "body")
                                        .map(|c| c.name.clone());
                            }
                            if let Some(ref hair_set) = mb.hair_anim {
                                self.active_hair_clip =
                                    find_gen3_anim_clip(hair_set, &idle_name, "hair")
                                        .map(|c| c.name.clone());
                            }
                        }
                    } else {
                        self.clip_time_secs = dur;
                    }
                }
            }
        }
    }

    fn blend_progress(&self) -> f32 {
        if self.blend_duration_secs <= 1e-6 || self.blend_elapsed_secs >= self.blend_duration_secs {
            1.0
        } else {
            (self.blend_elapsed_secs / self.blend_duration_secs).clamp(0.0, 1.0)
        }
    }

    fn sample_current_body_pose(&self) -> Option<Vec<PhyreTransform>> {
        let bundle = self.bundle.as_ref()?;
        let body_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Body)?;
        let skel = body_part.mesh.skeleton.as_ref()?;
        let default_trs = skel.default_trs();
        let mut pose = if let (Some(mb), Some(clip_name)) = (
            self.motion_bundle.as_ref(),
            self.active_body_clip.as_deref(),
        ) {
            if let Some(clip) = mb.body_anim.as_ref().and_then(|a| a.find_clip(clip_name)) {
                clip.evaluate_pose(&default_trs, self.clip_time_secs, !self.motion_is_behave)
            } else {
                default_trs
            }
        } else {
            default_trs
        };
        if let Some(ref prev) = self.prev_body_pose {
            let t = self.blend_progress();
            if t < 1.0 {
                pose = blend_poses(prev, &pose, t, self.blend_ease);
            }
        }
        Some(pose)
    }

    fn sample_current_hair_pose(&self) -> Option<Vec<PhyreTransform>> {
        let bundle = self.bundle.as_ref()?;
        let hair_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Hair)?;
        let skel = hair_part.mesh.skeleton.as_ref()?;
        let default_trs = skel.default_trs();
        let mut pose = if let (Some(mb), Some(clip_name)) = (
            self.motion_bundle.as_ref(),
            self.active_hair_clip.as_deref(),
        ) {
            if let Some(clip) = mb.hair_anim.as_ref().and_then(|a| a.find_clip(clip_name)) {
                clip.evaluate_pose(&default_trs, self.clip_time_secs, !self.motion_is_behave)
            } else {
                default_trs
            }
        } else {
            default_trs
        };
        if let Some(ref prev) = self.prev_hair_pose {
            let t = self.blend_progress();
            if t < 1.0 {
                pose = blend_poses(prev, &pose, t, self.blend_ease);
            }
        }
        Some(pose)
    }

    /// Evaluates hierarchical FK poses across `body`, `hair` (attached to `body::head`),
    /// `face` (attached to `body::head`, layering `base` + blink `_eye` + lip-sync `_mouth`),
    /// and any `+<bone>` accessories.
    pub fn evaluate_rig_poses(&self, mouth_open: f32) -> EvaluatedGen3ActorRig {
        let mut out = EvaluatedGen3ActorRig::default();
        let Some(ref bundle) = self.bundle else {
            return out;
        };
        let body_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Body);
        let hair_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Hair);
        let face_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Face);

        if let Some(bp) = body_part {
            if let Some(ref skel) = bp.mesh.skeleton {
                let pose = self.sample_current_body_pose();
                let wm = skel.compute_world_matrices(pose.as_deref(), None);
                out.head_world = skel.find_bone_world_matrix(&wm, "head");
                out.body_world = Some(wm);
            }
        }

        if let Some(hp) = hair_part {
            if let Some(ref skel) = hp.mesh.skeleton {
                let pose = self.sample_current_hair_pose();
                let wm = skel.compute_world_matrices(pose.as_deref(), out.head_world.as_ref());
                out.hair_world = Some(wm);
            }
        }

        if let Some(fp) = face_part {
            if let Some(ref skel) = fp.mesh.skeleton {
                let default_trs = skel.default_trs();
                let mut pose = default_trs.clone();
                if let (Some(mb), Some(expr)) =
                    (self.motion_bundle.as_ref(), self.face_clip_name.as_deref())
                {
                    if let Some(ref face_set) = mb.face_anim {
                        if let Some(base_clip) = find_gen3_face_clip(face_set, expr, "") {
                            base_clip.apply_to_pose(&mut pose, self.face_clip_time_secs, false);
                        }
                        // Periodic natural eye blink (~every 4.2 s, 0.22 s pulse) layered over base.
                        if self.blink_timer_secs < 0.22 {
                            let blink_w = (self.blink_timer_secs / 0.11).sin().clamp(0.0, 1.0);
                            if let Some(eye_clip) = find_gen3_face_clip(face_set, expr, "_eye") {
                                let mut eye_pose = pose.clone();
                                let mask = eye_clip.apply_to_pose_with_mask(
                                    &mut eye_pose,
                                    blink_w * eye_clip.duration(),
                                    false,
                                    false,
                                );
                                blend_pose_layer(&mut pose, &eye_pose, &mask, blink_w);
                            }
                        }
                        // Voice-driven lip-sync layered over base using `_mouth`.
                        let m_w = mouth_open.clamp(0.0, 1.0);
                        if m_w > 0.01 {
                            if let Some(mouth_clip) = find_gen3_face_clip(face_set, expr, "_mouth")
                            {
                                let mut mouth_pose = pose.clone();
                                let mask = mouth_clip.apply_to_pose_with_mask(
                                    &mut mouth_pose,
                                    m_w * mouth_clip.duration(),
                                    false,
                                    false,
                                );
                                blend_pose_layer(&mut pose, &mouth_pose, &mask, m_w);
                            }
                        }
                    }
                }
                let wm = skel.compute_world_matrices(Some(&pose), out.head_world.as_ref());
                out.face_world = Some(wm);
            }
        }

        // Resolve attachment matrices for accessory bundles (`+<bone>`).
        for acc in &self.accessories {
            let mut root = ogw_gfx::mat4_identity();
            for part in &acc.parts {
                if let Gen3PhyrePartRole::Accessory { ref attach_bone } = part.role {
                    if let (Some(hp), Some(hwm)) = (hair_part, out.hair_world.as_ref()) {
                        if let Some(m) = hp
                            .mesh
                            .skeleton
                            .as_ref()
                            .and_then(|s| s.find_bone_world_matrix(hwm, attach_bone))
                        {
                            root = m;
                            break;
                        }
                    }
                    if let (Some(bp), Some(bwm)) = (body_part, out.body_world.as_ref()) {
                        if let Some(m) = bp
                            .mesh
                            .skeleton
                            .as_ref()
                            .and_then(|s| s.find_bone_world_matrix(bwm, attach_bone))
                        {
                            root = m;
                            break;
                        }
                    }
                }
            }
            out.accessory_roots.push(root);
        }

        out
    }
}

/// Complete Gen 3.0 PS3 (*Oreimo Happy End*) scene subsystem state.
#[derive(Debug, Clone)]
pub struct Gen3SubsystemState {
    pub actors: BTreeMap<String, Gen3ActorState>,
    pub slot_sprites: BTreeMap<u16, usize>,
    pub slot_speaker_names: BTreeMap<u16, String>,
    pub camera: PhyreCameraParams,
    pub camera_start_eye: [f32; 3],
    pub camera_target_eye: [f32; 3],
    pub camera_tween_elapsed: f32,
    pub camera_tween_duration: f32,
    pub camera_shake_offset: [f32; 3],
    pub camera_shake_start: [f32; 3],
    pub camera_shake_target: [f32; 3],
    pub camera_shake_elapsed: f32,
    pub camera_shake_duration: f32,
    pub stage_name: Option<String>,
    pub stage_bundle_name: Option<String>,
    pub stage_bundle: Option<Arc<Gen3PhyreModelBundle>>,
    pub chat_mode: bool,
    pub chat_bg_slot: Option<Gen3ChatPanelState>,
    pub chat_portrait_slot: Option<Gen3ChatPanelState>,
    pub window_face_path: Option<String>,
    pub window_face_texture: Option<Arc<Vec<DecodedGim>>>,
    pub unlocked_scenes: BTreeSet<String>,
    pub active_route_id: Option<i32>,
    pub last_fade_rule: Option<(i32, i32, u32, i32)>,
    pub bg_offset: [f32; 3],
}

impl Default for Gen3SubsystemState {
    fn default() -> Self {
        let default_eye = [0.0, 1.22, 8.0];
        Self {
            actors: BTreeMap::new(),
            slot_sprites: BTreeMap::new(),
            slot_speaker_names: BTreeMap::new(),
            camera: PhyreCameraParams {
                eye: default_eye,
                target: [0.0, 1.22, 0.0],
                fov_y_deg: 7.5,
                aspect: GEN3_CAMERA_ASPECT,
            },
            camera_start_eye: default_eye,
            camera_target_eye: default_eye,
            camera_tween_elapsed: 0.0,
            camera_tween_duration: 0.0,
            camera_shake_offset: [0.0; 3],
            camera_shake_start: [0.0; 3],
            camera_shake_target: [0.0; 3],
            camera_shake_elapsed: 0.0,
            camera_shake_duration: 0.0,
            stage_name: None,
            stage_bundle_name: None,
            stage_bundle: None,
            chat_mode: false,
            chat_bg_slot: None,
            chat_portrait_slot: None,
            window_face_path: None,
            window_face_texture: None,
            unlocked_scenes: BTreeSet::new(),
            active_route_id: None,
            last_fade_rule: None,
            bg_offset: [0.0; 3],
        }
    }
}

impl Gen3SubsystemState {
    /// Returns the effective [`PhyreCamera`] with any active `OP 1705 subcmd=4` shake offset applied.
    pub fn effective_camera(&self) -> PhyreCamera {
        let mut cam = PhyreCamera::from(&self.camera);
        cam.eye = [
            cam.eye[0] + self.camera_shake_offset[0],
            cam.eye[1] + self.camera_shake_offset[1],
            cam.eye[2] + self.camera_shake_offset[2],
        ];
        cam.target = [
            cam.target[0] + self.camera_shake_offset[0],
            cam.target[1] + self.camera_shake_offset[1],
            cam.target[2] + self.camera_shake_offset[2],
        ];
        cam
    }

    /// Advances smooth `OP 1705` camera eye & shake tweens.
    pub fn update_camera(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        if self.camera_tween_duration > 0.0
            && self.camera_tween_elapsed < self.camera_tween_duration
        {
            self.camera_tween_elapsed =
                (self.camera_tween_elapsed + dt).min(self.camera_tween_duration);
            let t = PhyreAnimEase::EaseInOut
                .eval(self.camera_tween_elapsed / self.camera_tween_duration);
            self.camera.eye = ogw_gfx::vec3_lerp(self.camera_start_eye, self.camera_target_eye, t);
            self.camera.target = [self.camera.eye[0], self.camera.eye[1], 0.0];
        }
        if self.camera_shake_duration > 0.0
            && self.camera_shake_elapsed < self.camera_shake_duration
        {
            self.camera_shake_elapsed =
                (self.camera_shake_elapsed + dt).min(self.camera_shake_duration);
            let t = smoothstep01(self.camera_shake_elapsed / self.camera_shake_duration);
            self.camera_shake_offset =
                ogw_gfx::vec3_lerp(self.camera_shake_start, self.camera_shake_target, t);
        } else if self.camera_shake_offset.iter().any(|v| v.abs() > 1e-4)
            || self.camera_shake_target.iter().any(|v| v.abs() > 1e-4)
        {
            // Smoothly decay completed shake impulses back to zero so offsets never accumulate permanently.
            let decay = (-dt * 8.0).exp();
            for i in 0..3 {
                self.camera_shake_offset[i] *= decay;
                self.camera_shake_target[i] *= decay;
                if self.camera_shake_offset[i].abs() <= 1e-4 {
                    self.camera_shake_offset[i] = 0.0;
                }
                if self.camera_shake_target[i].abs() <= 1e-4 {
                    self.camera_shake_target[i] = 0.0;
                }
            }
            if self.camera_shake_offset == [0.0; 3] && self.camera_shake_target == [0.0; 3] {
                self.camera_shake_duration = 0.0;
            }
        }
    }

    /// Clears transient per-script Gen 3.0 scene state while preserving unlocked scenes/route flags.
    pub fn reset_transient_for_script(&mut self) {
        let unlocked = std::mem::take(&mut self.unlocked_scenes);
        let route_id = self.active_route_id;
        *self = Self::default();
        self.unlocked_scenes = unlocked;
        self.active_route_id = route_id;
    }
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
    /// Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) S.O.S. conversation & School Festival state.
    pub sos_state: SosState,
    /// Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II & Phase-Jump timeline state.
    pub sos2_state: Sos2State,
    /// Gen 2.0c (*Haganai Portable*) keywords, Neighbor's Club AAA, flowmap, and rank state.
    pub haganai: HaganaiSubsystemState,
    /// Gen 1.1b (*Ookami Kakushi*) Actpedia and layer-group state.
    pub ookami: OokamiSubsystemState,
    /// Gen 2.2 (*Henneko*) Manpu, tint, accessories, Daihinmin, and Live2D interactive state.
    pub henneko: HennekoSubsystemState,
    /// `CpkAno` (*Anohana*) keywords, Chichibu map pins, speaker, and `.PSP` sprite slots.
    pub anohana: AnohanaSubsystemState,
    /// `CpkSsb` (*Toaru Ensemble*) Day/Hour/Route tag, scenario IDs, actors, and route flags.
    pub toaru: ToaruSubsystemState,
    /// Gen 3.0 PS3 (*Oreimo Happy End*) 3D PhyreEngine actors, camera, and 2D slot tables.
    pub gen3: Gen3SubsystemState,
    /// Active Gen 2.0c `OP 1005` interactive destination map overlay.
    pub map_select: Option<MapSelectPresentation>,
    /// Active Gen 2.0c `OP 1010` Neighbor's Club `AAA` timed choice overlay.
    pub aaa_choice: Option<AaaChoicePresentation>,
    /// Active transient toast banner for `OP 1004` keyword unlocks.
    pub keyword_toast: Option<HaganaiKeywordToast>,
    pub unlocked_cgs: BTreeSet<String>,
    pub unlocked_bgms: BTreeSet<String>,
    pub cleared_endings: BTreeSet<String>,
    pub visited_flowchart_nodes: BTreeSet<String>,
    /// Gen 2.x `OP 1002` (`SYS_SAVE_ALLOW`) save/backlog/skip permission flags.
    pub sys_save_flags: [i32; 3],
    /// Gen 2.x `OP 1000` / `OP 1003` UI/cut-in transition speed parameter.
    pub sys_transition_speed: f32,
    /// Most recent Gen 2.x `OP 1000` (`SYS_TRANSITION`) raw operand words.
    pub last_sys_transition: Option<Vec<u32>>,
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
    pub banner_texture_key: Option<String>,
    pub banner_texture: Option<Arc<DecodedGim>>,
    pub banner_remaining_secs: f32,
    pub dialogue: Option<DialoguePresentation>,
    pub choice: Option<ChoicePresentation>,
    pub ois_choice: Option<OisChoicePresentation>,
    pub tsukkomi: Option<TsukkomiPresentation>,
    pub movie: Option<MovieHandoff>,
    pub backlog: VecDeque<BacklogEntry>,
    pub active_bgm_label: [Option<String>; 2],
    pub last_se_label: Option<String>,
    pub active_voice_label: Option<String>,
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
            sos_state: SosState::default(),
            sos2_state: Sos2State::default(),
            haganai: HaganaiSubsystemState::default(),
            ookami: OokamiSubsystemState::default(),
            henneko: HennekoSubsystemState::default(),
            anohana: AnohanaSubsystemState::default(),
            toaru: ToaruSubsystemState::default(),
            gen3: Gen3SubsystemState::default(),
            map_select: None,
            aaa_choice: None,
            keyword_toast: None,
            unlocked_cgs: BTreeSet::new(),
            unlocked_bgms: BTreeSet::new(),
            cleared_endings: BTreeSet::new(),
            visited_flowchart_nodes: BTreeSet::new(),
            sys_save_flags: [0, 1, 1],
            sys_transition_speed: 1.0,
            last_sys_transition: None,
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
            banner_texture_key: None,
            banner_texture: None,
            banner_remaining_secs: 0.0,
            dialogue: None,
            choice: None,
            ois_choice: None,
            tsukkomi: None,
            movie: None,
            backlog: VecDeque::new(),
            active_bgm_label: [None, None],
            last_se_label: None,
            active_voice_label: None,
            audio_cues: Vec::new(),
            stats: AssetResolutionStats::default(),
        }
    }
}

impl SceneState {
    /// Clears transient overlays, banners, topic menus, prompts, and restores dialogue window visibility.
    pub fn reset_transient_overlays(&mut self) {
        self.map_select = None;
        self.aaa_choice = None;
        self.keyword_toast = None;
        self.banner_text = None;
        self.banner_texture_key = None;
        self.banner_texture = None;
        self.banner_remaining_secs = 0.0;
        self.mp_topics.clear();
        self.mp_active_slots.clear();
        self.mp_topic_menu = None;
        self.active_speaker_slots.clear();
        self.map_event_labels.clear();
        self.map_overlay_active = false;
        self.ois_active = false;
        self.last_ois_hit = None;
        self.last_ois_hit_remaining_secs = 0.0;
        self.document_popup = None;
        self.tsukkomi = None;
        self.choice = None;
        self.ois_choice = None;
        self.movie = None;
        self.dialogue = None;
        self.window_open = true;
        self.window_alpha = 1.0;
        self.window_target_alpha = 1.0;
        self.window_fade_speed = 4.0;
    }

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
    pub diagnostics: RuntimeDiagnostics,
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
    pending_sos_btd_menu: Option<MpTopicPresentation>,
    pending_loose_voice_lip_sync: Option<VoicePackEntry>,
    pending_loose_voice_name: Option<String>,
    pending_document_yield: bool,
    pending_gen3_route_ui: Option<(String, String, String)>,
    active_gen3_route_ui_var: Option<String>,
    pending_local_writes: Vec<(u32, i32)>,
    pending_gen11_clock_end: bool,
    gen11_clock_tried: HashMap<(usize, usize), Vec<i32>>,
    pub state: SceneState,
    /// When true, verifies CRI audio headers on every BGM/SE/Voice cue (used by `ogw-cli scene-smoke`).
    pub verify_audio_headers: bool,
}

impl SceneHost {
    fn resolution_error(&mut self, category: Category, message: String) {
        self.diagnostics
            .resolution_error(&mut self.state.stats, category, message);
    }

    fn missing(&mut self, category: Category, message: String) {
        self.diagnostics
            .emit(Severity::Warn, category, "missing_asset", message);
    }

    fn resolved<T>(
        &mut self,
        category: Category,
        label: std::fmt::Arguments<'_>,
        result: Result<Option<T>>,
    ) -> Option<T> {
        match result {
            Ok(Some(value)) => return Some(value),
            Ok(None) => self.missing(category, format!("{label} not found")),
            Err(err) => self.resolution_error(category, format!("{label}: {err}")),
        }
        None
    }

    fn check_anomalies(&mut self) {
        self.diagnostics
            .check_scene_anomalies(&self.state, &self.state.stats);
    }

    /// Opens a `SceneHost` over an owned `MountedVfs`.
    pub fn open(vfs: MountedVfs) -> Result<Self> {
        Self::open_with_diagnostics(vfs, DiagnosticConfig::from_env())
    }

    pub fn open_with_diagnostics(mut vfs: MountedVfs, config: DiagnosticConfig) -> Result<Self> {
        let generation = vfs.features().generation;
        let is_non_gpda = vfs.features().is_loose_filesystem
            || matches!(
                generation,
                EngineGeneration::CpkAno | EngineGeneration::CpkSsb
            );
        let disc_id = vfs.disc_id().unwrap_or("UNKNOWN").to_string();
        let tables = load_disc_text_tables(&mut vfs)?;

        let (zz1, zz2, zz3) = if is_non_gpda {
            (
                Zz1Table {
                    entries: Vec::new(),
                },
                Zz2Table {
                    records: Vec::new(),
                },
                Zz3Table {
                    records: Vec::new(),
                },
            )
        } else {
            let first = vfs.first_dat()?;
            let script_gpda = first.open_nested("script")?;
            let z1 = Zz1Table::parse(&script_gpda.read_decompressed("zz1.tmp")?)?;
            let z2 = Zz2Table::parse(&script_gpda.read_decompressed("zz2.tmp")?)?;
            let z3 = Zz3Table::parse(&script_gpda.read_decompressed("zz3.tmp")?)?;
            (z1, z2, z3)
        };

        let resolved_scripts = resolve_disc_scripts(&vfs, &tables.script_list)?;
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
            pending_sos_btd_menu: None,
            pending_loose_voice_lip_sync: None,
            pending_loose_voice_name: None,
            pending_document_yield: false,
            pending_gen3_route_ui: None,
            active_gen3_route_ui_var: None,
            pending_local_writes: Vec::new(),
            pending_gen11_clock_end: false,
            gen11_clock_tried: HashMap::new(),
            state: SceneState::default(),
            verify_audio_headers: false,
            diagnostics: RuntimeDiagnostics::new(config),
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

    /// Resolve compact trace entries lazily, only for a visible inspector or explicit dump.
    pub(crate) fn expand_trace(&self, entry: &crate::VmTraceEntry) -> crate::VmTraceEntry {
        let mut expanded = entry.clone();
        if expanded.ir.is_none() {
            if let Some(insn) = self
                .ir_cache
                .get(&entry.script_id)
                .and_then(|s| s.instructions.get(entry.pc))
            {
                if entry.opcode == Some(insn.opcode) {
                    expanded.ir = Some(format!("{:?}", insn.op));
                }
            }
        }
        expanded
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
        let cleaned = query
            .trim()
            .strip_suffix(".dat")
            .or_else(|| query.trim().strip_suffix(".DAT"))
            .unwrap_or(query.trim());
        let entry = self
            .tables
            .script_list
            .find(query)
            .or_else(|| self.tables.script_list.find(cleaned))?;
        self.resolved_scripts.get(entry.script_id)
    }

    pub fn entry_script_id(&self) -> usize {
        if self.generation == EngineGeneration::Gen1_0 {
            for cand in ["s_0000ess0", "s_0000ess1"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::Gen1_1b {
            if let Some(found) = self.tables.script_list.find("A_AA01A") {
                return found.script_id;
            }
            return 0;
        }
        if self.generation == EngineGeneration::Gen2_0b {
            if let Some(found) = self.tables.script_list.find("A01_07AA0") {
                return found.script_id;
            }
        }
        if self.generation == EngineGeneration::Gen2_0c {
            if let Some(found) = self.tables.script_list.find("_0011ess0") {
                return found.script_id;
            }
        }
        if self.generation == EngineGeneration::Gen2_2 {
            if let Some(found) = self.tables.script_list.find("A_K00_prologue") {
                return found.script_id;
            }
            return 0;
        }
        if self.generation == EngineGeneration::Gen3_0 {
            for cand in ["APR_NONE0000", "BST_KIRI0000"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::CpkAno {
            for cand in ["ANO00_00_00_00", "ANO00_00_01_01"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::CpkSsb {
            if let Some(ref map) = self.tables.toaru_map_data {
                for e in &map.entries {
                    let stem = e
                        .ssb_name
                        .strip_suffix(".ssb")
                        .or_else(|| e.ssb_name.strip_suffix(".SSB"))
                        .unwrap_or(&e.ssb_name);
                    if stem.eq_ignore_ascii_case("D1_0700_PAN") {
                        continue;
                    }
                    if let Some(found) = self.tables.script_list.find(stem) {
                        return found.script_id;
                    }
                }
            }
            for r in &self.resolved_scripts {
                if !r.stem.eq_ignore_ascii_case("D1_0700_PAN") {
                    return r.script_id;
                }
            }
            return 0;
        }
        for candidate in ["STARTPOINT", "AASTARTPOINT", "_AASTARTPOINT"] {
            if let Some(found) = self.tables.script_list.find(candidate) {
                return found.script_id;
            }
        }
        0
    }

    /// Returns the first playable story script ID:
    /// - Gen 1.0 (*Yakusoku*): `s_0000ess0`
    /// - Gen 1.1b (*Ookami Kakushi*): `A_AA01A`
    /// - Gen 2.0b (*Tsuisou*): `A01_07AA0`
    /// - Gen 2.0c (*Haganai Portable*): `_0011ess0`
    /// - Gen 2.2 (*Henneko*): `A_K00_prologue`
    /// - `CpkAno` (*Anohana*): `ANO00_00_00_00`
    /// - `CpkSsb` (*Toaru Ensemble*): first non-debug script in `MapData.dat`
    /// - Gen 1.1 / 2.0 / 2.1: script `1` when script `0` is a debug jump menu `STARTPOINT`/`AASTARTPOINT`
    pub fn first_story_script_id(&self) -> usize {
        let entry = self.entry_script_id();
        if matches!(
            self.generation,
            EngineGeneration::Gen1_0
                | EngineGeneration::Gen1_1b
                | EngineGeneration::Gen2_0b
                | EngineGeneration::Gen2_0c
                | EngineGeneration::Gen2_2
                | EngineGeneration::CpkAno
                | EngineGeneration::CpkSsb
        ) {
            return entry;
        }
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

    /// Parses the raw Gen 1.1–2.1 `.obj` bytecode for `script_id` (used by `FlowchartGraph` and CLI tools).
    pub fn parse_obj_public(&mut self, script_id: usize) -> Result<ObjScript> {
        self.parse_obj(script_id)
    }

    /// Parses a Gen 1.0 loose `OBJ\0` script (`data/script/s_*.dat`) for `script_id`.
    pub fn parse_obj_v1_public(&mut self, script_id: usize) -> Result<ObjV1Script> {
        self.parse_obj_v1(script_id)
    }

    /// Parses and returns an *Anohana* `AnoScript` + `AnoMesTable` pair from `SCRIPT.cpk`.
    pub fn parse_ano_public(&mut self, script_id: usize) -> Result<(AnoScript, AnoMesTable)> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds"
                )))
            })?;
        let cpk_bytes = self.vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let cmd_name = format!("{stem}_CMD.DAT");
        let mes_name = format!("{stem}_MES.DAT");
        let cmd_entry = cpk
            .find(&cmd_name)
            .ok_or(EngineError::Vfs(ogw_vfs::VfsError::NotFound(cmd_name)))?;
        let cmd_raw = cpk.read_entry_decompressed(&cpk_bytes, cmd_entry)?;
        let ano = AnoScript::parse(&cmd_raw)?;
        let mes = if let Some(mes_entry) = cpk.find(&mes_name) {
            let mes_raw = cpk.read_entry_decompressed(&cpk_bytes, mes_entry)?;
            AnoMesTable::parse(&mes_raw)?
        } else {
            AnoMesTable {
                messages: Vec::new(),
            }
        };
        Ok((ano, mes))
    }

    /// Parses and returns a *Toaru Ensemble* `.ssb` script from `DATA.cpk`.
    pub fn parse_ssb_public(&mut self, script_id: usize) -> Result<SsbScript> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds"
                )))
            })?;
        let cpk_bytes = self.vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
        let cpk = CpkArchive::parse(&cpk_bytes)?;
        let ssb_name = format!("{stem}.ssb");
        let ssb_entry = cpk
            .find(&ssb_name)
            .ok_or(EngineError::Vfs(ogw_vfs::VfsError::NotFound(ssb_name)))?;
        let ssb_raw = cpk.read_entry_decompressed(&cpk_bytes, ssb_entry)?;
        Ok(SsbScript::parse(&ssb_raw)?)
    }

    /// Parses and lowers `script_id` to unified [`IrScript`] regardless of engine generation.
    pub fn parse_ir_public(&mut self, script_id: usize) -> Result<IrScript> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?;
        if self.generation == EngineGeneration::Gen1_0 {
            let v1 = self.parse_obj_v1(script_id)?;
            Ok(v1.to_ir(Some(script_id), Some(stem)))
        } else if self.generation == EngineGeneration::CpkAno {
            let (ano, mes) = self.parse_ano_public(script_id)?;
            let lookup_map: HashMap<String, usize> = self
                .resolved_scripts
                .iter()
                .map(|r| (r.stem.to_ascii_uppercase(), r.script_id))
                .collect();
            Ok(ano.to_ir(&mes, script_id, &stem, &|target: &str| {
                lookup_map.get(&target.to_ascii_uppercase()).copied()
            }))
        } else if self.generation == EngineGeneration::CpkSsb {
            let ssb = self.parse_ssb_public(script_id)?;
            Ok(ssb.to_ir(script_id, &stem))
        } else {
            let obj = self.parse_obj(script_id)?;
            Ok(IrScript::lower(&obj, Some(script_id), Some(stem)))
        }
    }

    /// Decodes a loose Gen 1.0 `.gim` texture by USRDIR path or stem.
    pub fn resolve_loose_gim_asset(&mut self, path_or_stem: &str) -> Option<ResolvedGimAsset> {
        self.assets
            .resolve_loose_gim(&mut self.vfs, path_or_stem)
            .ok()
            .flatten()
    }

    /// Decodes a named BGM track (Gen 1.0 loose `.adx`, `CpkAno` `BGM.acb`/`BGM.AWB`, or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_bgm(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkAno => self.assets.decode_ano_bgm(&mut self.vfs, path_or_stem),
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => self.assets.decode_loose_bgm(&mut self.vfs, path_or_stem),
        }
    }

    /// Decodes a named SE track (Gen 1.0 loose `.adx` or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_se(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => self.assets.decode_loose_se(&mut self.vfs, path_or_stem),
        }
    }

    /// Decodes a named voice clip (Gen 1.0 loose `.dat`/`.ahx`, `CpkAno` `VOICE.acb`/`VOICE.AWB`, or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_voice(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkAno => self.assets.decode_ano_voice(&mut self.vfs, path_or_stem),
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => Ok(self
                .assets
                .decode_loose_voice(&mut self.vfs, path_or_stem)?
                .map(|(track, _)| track)),
        }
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

    /// Resolves a speaker display name from inline prefix, generation-specific name tables, or `charaname.txt`.
    pub fn resolve_speaker_name(&self, speaker_id: i16, line: &DialogueLine) -> Option<String> {
        if let Some(ref name) = line.speaker_name {
            return Some(name.clone());
        }
        if self.generation == EngineGeneration::CpkAno {
            if let Some(ref name) = self.state.anohana.current_speaker_name {
                if !name.is_empty() {
                    return Some(name.clone());
                }
            }
        }
        if speaker_id >= 0 {
            if self.generation == EngineGeneration::Gen1_1b {
                if let Some(name) = ookami_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen2_0c {
                if let Some(name) = haganai_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen2_2 {
                if let Some(ref table) = self.tables.henneko_names {
                    if let Some(entry) = table
                        .entries
                        .iter()
                        .find(|e| e.id == speaker_id as u32)
                        .or_else(|| table.entries.get(speaker_id as usize))
                    {
                        if !entry.display_name.is_empty() {
                            return Some(entry.display_name.clone());
                        }
                    }
                }
            }
            if self.generation == EngineGeneration::CpkSsb {
                if let Some(name) = toaru_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen3_0 {
                if let Some(name) = self.state.gen3.slot_speaker_names.get(&(speaker_id as u16)) {
                    return Some(name.clone());
                }
                if let Some(name) = gen3_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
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
        let result = if self.generation == EngineGeneration::Gen2_1 {
            // On Oreimo Tsuzuku `EVENT_CG_*` renders `image_bg` flashback backgrounds;
            // gallery CGs remain indexed directly into `image_event` via `CUTIN_SET`.
            self.assets.resolve_image_event_gim(&mut self.vfs, image_id)
        } else {
            self.assets
                .resolve_layer_gim(&mut self.vfs, LayerSlot::EventCg, image_id)
        };
        result.ok().flatten()
    }

    /// Oreimo Tsuzuku renders `EVENT_CG_SET`/`EVENT_CG_DIFF` (`OP 208`/`209`) flashback
    /// backgrounds (`image_bg`) desaturated with a warm tint; mirror that in the post pass.
    fn sync_gen21_flashback_filter(&mut self, duration_ms: u32) {
        if self.generation != EngineGeneration::Gen2_1 {
            return;
        }
        let flashback_active = [LayerSlot::EventCg, LayerSlot::EventCgDiff]
            .iter()
            .any(|slot| {
                self.state
                    .layers
                    .get(slot)
                    .is_some_and(|layer| layer.visible)
            });
        if flashback_active {
            if self.state.color_grading.kind != ColorFilterKind::Flashback
                || self.state.color_grading.target_strength <= 0.001
            {
                self.state.color_grading.set(
                    ColorFilterKind::Flashback,
                    1.0,
                    [1.0, 0.90, 0.75],
                    duration_ms,
                );
            }
        } else if self.state.color_grading.kind == ColorFilterKind::Flashback {
            self.state.color_grading.clear(0);
        }
    }

    pub fn decode_seekmap_gim_asset(&mut self, path: &str) -> Option<ResolvedGimAsset> {
        self.assets
            .decode_seekmap_gim_path(&mut self.vfs, path)
            .ok()
            .flatten()
    }

    /// Reads raw bytes for Gen 2.0c `main_resource.dat/main_resource_data.dat/flowmap.dat/map.dat`.
    pub fn read_haganai_flowmap_dat(&mut self) -> Option<Vec<u8>> {
        let entry = self
            .vfs
            .seekmap()?
            .leaf_entries()
            .find(|e| {
                let p = e.path.to_ascii_lowercase();
                p.contains("flowmap.dat/") && e.name.eq_ignore_ascii_case("map.dat")
            })
            .cloned()?;
        self.vfs.read_seekmap_entry(&entry).ok()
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

    fn take_pending_sos_btd_menu(&mut self) -> Option<MpTopicPresentation> {
        self.pending_sos_btd_menu.take()
    }

    /// Clears all pending cross-step host handoff flags and transient Gen 1.1 clock caches.
    pub fn reset_pending_flags(&mut self) {
        self.pending_mp_blink = None;
        self.pending_mp_camera = None;
        self.pending_mp_sway = None;
        self.pending_mp_topic_yield = false;
        self.pending_sos_btd_menu = None;
        self.pending_loose_voice_lip_sync = None;
        self.pending_loose_voice_name = None;
        self.pending_document_yield = false;
        self.pending_gen3_route_ui = None;
        self.active_gen3_route_ui_var = None;
        self.pending_local_writes.clear();
        self.pending_gen11_clock_end = false;
        self.gen11_clock_tried.clear();
    }

    fn take_pending_loose_voice_lip_sync(&mut self) -> Option<VoicePackEntry> {
        self.pending_loose_voice_lip_sync.take()
    }

    fn take_pending_loose_voice_name(&mut self) -> Option<String> {
        self.pending_loose_voice_name.take()
    }

    fn take_pending_document_yield(&mut self) -> bool {
        std::mem::take(&mut self.pending_document_yield)
    }

    fn take_pending_local_writes(&mut self) -> Vec<(u32, i32)> {
        std::mem::take(&mut self.pending_local_writes)
    }

    fn take_pending_gen11_clock_end(&mut self) -> bool {
        std::mem::take(&mut self.pending_gen11_clock_end)
    }

    /// Selects the next untried `L[125] == <rhs>` branch immediately after a Gen 1.1
    /// (`OP 1001`) room-search loop header, defaulting to `-1` when exhausted or absent.
    /// Verified across all 22 Toradora `OP 1001` sites (e.g. `_0010ESS0` PC 230 requires
    /// visiting both mandatory hotspots before the `-3` exit check succeeds).
    fn next_gen11_clock_result(&mut self, script_id: usize, op_pc: usize) -> i32 {
        let mut candidates = Vec::new();
        if let Some(ir) = self.ir_cache.get(&script_id) {
            for insn in ir.instructions.iter().skip(op_pc + 1).take(16) {
                if let IrOp::CondGuard { clauses } = &insn.op {
                    for c in clauses {
                        if c.scope == ogw_script::VarScope::Local
                            && c.var_id == 125
                            && c.rhs_type == 2
                            && !candidates.contains(&c.rhs_value)
                        {
                            candidates.push(c.rhs_value);
                        }
                    }
                }
            }
        }
        let tried = self
            .gen11_clock_tried
            .entry((script_id, op_pc))
            .or_default();
        let next = candidates
            .into_iter()
            .find(|v| !tried.contains(v))
            .unwrap_or(-1);
        if !tried.contains(&next) {
            tried.push(next);
        }
        next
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
        if self.generation == EngineGeneration::Gen3_0 {
            let stem = self.current_script_stem.as_deref();
            return self
                .assets
                .decode_gen3_se(&mut self.vfs, stem, se_id, se_list);
        }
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
        if self.generation == EngineGeneration::Gen3_0 {
            let stem = self.current_script_stem.as_deref();
            return self
                .assets
                .inspect_gen3_se_header(&mut self.vfs, stem, se_id, se_list);
        }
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
                    entry.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                }
                Ok(None) => {
                    self.missing(
                        Category::Portrait,
                        format!("Portrait/BustUp slot {slot} not found"),
                    );
                    self.state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("Portrait/BustUp slot {slot}: {err}"),
                    );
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
        if self.generation == EngineGeneration::Gen3_0 {
            return None;
        }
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
    /// `OP 800..823` MotionPortrait commands (e.g. `_MP_AMI1`), Gen 1.0 S.O.S. `0x20` (`SOS_TALK`),
    /// or Gen 2.0b S.O.S. II `OP 1700`/`1706` Union commands.
    pub fn find_first_motionportrait_script(&mut self) -> Option<usize> {
        if self.generation == EngineGeneration::Gen3_0 {
            return None;
        }
        let count = self.resolved_scripts.len();
        if self.generation == EngineGeneration::Gen1_0 {
            let mut fallback_sos = None;
            let mut fallback_mp = None;
            for sid in 0..count {
                if let Ok(v1) = self.parse_obj_v1(sid) {
                    let has_sos_start = v1.instructions.iter().any(|i| {
                        i.opcode == 0x20
                            && (i.text.is_some()
                                || (i.raw_args.len() >= 2
                                    && u16::from_le_bytes([i.raw_args[0], i.raw_args[1]]) != 0))
                    });
                    let has_mp_ops = v1
                        .instructions
                        .iter()
                        .any(|i| matches!(i.opcode, 0x66 | 0x67 | 0x6a | 0x6b));
                    if has_sos_start && has_mp_ops {
                        return Some(sid);
                    }
                    if fallback_sos.is_none() && has_sos_start {
                        fallback_sos = Some(sid);
                    }
                    if fallback_mp.is_none() && has_mp_ops {
                        fallback_mp = Some(sid);
                    }
                }
            }
            return fallback_sos.or(fallback_mp);
        }
        if self.generation == EngineGeneration::Gen2_0b {
            for sid in 0..count {
                if self.resolved_scripts[sid]
                    .stem
                    .to_ascii_uppercase()
                    .starts_with("A00_")
                {
                    continue;
                }
                if let Ok(obj) = self.parse_obj(sid) {
                    if obj
                        .instructions
                        .iter()
                        .any(|i| matches!(i.opcode, 1700 | 1702 | 1706))
                    {
                        return Some(sid);
                    }
                }
            }
            return None;
        }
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
                    self.resolution_error(
                        Category::Portrait,
                        format!("MotionPortrait model {model_id}: {err}"),
                    );
                    None
                }
            };

        // Attach companion animated 3D `.fmdl`+`.fskl`+`.fmot` rig (or instantiate it directly
        // when no 2.5D MP_*.dat bundle exists for this model_id) and attach `.fgeo2` stage prop!
        let bundle_hint = actor_opt.as_ref().map(|a| a.bundle_name.clone());
        let rig = self.assets.resolve_3d_rig_for_mp_model(
            &mut self.vfs,
            model_id,
            bundle_hint.as_deref(),
        );
        let rig = match rig {
            Ok(rig) => rig,
            Err(err) => {
                self.resolution_error(
                    Category::Portrait,
                    format!("MotionPortrait rig {model_id}: {err}"),
                );
                None
            }
        };
        if let Some((rig_name, rig_inst, rig_textures, active_mot)) = rig {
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
        if actor_opt.is_none() {
            self.missing(
                Category::Portrait,
                format!("MotionPortrait model {model_id} not found"),
            );
        }
        actor_opt
    }

    fn restore_motionportrait_actor(&mut self, saved: &SavedMotionPortraitState) {
        if self.generation == EngineGeneration::Gen1_0 {
            let variant = saved
                .bundle_name
                .strip_prefix("MPV1_")
                .unwrap_or(&saved.bundle_name);
            self.load_mp_v1_actor(variant);
            if let Some(ref mut actor) = self.state.motion_portrait {
                actor.apply_saved_state(saved);
                actor.topics = self.state.mp_topics.clone();
            }
            return;
        }
        if self.generation == EngineGeneration::Gen2_0b {
            self.load_funi_actor(&saved.bundle_name, 0, None, &[]);
            if let Some(ref mut actor) = self.state.motion_portrait {
                actor.apply_saved_state(saved);
                actor.topics = self.state.mp_topics.clone();
            }
            return;
        }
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
            // Gen 2.0b OP 1704: SOS2_ACTOR_SLOTS — actor slot binding list
            (1704, ObjOperands::FixedI32(vals)) => {
                self.state.sos2_state.active = true;
                if self.state.motion_portrait.is_none() && !vals.is_empty() {
                    self.load_funi_actor("MG_HARU", 0, None, &[]);
                }
            }
            // Gen 2.0b OP 1705: SOS2_CAMERA — indexed camera channel update
            (1705, ObjOperands::MixedWords { words }) => {
                if let Some(ref mut actor) = self.state.motion_portrait {
                    if let Some(&chan) = words.first() {
                        match chan {
                            0 if words.len() >= 4 => {
                                let fov_or_dist = f32::from_bits(words[3]);
                                if fov_or_dist.is_finite() && (1.0..=60.0).contains(&fov_or_dist) {
                                    actor.instance.camera.fov_y_deg = fov_or_dist.max(18.0);
                                }
                            }
                            1 if words.len() >= 3 => {
                                let yaw = f32::from_bits(words[2]);
                                if yaw.is_finite() {
                                    actor.instance.camera.orbit_yaw_deg = yaw.clamp(-30.0, 30.0);
                                }
                            }
                            2 | 3 if words.len() >= 2 => {
                                let dist = f32::from_bits(words[1]);
                                if dist.is_finite() && (1.0..=12.0).contains(&dist) {
                                    actor.instance.camera.distance = dist.clamp(2.2, 8.0);
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
            // Gen 2.0b OP 1706: SOS2_ACTOR_CMD — load/animate `.funi` 3D Union character rig
            (
                1706,
                ObjOperands::Sos2ActorCmd {
                    subcmd,
                    actor,
                    text_param,
                    floats,
                    args_u32,
                    ..
                },
            ) => {
                self.state.sos2_state.active = true;
                if !actor.is_empty() && !self.state.sos2_state.actor_slots.contains(actor) {
                    self.state.sos2_state.actor_slots.push(actor.clone());
                }
                self.load_funi_actor(actor, *subcmd, text_param.as_deref(), args_u32);
                if *subcmd == 0 && floats.len() >= 3 {
                    if let Some(ref mut mp) = self.state.motion_portrait {
                        let yaw = floats[0].clamp(-45.0, 45.0);
                        let pitch = floats[1].clamp(-25.0, 25.0);
                        mp.instance
                            .set_head_pose(pitch * 0.05, yaw * 0.05, 0.0, 180);
                    }
                }
            }
            _ => {}
        }
    }

    fn load_funi_actor(
        &mut self,
        query: &str,
        subcmd: u32,
        preferred_motion: Option<&str>,
        args_u32: &[u32],
    ) {
        let Some(entry) = self.assets.find_funi_entry(query) else {
            self.missing(
                Category::Portrait,
                format!("MotionPortrait .funi {query} not found"),
            );
            return;
        };
        // Slot declaration only (`subcmd=7`) or visibility toggle (`subcmd=6`): avoid reloading rigs.
        if subcmd == 7 {
            return;
        }
        if subcmd == 6 {
            let visible = args_u32.first().copied().unwrap_or(1) != 0;
            if let Some(ref mut mp) = self.state.motion_portrait {
                if mp.bundle_name.eq_ignore_ascii_case(&entry.name) {
                    mp.instance.visible = visible;
                    if visible && mp.instance.alpha < 0.01 {
                        mp.instance.set_alpha(1.0);
                    }
                }
            }
            return;
        }

        // Static background-only `.funi` bundles (`MG_BG*`, no `.fskl` skeleton) supply a BG GIM
        // texture and must not replace the active character actor.
        let q_up = query.trim().to_ascii_uppercase();
        if q_up.starts_with("MG_BG") || q_up.starts_with("MG_CG") {
            match self.assets.load_funi_bg_gim(&mut self.vfs, &entry) {
                Ok(Some(asset)) => {
                    let is_cg = q_up.starts_with("MG_CG");
                    let slot = if is_cg {
                        LayerSlot::EventCg
                    } else {
                        LayerSlot::Background
                    };
                    if is_cg {
                        self.state.stats.cg_resolved += 1;
                    } else {
                        self.state.stats.bg_resolved += 1;
                    }
                    let cmd = LayerImageCmd {
                        layer: slot,
                        image_id: 0,
                        alpha_from: 255,
                        alpha_to: 255,
                        duration_ms: 0,
                        mode: 0,
                        scale_pct: 100,
                    };
                    self.state
                        .layers
                        .insert(slot, VisualLayerState::from_cmd(&cmd, Some(asset)));
                    return;
                }
                Ok(None) => {}
                Err(err) => {
                    self.resolution_error(
                        Category::Asset,
                        format!("Gen 2.0b background .funi {query}: {err}"),
                    );
                    return;
                }
            }
        }

        // Reuse the already-loaded `.funi` rig when the resolved archive matches so subcmds
        // 3..=5 (play action / blink / talk expressions) don't re-decode embedded GIM textures.
        if let Some(ref mut mp) = self.state.motion_portrait {
            if mp.bundle_name.eq_ignore_ascii_case(&entry.name) {
                if let Some(mot) = preferred_motion.filter(|m| !m.trim().is_empty()) {
                    if matches!(subcmd, 4 | 5) {
                        // Blink / talk facial expression lookup in `Actor.csv`.
                        if self.assets.has_union_expression(&mut self.vfs, query, mot) {
                            return;
                        }
                        if let Ok(Some((mname, clip))) =
                            self.assets
                                .load_funi_motion_only(&mut self.vfs, &entry, query, mot)
                        {
                            mp.instance.play_fmot(clip, true);
                            mp.active_motion_name = Some(mname);
                        }
                        return;
                    }
                    let already_playing = mp
                        .active_motion_name
                        .as_deref()
                        .is_some_and(|cur| cur.eq_ignore_ascii_case(mot));
                    if !already_playing {
                        match self
                            .assets
                            .load_funi_motion_only(&mut self.vfs, &entry, query, mot)
                        {
                            Ok(Some((mname, clip))) => {
                                mp.instance.play_fmot(clip, true);
                                mp.active_motion_name = Some(mname);
                            }
                            Ok(None) => {
                                // Some Gen 2.0b scripts pass an `ON,BLINK`/`ON,TALK` expression
                                // label on `subcmd=3` instead of an `ON,ACTION` name.
                                if !self.assets.has_union_expression(&mut self.vfs, query, mot) {
                                    self.missing(
                                        Category::Portrait,
                                        format!(".funi motion {mot} not found"),
                                    );
                                }
                            }
                            Err(err) => self.resolution_error(
                                Category::Portrait,
                                format!(".funi motion {mot}: {err}"),
                            ),
                        }
                    }
                }
                return;
            }
        }
        match self
            .assets
            .load_funi_entry_rig(&mut self.vfs, &entry, preferred_motion)
        {
            Ok(Some((rig_name, mut rig_inst, rig_textures, active_mot))) => {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += rig_textures.len();
                rig_inst.set_viewport(40.0, 0.0, 400.0, 272.0);
                rig_inst.camera.target = [0.0, 1.72, 0.0];
                rig_inst.camera.distance = 2.85;
                let mut mp_actor =
                    MotionPortraitActor::from_3d_rig(0, rig_name, rig_inst, rig_textures);
                mp_actor.active_motion_name = active_mot;
                self.state.motion_portrait = Some(mp_actor);
            }
            Ok(None) => {
                if let Ok(Some(asset)) = self.assets.load_funi_bg_gim(&mut self.vfs, &entry) {
                    self.state.stats.bg_resolved += 1;
                    let cmd = LayerImageCmd {
                        layer: LayerSlot::Background,
                        image_id: 0,
                        alpha_from: 255,
                        alpha_to: 255,
                        duration_ms: 0,
                        mode: 0,
                        scale_pct: 100,
                    };
                    self.state.layers.insert(
                        LayerSlot::Background,
                        VisualLayerState::from_cmd(&cmd, Some(asset)),
                    );
                } else {
                    self.missing(
                        Category::Portrait,
                        format!("MotionPortrait .funi {query} not found"),
                    );
                }
            }
            Err(err) => {
                self.resolution_error(Category::Portrait, format!("Gen 2.0b .funi {query}: {err}"));
            }
        }
    }

    fn load_mp_v1_actor(&mut self, query: &str) {
        if let Some(ref mp) = self.state.motion_portrait {
            let q_low = query.trim().to_ascii_lowercase();
            let q_clean = q_low
                .strip_prefix("mp_")
                .or_else(|| q_low.strip_prefix("data/mp_"))
                .unwrap_or(&q_low);
            let cur_low = mp.bundle_name.to_ascii_lowercase();
            let cur_var = cur_low.strip_prefix("mpv1_").unwrap_or(&cur_low);
            if !q_clean.is_empty() && (cur_var == q_clean || cur_var.starts_with(q_clean)) {
                return;
            }
        }
        match self.assets.resolve_mp_v1_rig(&mut self.vfs, query) {
            Ok(Some((bundle, textures))) => {
                self.state.stats.mp_models_loaded += 1;
                self.state.stats.mp_textures_loaded += textures.len();
                let mut actor = MotionPortraitActor::from_mp_bundle(
                    0,
                    self.current_script_stem.clone(),
                    bundle,
                    textures,
                );
                actor.instance.set_viewport(90.0, -32.0, 300.0, 300.0);
                self.state.motion_portrait = Some(actor);
            }
            Ok(None) => self.missing(
                Category::Portrait,
                format!("MotionPortrait v1 {query} not found"),
            ),
            Err(err) => {
                self.resolution_error(Category::Portrait, format!("Gen 1.0 MP v1 {query}: {err}"));
            }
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
                self.resolution_error(
                    Category::Portrait,
                    format!("Live2D model #{model_id} not found"),
                );
                return None;
            }
            Err(err) => {
                self.resolution_error(
                    Category::Portrait,
                    format!("Live2D model #{model_id}: {err}"),
                );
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
                    self.resolution_error(
                        Category::Portrait,
                        format!("Live2D texture #{tid} not found"),
                    );
                }
                Err(err) => {
                    self.resolution_error(
                        Category::Portrait,
                        format!("Live2D texture #{tid}: {err}"),
                    );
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
            let result = self.assets.resolve_live2d_motion(&mut self.vfs, idle_id);
            if let Some((_p, clip)) = self.resolved(
                Category::Portrait,
                format_args!("Live2D motion #{idle_id}"),
                result,
            ) {
                actor.set_idle_motion_clip(idle_id, clip);
            }
        }
        if let Some(act_id) = saved.active_motion_id {
            let result = self.assets.resolve_live2d_motion(&mut self.vfs, act_id);
            if let Some((path, clip)) = self.resolved(
                Category::Portrait,
                format_args!("Live2D motion #{act_id}"),
                result,
            ) {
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
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D motion #{motion_id} not found"),
                        );
                    }
                    Err(err) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D motion #{motion_id}: {err}"),
                        );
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
            // Subcmd 15: RESET_STATE (Gen 2.0c *Haganai Portable*)
            15 => {
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.reset_state();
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
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D idle motion #{motion_id} not found"),
                        );
                    }
                    Err(err) => {
                        self.resolution_error(
                            Category::Portrait,
                            format!("Live2D idle motion #{motion_id}: {err}"),
                        );
                    }
                }
            }
            // Subcmd 19: SET_SPECIAL_STATE (Gen 2.0c)
            19 => {
                let enabled = args_u32.first().copied().unwrap_or(0) != 0;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_special_state(enabled);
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
            // Subcmd 22: SET_LAYER_FLAG (Gen 2.0c)
            22 => {
                let flag = args_u32.first().copied().unwrap_or(0);
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_layer_flag(flag);
                }
            }
            // Subcmd 24: SET_TINT_RGB `(r, g, b, duration_ms)` (Gen 2.0c; `slot_or_all < 0` tints all active slots)
            24 => {
                let r = args_u32.first().copied().unwrap_or(255).min(255) as u8;
                let g = args_u32.get(1).copied().unwrap_or(255).min(255) as u8;
                let b = args_u32.get(2).copied().unwrap_or(255).min(255) as u8;
                let duration_ms = args_u32.get(3).copied().unwrap_or(0);
                if (slot as i32) < 0 {
                    for actor in self.state.live2d_portraits.values_mut() {
                        actor.set_tint_u8(r, g, b, duration_ms);
                    }
                } else if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_tint_u8(r, g, b, duration_ms);
                }
            }
            _ => {}
        }
    }

    fn parse_obj(&mut self, script_id: usize) -> Result<ObjScript> {
        let (entry, stem) = {
            let r = self.resolved_scripts.get(script_id).ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?;
            (r.obj_entry.clone(), r.stem.clone())
        };
        let raw = self.vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        if GpdaArchive::is_gpda(&dec) {
            let gpda = GpdaArchive::parse(&dec)?;
            let want_gz = format!("{stem}.obj.gz");
            let want_obj = format!("{stem}.obj");
            let obj_idx = gpda
                .entries()
                .iter()
                .position(|e| {
                    e.name.eq_ignore_ascii_case(&want_gz)
                        || e.name.eq_ignore_ascii_case(&want_obj)
                        || e.name.to_ascii_lowercase().ends_with(".obj.gz")
                        || e.name.to_ascii_lowercase().ends_with(".obj")
                })
                .ok_or_else(|| {
                    EngineError::Vfs(ogw_vfs::VfsError::NotFound(format!(
                        "nested .obj inside {}",
                        entry.path
                    )))
                })?;
            let obj_bytes = maybe_gunzip(gpda.entry_bytes(obj_idx)?)?;
            return Ok(ObjScript::parse(&obj_bytes, self.generation)?);
        }
        Ok(ObjScript::parse(&dec, self.generation)?)
    }

    fn parse_obj_v1(&mut self, script_id: usize) -> Result<ObjV1Script> {
        let path = self
            .resolved_scripts
            .get(script_id)
            .and_then(|r| r.loose_umd_path.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} has no loose Gen 1.0 script path"
                )))
            })?;
        let raw = self.vfs.read_virtual(&path)?;
        Ok(ObjV1Script::parse(&raw)?)
    }

    fn parse_voicepack(&mut self, script_id: usize) -> Result<Option<VoicePack>> {
        let (vp_entry, stem) = match self.resolved_scripts.get(script_id) {
            Some(r) => (r.voicepack_entry.clone(), r.stem.clone()),
            None => return Ok(None),
        };
        match vp_entry {
            Some(entry) => {
                let raw = self.vfs.read_seekmap_entry(&entry)?;
                if self.generation == EngineGeneration::Gen3_0 && GpdaArchive::is_gpda(&raw) {
                    if let Ok(gpda) = GpdaArchive::parse(&raw) {
                        let want_gz = format!("{stem}.dat.gz");
                        if let Some((idx, _)) =
                            gpda.entries()
                                .iter()
                                .enumerate()
                                .find(|(_, e)| e.name.eq_ignore_ascii_case(&want_gz))
                                .or_else(|| {
                                    gpda.entries().iter().enumerate().find(|(_, e)| {
                                        e.name.to_ascii_lowercase().ends_with(".dat.gz")
                                    })
                                })
                        {
                            let inner = gpda.entry_bytes(idx)?;
                            return Ok(Some(VoicePack::parse(inner)?));
                        }
                    }
                }
                Ok(Some(VoicePack::parse(&raw)?))
            }
            None => Ok(None),
        }
    }
}

impl VmHost for SceneHost {
    fn on_ir_step(&mut self, script_id: usize, pc: usize, op: &IrOp) {
        if matches!(op, IrOp::ScriptHeader { .. }) && self.generation == EngineGeneration::Gen1_1b {
            self.state.ookami.alt_scene = false;
        }
        let opcode = self
            .ir_cache
            .get(&script_id)
            .and_then(|s| s.instructions.get(pc))
            .map(|i| i.opcode);
        self.diagnostics.step(script_id, pc, opcode, op);
    }

    fn on_var_write(&mut self, scope: ogw_script::VarScope, id: u32, old: i32, new: i32) {
        self.diagnostics.var_write(scope, id, old, new);
    }

    fn wants_branch_expressions(&self) -> bool {
        self.diagnostics.config().trace_vm
    }

    fn on_branch_eval(&mut self, _: usize, _: usize, expr: &str, result: bool, target: usize) {
        self.diagnostics.branch(expr, result, target);
    }

    fn on_unhandled_op(&mut self, script_id: usize, pc: usize, opcode: u16, detail: &str) {
        self.diagnostics.position(script_id, pc);
        self.diagnostics.emit_with_context(
            Severity::Warn,
            Category::Vm,
            "unhandled_op",
            format!("Unhandled OP {opcode} ({detail})"),
            Some(serde_json::json!({"opcode": opcode, "detail":detail})),
        );
    }

    fn on_invalid_target(
        &mut self,
        script_id: usize,
        pc: usize,
        kind: &str,
        target: usize,
        len: usize,
    ) {
        self.diagnostics.position(script_id, pc);
        self.diagnostics.emit_with_context(
            Severity::Error,
            Category::Vm,
            "invalid_target",
            format!("{kind} target {target} outside script (length {len})"),
            Some(serde_json::json!({"kind":kind, "target":target, "script_len":len})),
        );
    }

    fn load_script(&mut self, script_id: usize) -> ogw_script::Result<IrScript> {
        self.state
            .visited_flowchart_nodes
            .insert(format!("SCRIPT_{script_id:03}"));
        if let Some(entry) = self.resolved_scripts.get(script_id) {
            self.current_script_stem = Some(entry.stem.clone());
            self.diagnostics.script(script_id, &entry.stem);
        } else {
            self.diagnostics.emit(
                Severity::Error,
                Category::Vm,
                "invalid_script",
                format!("Script #{script_id} not found"),
            );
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
        let mut ir = if self.generation == EngineGeneration::Gen1_0 {
            let v1 = self.parse_obj_v1(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            v1.to_ir(Some(script_id), Some(stem.clone()))
        } else if self.generation == EngineGeneration::CpkAno {
            let (ano, mes) = self.parse_ano_public(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            let lookup_map: HashMap<String, usize> = self
                .resolved_scripts
                .iter()
                .map(|r| (r.stem.to_ascii_uppercase(), r.script_id))
                .collect();
            ano.to_ir(&mes, script_id, &stem, &|target: &str| {
                lookup_map.get(&target.to_ascii_uppercase()).copied()
            })
        } else if self.generation == EngineGeneration::CpkSsb {
            let ssb = self.parse_ssb_public(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            if let Some(ref map) = self.tables.toaru_map_data {
                if map.entries.iter().any(|e| {
                    e.ssb_name
                        .to_ascii_uppercase()
                        .starts_with(&stem.to_ascii_uppercase())
                }) {
                    self.state.toaru.current_day_hour_tag = Some(stem.clone());
                    self.state
                        .toaru
                        .unlocked_scenario_ids
                        .insert(script_id as u32);
                }
            }
            ssb.to_ir(script_id, &stem)
        } else {
            let obj = self.parse_obj(script_id).map_err(|e| match e {
                EngineError::Script(se) => se,
                EngineError::Vfs(ve) => ScriptError::Vfs(ve),
                other => ScriptError::VmError(other.to_string()),
            })?;
            IrScript::lower(&obj, Some(script_id), Some(stem.clone()))
        };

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
                    self.resolution_error(
                        Category::Translation,
                        format!("translation override {}: {err}", tr_path.display()),
                    );
                }
            }
        }

        // Build O(1) mapping from `insn_index -> voicepack_entry_index` for all voiced lines.
        // Companion voicepacks deduplicate repeated `voice_id`s in order of first appearance
        // (verified 0 missing across all scripts in Oreimo 2 D2, Haruhi 2, Ookami, and Haganai).
        let mut ord_map = HashMap::new();
        let mut voice_id_to_ord: HashMap<i16, usize> = HashMap::new();
        let mut next_ord = 0usize;
        for insn in &ir.instructions {
            if let IrOp::ShowDialogue { voice_id, .. } = &insn.op {
                if *voice_id >= 0 {
                    let ord = *voice_id_to_ord.entry(*voice_id).or_insert_with(|| {
                        let id = next_ord;
                        next_ord += 1;
                        id
                    });
                    ord_map.insert(insn.source_index, ord);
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
                    self.resolution_error(
                        Category::Audio,
                        format!("voicepack for script #{script_id}: {err}"),
                    );
                    self.voicepack_cache.insert(script_id, None);
                }
            }
        }

        self.ir_cache.insert(script_id, ir.clone());
        Ok(ir)
    }

    fn resolve_script_name(&mut self, name: &str) -> Option<usize> {
        let id = self.find_script(name).map(|r| r.script_id);
        if id.is_none() {
            self.diagnostics.emit(
                Severity::Error,
                Category::Vm,
                "invalid_script",
                format!("Script {name} not found"),
            );
        }
        id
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
            self.sync_gen21_flashback_filter(0);
            return;
        }
        match self
            .assets
            .resolve_layer_gim(&mut self.vfs, cmd.layer, cmd.image_id)
        {
            Ok(asset) => {
                if asset.is_none() {
                    self.missing(
                        Category::Asset,
                        format!("Layer {:?} image {} not found", cmd.layer, cmd.image_id),
                    );
                }
                if let Some(ref resolved) = asset {
                    if self.generation == EngineGeneration::Gen2_0c {
                        match cmd.layer {
                            LayerSlot::Background
                            | LayerSlot::BackgroundOverlay
                            | LayerSlot::BackgroundSub
                            | LayerSlot::EventCg => {
                                self.state.stats.bg_resolved += 1;
                                if cmd.layer == LayerSlot::Background {
                                    self.update_location_from_bg_path(&resolved.path);
                                }
                            }
                            LayerSlot::EventCgDiff | LayerSlot::CutIn | LayerSlot::CutInAlt => {
                                self.state.stats.cg_resolved += 1;
                                let cg_key =
                                    format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                                self.state.unlocked_cgs.insert(cg_key);
                            }
                            LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                                self.state.stats.effect_resolved += 1
                            }
                        }
                    } else if self.generation == EngineGeneration::Gen2_1 {
                        match cmd.layer {
                            LayerSlot::Background
                            | LayerSlot::BackgroundOverlay
                            | LayerSlot::BackgroundSub
                            | LayerSlot::EventCg
                            | LayerSlot::EventCgDiff => {
                                self.state.stats.bg_resolved += 1;
                                if cmd.layer == LayerSlot::Background {
                                    self.update_location_from_bg_path(&resolved.path);
                                }
                            }
                            LayerSlot::CutIn | LayerSlot::CutInAlt => {
                                self.state.stats.cg_resolved += 1;
                                let cg_key =
                                    format!("{}:{}", format_disc_id(&self.disc_id), cmd.image_id);
                                self.state.unlocked_cgs.insert(cg_key);
                            }
                            LayerSlot::EffectOverlay | LayerSlot::Auxiliary(_) => {
                                self.state.stats.effect_resolved += 1
                            }
                        }
                    } else {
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
                }
                let active_to_color =
                    self.state.scene_transition.is_active() && self.state.scene_transition.to_color;
                if !active_to_color
                    && matches!(
                        cmd.layer,
                        LayerSlot::Background | LayerSlot::EventCg | LayerSlot::EventCgDiff
                    )
                    && cmd.duration_ms > 0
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
                self.sync_gen21_flashback_filter(cmd.duration_ms);
            }
            Err(err) => {
                self.resolution_error(
                    Category::Asset,
                    format!("layer {:?} img={}: {err}", cmd.layer, cmd.image_id),
                );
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
        // Verified empirically on Gen 1.1 (*Toradora! Portable!*, ULJS-00186):
        // `bgm.afs` has 17 tracks (`OP 600` IDs 0..=16), while all 22 `OP 602`
        // (`channel == 1`) IDs (25..=195) are valid ADX ambient loops inside `se.afs` (197 entries).
        if self.generation == EngineGeneration::Gen1_1 && channel == 1 {
            self.on_play_se(track_id, volume_pct);
            if let Some(label) = self.state.last_se_label.clone() {
                if let Some(slot) = self.state.active_bgm_label.get_mut(1) {
                    *slot = Some(label);
                }
            }
            return;
        }
        if self.verify_audio_headers {
            match self.assets.inspect_bgm_header(&self.vfs, channel, track_id) {
                Ok(Some(hdr)) => {
                    self.state.stats.bgm_headers_ok += 1;
                    if let Some(slot) = self.state.active_bgm_label.get_mut(usize::from(channel)) {
                        *slot = Some(hdr.track_label);
                    }
                }
                Ok(None) => self.missing(
                    Category::Audio,
                    format!("BGM channel {channel} track {track_id} not found"),
                ),
                Err(err) => {
                    self.resolution_error(
                        Category::Audio,
                        format!("BGM ch={channel} track={track_id}: {err}"),
                    );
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
            fade_ms: 0,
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
            let result = if self.generation == EngineGeneration::Gen3_0 {
                let stem = self.current_script_stem.as_deref();
                self.assets
                    .inspect_gen3_se_header(&mut self.vfs, stem, se_id, se_list)
            } else {
                self.assets.inspect_se_header(&mut self.vfs, se_id, se_list)
            };
            match result {
                Ok(Some(hdr)) => {
                    self.state.stats.se_headers_ok += 1;
                    self.state.last_se_label = Some(hdr.track_label);
                }
                Ok(None) => self.missing(Category::Audio, format!("SE {se_id} not found")),
                Err(err) => {
                    self.resolution_error(Category::Audio, format!("SE id={se_id}: {err}"));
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

    fn on_bg_preload(&mut self, bg_id_a: i32, bg_id_b: i32) {
        self.state.haganai.preloaded_bgs = [bg_id_a, bg_id_b];
    }

    fn on_dual_bg_effect(
        &mut self,
        _mode_a: i32,
        _mode_b: i32,
        _mode_c: i32,
        id_a: i32,
        id_b: i32,
    ) {
        self.state.haganai.last_dual_bg_ids = [id_a, id_b];
    }

    fn on_layer_fx_229(&mut self, mode: i32, duration_ms: u32) {
        self.state.haganai.last_layer_fx_229 = Some((mode, duration_ms));
    }

    fn on_keyword_unlock(&mut self, keyword_id: u32) {
        let (symbol, display_name) = self
            .tables
            .vl_flags
            .as_ref()
            .and_then(|vl| {
                vl.entries
                    .iter()
                    .find(|e| !e.is_global && e.var_id == keyword_id)
            })
            .map(|e| {
                let disp = e
                    .comment
                    .clone()
                    .filter(|c| !c.trim().is_empty())
                    .unwrap_or_else(|| e.name.clone());
                (e.name.clone(), disp)
            })
            .unwrap_or_else(|| {
                (
                    format!("VL_KEYWORD_{keyword_id}"),
                    format!("Keyword #{keyword_id}"),
                )
            });

        if !self
            .state
            .haganai
            .unlocked_keywords
            .iter()
            .any(|k| k.keyword_id == keyword_id)
        {
            self.state
                .haganai
                .unlocked_keywords
                .push(HaganaiKeywordRecord {
                    keyword_id,
                    symbol: symbol.clone(),
                    display_name: display_name.clone(),
                });
        }
        self.state.keyword_toast = Some(HaganaiKeywordToast {
            keyword_id,
            symbol,
            display_name,
            remaining_secs: 3.5,
        });
    }

    fn on_aaa_command(&mut self, opcode: u16, _mnemonic: &str, operands: &ObjOperands) {
        self.state.haganai.aaa_active = true;
        match (opcode, operands) {
            // OP 1007: bind AAA slot -> character_id
            (1007, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let char_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, char_id));
                entry.character_id = char_id;
                entry.visible = true;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                    actor.set_visible(true);
                }
            }
            // OP 1008: hide AAA slot
            (1008, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.visible = false;
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_visible(false);
                }
            }
            // OP 1011: AAA slot alpha fade
            (1011, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let alpha = (vals.get(1).copied().unwrap_or(255).clamp(0, 255) as f32) / 255.0;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.alpha = alpha;
                    entry.visible = alpha > 0.001;
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.tint[3] = alpha;
                    actor.set_visible(alpha > 0.001);
                }
            }
            // OP 1014: AAA model/texture pack preset (slot, base_model_id, tex_ids...)
            (
                1014,
                ObjOperands::HaganaiAaaExprPreset {
                    slot,
                    base_expr,
                    expr_ids,
                },
            ) => {
                let char_id = self
                    .state
                    .haganai
                    .aaa_slots
                    .get(slot)
                    .map(|s| s.character_id)
                    .unwrap_or(*slot);
                let _ = (base_expr, expr_ids);
                self.state
                    .haganai
                    .aaa_slots
                    .entry(*slot)
                    .or_insert_with(|| default_aaa_slot(*slot, char_id));
            }
            // OP 1015: AAA lip-sync / character binding
            (1015, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let char_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, char_id));
                entry.character_id = char_id;
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.character_id = char_id;
                }
            }
            // OP 1016: AAA slot position offset
            (1016, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let px = vals.get(1).copied().unwrap_or(0);
                let py = vals.get(2).copied().unwrap_or(0);
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                entry.pos_x = px;
                entry.pos_y = py;
            }
            // OP 1017: AAA slot idle motion
            (1017, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let motion_id = vals.get(1).copied().unwrap_or(0).max(0) as usize;
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                entry.idle_motion_id = Some(motion_id as u32);
                let result = self.assets.resolve_live2d_motion(&mut self.vfs, motion_id);
                if let Some((_p, clip)) = self.resolved(
                    Category::Portrait,
                    format_args!("Live2D motion #{motion_id}"),
                    result,
                ) {
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.set_idle_motion_clip(motion_id, clip);
                    }
                }
            }
            // OP 1019: AAA slot scale (f32 bits in words 1 & 2)
            (1019, ObjOperands::MixedWords { words }) => {
                let slot = words.first().copied().unwrap_or(0);
                let sx = words.get(1).map(|&w| f32::from_bits(w)).unwrap_or(1.0);
                let sy = words.get(2).map(|&w| f32::from_bits(w)).unwrap_or(sx);
                let entry = self
                    .state
                    .haganai
                    .aaa_slots
                    .entry(slot)
                    .or_insert_with(|| default_aaa_slot(slot, slot));
                if sx.is_finite() && sy.is_finite() && sx > 0.0 && sy > 0.0 {
                    entry.scale_x = sx;
                    entry.scale_y = sy;
                }
            }
            // OP 1026: AAA timed motion cue
            (1026, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let motion_id = vals.get(1).copied().unwrap_or(0).max(0) as usize;
                let result = self.assets.resolve_live2d_motion(&mut self.vfs, motion_id);
                if let Some((path, clip)) = self.resolved(
                    Category::Portrait,
                    format_args!("Live2D motion #{motion_id}"),
                    result,
                ) {
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                        actor.play_motion_clip(motion_id, name, clip, false);
                    }
                }
            }
            // OP 1027: AAA timed expression cue
            (1027, ObjOperands::FixedI32(vals)) => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u32;
                let expr_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                if let Some(entry) = self.state.haganai.aaa_slots.get_mut(&slot) {
                    entry.expr_id = Some(expr_id);
                }
                if let Some(actor) = self.state.live2d_portraits.get_mut(&slot) {
                    actor.set_expression_id(expr_id, 1.0);
                }
            }
            _ => {}
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_aaa_dialogue(
        &mut self,
        script_id: usize,
        insn_index: usize,
        voice_id: u32,
        speaker_id: i32,
        line: &DialogueLine,
        pos_x: u32,
        pos_y: u32,
        scale: f32,
        duration_ms: u32,
        fade_ms: u32,
    ) {
        self.state.haganai.aaa_active = true;
        let speaker_name = if speaker_id >= 0 {
            haganai_speaker_name(speaker_id as i16).map(str::to_string)
        } else {
            None
        };
        let dur = duration_ms.max(800);
        let bubble = HaganaiAaaBubbleState {
            voice_id,
            speaker_id,
            speaker_name: speaker_name.clone(),
            text: line.plain_text(),
            pos_x,
            pos_y,
            scale: if scale.is_finite() && scale > 0.05 {
                scale
            } else {
                1.0
            },
            remaining_ms: dur as f32,
            duration_ms: dur,
            fade_ms,
            bubble_slot: self.state.haganai.aaa_bubbles.len() as u32,
            bubble_style: 0,
        };
        // Keep floating bubbles bounded (max 4 concurrent)
        if self.state.haganai.aaa_bubbles.len() >= 4 {
            self.state.haganai.aaa_bubbles.remove(0);
        }
        self.state.haganai.aaa_bubbles.push(bubble);

        // Record in backlog and trigger voice cue
        self.state.backlog.push_back(BacklogEntry {
            script_id,
            insn_index,
            speaker: speaker_name,
            line: line.clone(),
            voice_id: voice_id as i16,
            voice_name: None,
            voice_volume: 1.0,
        });
        while self.state.backlog.len() > MAX_BACKLOG_ENTRIES {
            self.state.backlog.pop_front();
        }
        if voice_id > 0 {
            self.state.audio_cues.push(AudioCue::PlayVoice {
                voice_id,
                script_id,
                insn_index,
                lip_sync: None,
            });
        }
    }

    fn on_flowmap_node(&mut self, node_id: u32) {
        self.state.haganai.current_flowmap_node = Some(node_id);
        self.state.haganai.visited_flowmap_nodes.insert(node_id);
        self.state
            .visited_flowchart_nodes
            .insert(format!("HAGANAI_NODE_{node_id:03}"));
    }

    fn on_haganai_mode(&mut self, enable: bool, mode_id: u32) {
        self.state.haganai.active_mode_enabled = enable;
        self.state.haganai.active_mode_id = Some(mode_id);
        if !enable && mode_id == 3 {
            self.state.haganai.aaa_active = false;
            self.state.haganai.aaa_bubbles.clear();
        }
    }

    fn on_tomo_rank_check(&mut self) -> Option<i32> {
        let rank = self.state.haganai.compute_tomo_rank();
        self.state.haganai.last_tomo_rank = Some(rank);
        Some(rank)
    }

    fn on_layer_group(&mut self, begin: bool, group_id: i32) -> bool {
        if begin {
            self.state.ookami.layer_group_stack.push(group_id);
        } else if let Some(pos) = self
            .state
            .ookami
            .layer_group_stack
            .iter()
            .rposition(|&id| id == group_id)
        {
            self.state.ookami.layer_group_stack.remove(pos);
        }
        true
    }

    fn on_actpedia_unlock(&mut self, ap_id: u32, update_level: u32, message: &str) {
        self.state
            .ookami
            .actpedia_unlocked
            .insert(ap_id, update_level);
        if !message.trim().is_empty() {
            let msg = message.replace('_', " ");
            self.state.ookami.actpedia_toast = Some(msg.clone());
            self.state.banner_text = Some(msg);
            self.state.banner_remaining_secs = 2.6;
        }
    }

    fn on_manpu(&mut self, manpu_id: i32, slot: i32, ox: i32, oy: i32, flag: i32) {
        if manpu_id < 0 || flag == 0 {
            self.state.henneko.manpu_id = None;
        } else {
            self.state.henneko.manpu_id = Some(manpu_id);
            self.state.henneko.manpu_slot = slot;
            self.state.henneko.manpu_ox = ox;
            self.state.henneko.manpu_oy = oy;
        }
    }

    fn on_daihinmin(&mut self, opcode: u16, match_id: i32, _next_script_id: Option<i32>) {
        if opcode == 1004 {
            self.state.henneko.daihinmin_match_id = Some(match_id);
            self.state.banner_text = Some(format!("大富豪 Match #{match_id}"));
            self.state.banner_remaining_secs = 2.0;
        } else if opcode == 1005 {
            self.state.henneko.daihinmin_match_id = None;
        }
    }

    fn on_speaker_name(&mut self, name: &str) {
        let trimmed = name.trim();
        self.state.anohana.current_speaker_name =
            (!trimmed.is_empty()).then(|| trimmed.to_string());
    }

    fn on_play_voice_by_name(&mut self, name: &str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.pending_loose_voice_name = Some(trimmed.to_string());
            self.state.audio_cues.push(AudioCue::PlayNamedVoice {
                path: trimmed.to_string(),
                lip_sync: None,
            });
        }
    }

    fn on_play_bgm_by_name(&mut self, name: &str, fade_ms: u32) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.state.active_bgm_label[0] = Some(trimmed.to_string());
            let bgm_key = format!("{}:{trimmed}", format_disc_id(&self.disc_id));
            self.state.unlocked_bgms.insert(bgm_key);
            self.state.audio_cues.push(AudioCue::PlayNamedBgm {
                path: trimmed.to_string(),
                volume: 0.85,
                fade_ms,
            });
        }
    }

    fn on_play_se_by_name(&mut self, name: &str) {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            self.state.last_se_label = Some(trimmed.to_string());
            self.state.audio_cues.push(AudioCue::PlayNamedSe {
                path: trimmed.to_string(),
                volume: 0.90,
            });
        }
    }

    fn on_load_bg_by_name(&mut self, name: &str, _sub: u16) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            return;
        }
        let result = match self.generation {
            EngineGeneration::CpkAno => self.assets.resolve_ano_psp_tex(&mut self.vfs, trimmed),
            EngineGeneration::CpkSsb => self.assets.resolve_toaru_gim(&mut self.vfs, trimmed),
            _ => self.assets.resolve_loose_gim(&mut self.vfs, trimmed),
        };
        let resolved = self.resolved(Category::Asset, format_args!("BG {trimmed}"), result);
        if let Some(asset) = resolved {
            self.state.stats.bg_resolved += 1;
            let cg_stem = trimmed
                .rsplit('/')
                .next()
                .unwrap_or(trimmed)
                .to_ascii_lowercase();
            if cg_stem.starts_with("eve") || cg_stem.starts_with("cg") {
                self.state
                    .unlocked_cgs
                    .insert(format!("{}:{cg_stem}", format_disc_id(&self.disc_id)));
                self.state.stats.cg_resolved += 1;
            }
            let cmd = LayerImageCmd {
                layer: LayerSlot::Background,
                image_id: 0,
                alpha_from: 255,
                alpha_to: 255,
                duration_ms: 0,
                mode: 0,
                scale_pct: 100,
            };
            self.state.layers.insert(
                LayerSlot::Background,
                VisualLayerState::from_cmd(&cmd, Some(asset)),
            );
        }
    }

    fn on_load_sprite_by_name(&mut self, slot: u16, name: &str) {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            if slot == u16::MAX {
                match self.generation {
                    EngineGeneration::CpkAno => {
                        self.state.portraits.clear();
                        self.state.anohana.active_sprite_slots.clear();
                    }
                    EngineGeneration::CpkSsb => {
                        self.state.portraits.clear();
                        self.state.toaru.active_actors.clear();
                    }
                    _ => {}
                }
            }
            return;
        }
        match self.generation {
            EngineGeneration::CpkAno => {
                self.state
                    .anohana
                    .active_sprite_slots
                    .insert(slot, trimmed.to_string());
                if trimmed.to_ascii_lowercase().ends_with(".gmo") {
                    let model = self.assets.load_ano_gmo(&mut self.vfs, trimmed);
                    self.resolved(Category::Portrait, format_args!("Gmo {trimmed}"), model);
                    return;
                }
                let result = self.assets.resolve_ano_psp_portrait(
                    &mut self.vfs,
                    trimmed,
                    self.tables.ano_uv_table.as_ref(),
                );
                if let Some(asset) = self.resolved(
                    Category::Portrait,
                    format_args!("Sprite {trimmed} slot {slot}"),
                    result,
                ) {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                    // `(0x00, 0xFE)` preloads the sprite slot; `(0x00, 0xE7 sub=5)` displays it.
                }
            }
            EngineGeneration::CpkSsb => {
                self.state
                    .toaru
                    .active_actors
                    .insert(slot, trimmed.to_string());
                if trimmed.to_ascii_lowercase().ends_with(".lbd") {
                    let result = self.assets.resolve_toaru_lbd(&mut self.vfs, trimmed);
                    if let Some(lbd) = self.resolved(
                        Category::Portrait,
                        format_args!("Live2D .lbd {trimmed} slot {slot}"),
                        result,
                    ) {
                        if let Ok(moc) = lbd.parse_moc() {
                            let mut textures = Vec::new();
                            let mut tex_ids = Vec::new();
                            let mut tex_paths = Vec::new();
                            for (i, gim_bytes) in lbd.gim_atlases().iter().enumerate() {
                                if let Ok(gim) = ogw_gfx::decode_gim(gim_bytes) {
                                    tex_ids.push(i);
                                    tex_paths.push(format!("{trimmed}#tex{i}"));
                                    textures.push(Arc::new(gim));
                                }
                            }
                            if !textures.is_empty() {
                                let mut actor = Live2dPortraitActor::new(
                                    u32::from(slot),
                                    0,
                                    format!("DATA.cpk/{trimmed}"),
                                    Arc::new(moc),
                                    tex_ids,
                                    tex_paths,
                                    textures,
                                );
                                actor.visible = true;
                                self.state.live2d_portraits.insert(u32::from(slot), actor);
                                self.state.stats.live2d_models_loaded += 1;
                                self.state.stats.portrait_resolved += 1;
                            }
                        }
                    }
                    return;
                }
                let result = self.assets.resolve_toaru_gim(&mut self.vfs, trimmed);
                if let Some(asset) = self.resolved(
                    Category::Portrait,
                    format_args!("Sprite {trimmed} slot {slot}"),
                    result,
                ) {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset(asset.path, asset.layers);
                    p.show(255, 255, 0);
                }
            }
            _ => {}
        }
    }

    fn on_keyword_unlock_raw(&mut self, raw: &[u8]) {
        if raw.len() >= 2 {
            let kw_id = u16::from_le_bytes([raw[0], raw[1]]) as u32;
            self.state.anohana.unlocked_keywords.insert(kw_id);
            let title = self
                .tables
                .ano_key_table
                .as_ref()
                .and_then(|t| t.titles.get(kw_id as usize).cloned())
                .unwrap_or_else(|| format!("Keyword #{kw_id}"));
            self.state.banner_text = Some(format!("今日の思い出: {title}"));
            self.state.banner_remaining_secs = 2.6;
        }
    }

    fn on_gen3_event(&mut self, event: &Gen3Event) {
        self.handle_gen3_event(event);
    }

    fn on_game_command(&mut self, opcode: u16, mnemonic: &str, operands: &ObjOperands) {
        self.dispatch_game_command(opcode, mnemonic, operands);
    }

    fn dispatch_game_command(
        &mut self,
        opcode: u16,
        _mnemonic: &str,
        operands: &ObjOperands,
    ) -> bool {
        // --- Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) loose-asset & S.O.S. commands ---
        if self.generation == EngineGeneration::Gen1_0 {
            return self.handle_gen10_game_command(opcode, operands);
        }
        // --- Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II & Phase-Jump commands ---
        if self.generation == EngineGeneration::Gen2_0b
            && self.handle_gen20b_game_command(opcode, operands)
        {
            return true;
        }
        // --- CpkAno (*Anohana*) sprite, window, layer-toggle, and time-of-day commands ---
        if self.generation == EngineGeneration::CpkAno
            && self.handle_cpk_ano_game_command(opcode, operands)
        {
            return true;
        }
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
            // OP 516: CHARA_MODE_516 — Gen 2.2 (*Henneko*) Stony Cat accessory toggle `[slot, 0, enable, 0, acc_id, 0]`.
            (516, ObjOperands::FixedI16(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let slot = vals.first().copied().unwrap_or(0);
                let enable = vals.get(2).copied().unwrap_or(0) != 0;
                let acc_id = vals.get(4).copied().unwrap_or(0);
                let key = format!("slot{slot}_acc{acc_id}");
                if enable {
                    if !self.state.henneko.active_accessories.contains(&key) {
                        self.state.henneko.active_accessories.push(key);
                    }
                } else {
                    self.state.henneko.active_accessories.retain(|k| k != &key);
                }
            }
            // OP 708: ALT_SCENE_MARK — Gen 1.1b alternate-branch/variant scene marker.
            (708, _) if self.generation == EngineGeneration::Gen1_1b => {
                self.state.ookami.alt_scene = true;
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
            // OP 900: FLOW_LINK — Gen 2.2 (*Henneko*) numeric flowchart checkpoint `[group, node]`.
            (900, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let group = vals.first().copied().unwrap_or(0);
                let node = vals.get(1).copied().unwrap_or(-1);
                let key = if node >= 0 {
                    format!("HENNEKO_FLOW_{group}_{node}")
                } else {
                    format!("HENNEKO_FLOW_{group}")
                };
                self.state.visited_flowchart_nodes.insert(key);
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
            // OP 1000: SYS_TRANSITION — Gen 2.x UI/cut-in transition parameters (word[4] = f32 speed in Oreimo).
            (1000, ObjOperands::MixedWords { words }) => {
                if let Some(&bits) = words.get(4) {
                    let speed = f32::from_bits(bits);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
                self.state.last_sys_transition = Some(words.clone());
            }
            (1000, ObjOperands::FixedI32(vals)) => {
                self.state.last_sys_transition = Some(vals.iter().map(|&v| v as u32).collect());
            }
            // OP 1001: SYS_CLOCK_END — Toradora room-cleaning/search step callback.
            // Signals the runtime to advance `L[125]` through the script's untried search
            // result branches with `L[120] = 1` (clock elapsed) so mandatory-hotspot loops
            // (e.g. `_0010ESS0` PC 230) complete cleanly without spinning.
            (1001, ObjOperands::FixedI32(_)) if self.generation == EngineGeneration::Gen1_1 => {
                self.pending_gen11_clock_end = true;
            }
            // OP 1002: SYS_SAVE_ALLOW — configure save/backlog/skip permission flags.
            (1002, ObjOperands::FixedI32(vals)) => {
                self.state.sys_save_flags = [
                    vals.first().copied().unwrap_or(0),
                    vals.get(1).copied().unwrap_or(1),
                    vals.get(2).copied().unwrap_or(1),
                ];
            }
            // OP 1003: SYS_MODE — Gen 2.0/2.x float transition speed (distinct from Gen 2.2 OP 1003 map select).
            (1003, ObjOperands::MixedWords { words })
                if self.generation != EngineGeneration::Gen2_2 =>
            {
                if let Some(&bits) = words.first() {
                    let speed = f32::from_bits(bits);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
            }
            (1003, ObjOperands::FixedI32(vals)) if self.generation != EngineGeneration::Gen2_2 => {
                if let Some(&raw) = vals.first() {
                    let speed = f32::from_bits(raw as u32);
                    if speed.is_finite() && speed > 0.0 {
                        self.state.sys_transition_speed = speed;
                    }
                }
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
            // OP 1007: LIVE2D_INTERACTIVE — Gen 2.2 (*Henneko*) enter/exit Live2D interactive mode.
            (1007, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let enable = vals.first().copied().unwrap_or(0) != 0;
                self.state.henneko.live2d_interactive_active = enable;
            }
            // OP 1008: LIVE2D_BRANCH — Gen 2.2 (*Henneko*) marks Live2D interactive branch active.
            (1008, ObjOperands::FixedI32(_)) if self.generation == EngineGeneration::Gen2_2 => {
                self.state.henneko.live2d_interactive_active = true;
            }
            // OP 1010: Henneko event/bonus checkpoint `[checkpoint_id, 0]`.
            (1010, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_2 => {
                let checkpoint_id = vals.first().copied().unwrap_or(0);
                if checkpoint_id >= 0 {
                    self.state
                        .visited_flowchart_nodes
                        .insert(format!("HENNEKO_CHECKPOINT_{checkpoint_id:02}"));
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
                    _ => return false,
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
            // OP 1900: OREIMO2_EXT — Gen 2.1 `[query_id, dst_local_var]` status query
            // (e.g. `_AKYO_0000A` PC 224/225 writes Disc 1/clear status into `L[13]`/`L[14]`).
            (1900, ObjOperands::FixedI32(vals)) if self.generation == EngineGeneration::Gen2_1 => {
                if let Some(&dst_var) = vals.get(1) {
                    if dst_var >= 0 {
                        self.pending_local_writes.push((dst_var as u32, 0));
                    }
                }
            }
            _ => return false,
        }
        true
    }
}

impl SceneHost {
    fn gen3_parse_i32_expr(expr: &str) -> Option<i32> {
        let t = expr.trim().trim_end_matches(')').trim();
        if t.is_empty() {
            return None;
        }
        t.parse::<i32>().ok()
    }

    fn lookup_gen3_model_csv<'a>(csv: &'a ModelCsv, query: &str) -> Option<&'a str> {
        let q = query.trim();
        if q.is_empty() {
            return None;
        }
        if let Some(bundle) = csv.find_bundle(q) {
            return Some(bundle);
        }
        let q_norm = q.replace('＿', "_");
        csv.entries
            .iter()
            .find(|e| e.costume_name.trim().replace('＿', "_") == q_norm)
            .map(|e| e.model_bundle_stem.as_str())
    }

    fn gen3_default_bundle_for_actor(
        &self,
        actor: &str,
        costume_labels: &[String],
        costume_idx: Option<usize>,
    ) -> Option<String> {
        let raw_actor = actor.trim();
        let low = raw_actor.to_ascii_lowercase();
        // Kyosuke has no 3D Phyre bundle in `model.dat` (only the 5 heroines do).
        if low == "kyoname"
            || low == "kyo"
            || low == "kyousuke"
            || low == "kyosuke"
            || raw_actor == "京介"
        {
            return None;
        }
        let model_csv: Option<&ModelCsv> = self.tables.gen3_model_csv.as_ref();
        if let Some(csv) = model_csv {
            if let Some(idx) = costume_idx {
                if let Some(label) = costume_labels.get(idx) {
                    if let Some(bundle) = Self::lookup_gen3_model_csv(csv, label) {
                        return Some(bundle.to_string());
                    }
                }
            }
            for label in costume_labels {
                if let Some(bundle) = Self::lookup_gen3_model_csv(csv, label) {
                    return Some(bundle.to_string());
                }
            }
            if let Some(bundle) = Self::lookup_gen3_model_csv(csv, raw_actor) {
                return Some(bundle.to_string());
            }
        }
        let indexed = self.assets.gen3_model_bundle_names();
        if indexed.iter().any(|n| n == &low) {
            return Some(low);
        }
        let prefix = if raw_actor.contains("桐乃")
            || low.contains("kirino")
            || low == "kir"
            || low.starts_with("kir_")
        {
            "kirino"
        } else if raw_actor.contains("黒猫")
            || raw_actor.contains("瑠璃")
            || low.contains("kuroneko")
            || low.contains("ruri")
            || low == "kur"
            || low.starts_with("kur_")
        {
            "kuroneko"
        } else if raw_actor.contains("あやせ")
            || low.contains("ayase")
            || low == "aya"
            || low.starts_with("aya_")
        {
            "ayase"
        } else if raw_actor.contains("加奈子")
            || low.contains("kanako")
            || low == "kan"
            || low.starts_with("kan_")
        {
            "kanako"
        } else if raw_actor.contains("麻奈実")
            || low.contains("manami")
            || low == "man"
            || low.starts_with("man_")
        {
            "manami"
        } else if raw_actor.contains("沙織")
            || low.contains("saori")
            || low == "sao"
            || low.starts_with("sao_")
        {
            "saori"
        } else if raw_actor.contains("瀬菜")
            || low.contains("sena")
            || low == "sen"
            || low.starts_with("sen_")
        {
            "sena"
        } else if raw_actor.contains("赤城")
            || low.contains("akagi")
            || low == "aka"
            || low.starts_with("aka_")
        {
            "akagi"
        } else {
            return indexed
                .into_iter()
                .find(|n| !low.is_empty() && n.starts_with(&low));
        };
        let preferred_uni = format!("{prefix}_uni_a");
        let preferred_clo = format!("{prefix}_clo_a");
        if indexed.iter().any(|n| n == &preferred_uni) {
            Some(preferred_uni)
        } else if indexed.iter().any(|n| n == &preferred_clo) {
            Some(preferred_clo)
        } else {
            indexed
                .into_iter()
                .find(|n| n.starts_with(prefix))
                .or(Some(preferred_uni))
        }
    }

    fn apply_gen3_bg_image(&mut self, mut cmd: LayerImageCmd) {
        if cmd.image_id < 0 {
            self.state.layers.remove(&cmd.layer);
            return;
        }
        let idx = cmd.image_id as usize;
        // Skip placeholder ERROR.dds.phyre (index 194 on BLJS-10238).
        if let Some(name) = self.assets.gen3_container_entry_name("script_bg", idx) {
            if name.to_ascii_lowercase().contains("error") {
                return;
            }
        }
        let asset = match self
            .assets
            .resolve_gen3_container_image(&mut self.vfs, "script_bg", idx)
        {
            Ok(a) => a,
            Err(err) => {
                self.resolution_error(Category::Asset, format!("Gen3 BG script_bg[{idx}]: {err}"));
                None
            }
        };
        if asset.is_some() {
            self.state.stats.bg_resolved += 1;
        }
        let (eff_from, eff_to) = if cmd.alpha_from == 0 && cmd.alpha_to == 0 {
            (255, 255)
        } else if cmd.alpha_from == 0 && cmd.alpha_to > 0 {
            // Ensure Gen 3.0 BG swaps bracketed by `OP 208` transitions are immediately visible
            // on headless yield frames instead of sitting at `alpha=0.0` before `update(dt)`.
            (cmd.alpha_to, cmd.alpha_to)
        } else {
            (cmd.alpha_from, cmd.alpha_to)
        };
        cmd.alpha_from = eff_from;
        cmd.alpha_to = eff_to;
        if cmd.scale_pct <= 0 {
            cmd.scale_pct = 100;
        }
        self.state
            .layers
            .insert(cmd.layer, VisualLayerState::from_cmd(&cmd, asset));
    }

    fn apply_gen3_chat_panel_image(&mut self, slot: u16, img_idx: i32, container: &str) {
        let is_bg = slot == 99;
        let (default_cx, default_cy, native_w, native_h) = if is_bg {
            (300.0, 535.0, 512.0, 272.0)
        } else {
            (980.0, 520.0, 512.0, 388.0)
        };
        let target = if is_bg {
            &mut self.state.gen3.chat_bg_slot
        } else {
            &mut self.state.gen3.chat_portrait_slot
        };
        let panel = target.get_or_insert_with(|| Gen3ChatPanelState {
            slot,
            visible: false,
            image_id: -1,
            center_x_1280: default_cx,
            center_y_1280: default_cy,
            native_w,
            native_h,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: None,
            texture: None,
        });
        if img_idx < 0 {
            panel.visible = false;
            panel.image_id = img_idx;
            return;
        }
        panel.image_id = img_idx;
        if let Ok(Some(asset)) =
            self.assets
                .resolve_gen3_container_image(&mut self.vfs, container, img_idx as usize)
        {
            if let Some(first) = asset.layers.first() {
                panel.native_w = first.width as f32;
                panel.native_h = first.height as f32;
            }
            panel.texture_path = Some(asset.path);
            panel.texture = Some(asset.layers);
            panel.visible = true;
            if is_bg {
                self.state.stats.bg_resolved += 1;
            } else {
                self.state.stats.portrait_resolved += 1;
            }
        }
    }

    fn apply_gen3_window_face_for_sprite(&mut self, sprite_idx: usize) {
        if sprite_idx >= 264 {
            return;
        }
        if let Ok(Some(asset)) = self.assets.resolve_gen3_container_image(
            &mut self.vfs,
            "script_window_face",
            sprite_idx,
        ) {
            self.state.gen3.window_face_path = Some(asset.path);
            self.state.gen3.window_face_texture = Some(asset.layers);
        }
    }

    fn resolve_gen3_motion_bundle_stem(
        &self,
        actor_bundle: Option<&str>,
        costume_labels: &[String],
    ) -> Option<String> {
        if let Some(ref mcl) = self.tables.gen3_motion_change_list {
            for label in costume_labels {
                if let Some(stem) = mcl.find_bundle(label) {
                    return Some(stem.to_ascii_lowercase());
                }
                let norm = label.trim().replace('＿', "_");
                if let Some(e) = mcl
                    .entries
                    .iter()
                    .find(|e| e.costume_name.trim().replace('＿', "_") == norm)
                {
                    return Some(e.motion_bundle_stem.to_ascii_lowercase());
                }
            }
        }
        if let Some(bn) = actor_bundle {
            let bn_low = bn.to_ascii_lowercase();
            let prefix_char = if bn_low.starts_with("kirino") {
                Some("kiri")
            } else if bn_low.starts_with("kuroneko") {
                Some("kuro")
            } else if bn_low.starts_with("ayase") {
                Some("ayas")
            } else if bn_low.starts_with("kanako") {
                Some("kana")
            } else if bn_low.starts_with("manami") {
                Some("mana")
            } else {
                None
            };
            if let Some(ch) = prefix_char {
                let mut candidates: Vec<&String> = self
                    .tables
                    .gen3_motion_lists
                    .keys()
                    .filter(|k| k.contains(ch))
                    .collect();
                candidates.sort();
                let suffix = bn_low.split_once('_').map(|(_, s)| s).unwrap_or("");
                if !suffix.is_empty() {
                    if let Some(found) = candidates.iter().find(|k| k.ends_with(suffix)) {
                        return Some((*found).clone());
                    }
                }
                if let Some(first) = candidates.first() {
                    return Some((*first).clone());
                }
            }
        }
        None
    }

    fn ensure_gen3_actor_motion_bundle(&mut self, actor_key: &str) {
        let (bundle_name, costume_labels, existing_mb_name, has_mb) =
            match self.state.gen3.actors.get(actor_key) {
                Some(a) => (
                    a.bundle_name.clone(),
                    a.costume_labels.clone(),
                    a.motion_bundle_name.clone(),
                    a.motion_bundle.is_some(),
                ),
                None => return,
            };
        let target_stem = self
            .resolve_gen3_motion_bundle_stem(bundle_name.as_deref(), &costume_labels)
            .or(existing_mb_name.clone());
        let Some(stem) = target_stem else {
            return;
        };
        if has_mb && existing_mb_name.as_deref() == Some(stem.as_str()) {
            return;
        }
        if let Ok(Some(mb)) = self.assets.resolve_gen3_motion_bundle(&mut self.vfs, &stem) {
            if let Some(st) = self.state.gen3.actors.get_mut(actor_key) {
                st.motion_bundle_name = Some(stem);
                st.motion_bundle = Some(mb);
            }
        }
    }

    fn parse_gen3_var_expr(expr: &str) -> Option<(VarScope, u32)> {
        let s = expr.trim().trim_start_matches('?');
        if let Some(rest) = s.strip_prefix('L').or_else(|| s.strip_prefix('l')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Local, id))
        } else if let Some(rest) = s.strip_prefix('G').or_else(|| s.strip_prefix('g')) {
            rest.parse::<u32>().ok().map(|id| (VarScope::Global, id))
        } else {
            None
        }
    }

    fn apply_gen3_portrait_sprite(&mut self, slot: u16, sprite_idx: usize) {
        self.state.gen3.slot_sprites.insert(slot, sprite_idx);
        if let Some(name) = self
            .assets
            .gen3_container_entry_name("script_character", sprite_idx)
        {
            if let Some(speaker) = gen3_speaker_name_from_asset(name) {
                self.state
                    .gen3
                    .slot_speaker_names
                    .insert(slot, speaker.to_string());
            }
        }
        let asset = self
            .assets
            .resolve_gen3_container_image(&mut self.vfs, "script_character", sprite_idx)
            .ok()
            .flatten();
        if let Some(asset) = asset {
            let entry = self
                .state
                .portraits
                .entry(slot)
                .or_insert_with(|| StaticSpritePortrait::new(slot));
            entry.set_asset(asset.path, asset.layers);
            self.state.stats.portrait_resolved += 1;
        }
    }

    fn handle_gen3_event(&mut self, event: &Gen3Event) {
        match event {
            Gen3Event::BgImage {
                expr_id,
                alpha_from,
                alpha_to,
                duration_ms,
                scale_pct,
                mode,
                ..
            } => {
                let Some(idx_i32) = Self::gen3_parse_i32_expr(expr_id) else {
                    return;
                };
                // `OP 203` (`?L203`) drives the foreground full-screen overlay/CG plane above
                // `OP 206` (`?L202`, `LayerSlot::Background`), so clearing `OP 203` with `"-1"`
                // reveals the active `OP 206` background instead of wiping it out.
                self.apply_gen3_bg_image(LayerImageCmd {
                    layer: LayerSlot::BackgroundOverlay,
                    image_id: idx_i32,
                    alpha_from: *alpha_from,
                    alpha_to: *alpha_to,
                    duration_ms: *duration_ms,
                    mode: *mode,
                    scale_pct: *scale_pct,
                });
            }
            Gen3Event::BgOffset {
                expr_id, x, y, z, ..
            } => {
                self.state.gen3.bg_offset = [*x, *y, *z];
                if let Some(idx_i32) = Self::gen3_parse_i32_expr(expr_id) {
                    if idx_i32 >= 0 {
                        let idx = idx_i32 as usize;
                        let already_loaded = self
                            .state
                            .layers
                            .get(&LayerSlot::Background)
                            .is_some_and(|l| l.image_id == idx_i32 && l.textures.is_some());
                        if !already_loaded {
                            if let Some(name) =
                                self.assets.gen3_container_entry_name("script_bg", idx)
                            {
                                if name.to_ascii_lowercase().contains("error") {
                                    return;
                                }
                            }
                            if let Ok(Some(asset)) = self.assets.resolve_gen3_container_image(
                                &mut self.vfs,
                                "script_bg",
                                idx,
                            ) {
                                self.state.stats.bg_resolved += 1;
                                let cmd = LayerImageCmd {
                                    layer: LayerSlot::Background,
                                    image_id: idx_i32,
                                    alpha_from: 255,
                                    alpha_to: 255,
                                    duration_ms: 0,
                                    mode: 0,
                                    scale_pct: 100,
                                };
                                self.state.layers.insert(
                                    LayerSlot::Background,
                                    VisualLayerState::from_cmd(&cmd, Some(asset)),
                                );
                            }
                        }
                    }
                }
            }
            Gen3Event::EventCg {
                mode,
                cg_id,
                duration_ms,
                ..
            } => {
                // In real Gen 3.0 scripts (`APR_NONE0000#116..118`), `OP 208` brackets `OP 203`
                // with a `script_fade` rule index in `cg_id`, rather than setting an Event CG.
                if *mode == 1 && *cg_id >= 0 {
                    let kind = TransitionKind::from_script_mode(*cg_id);
                    self.state
                        .scene_transition
                        .start(kind, *duration_ms, false, [0.0, 0.0, 0.0]);
                }
            }
            Gen3Event::FadeRule {
                flag,
                rule_id,
                duration_ms,
                color_or_mode,
            } => {
                self.state.gen3.last_fade_rule =
                    Some((*flag, *rule_id, *duration_ms, *color_or_mode));
                match *flag {
                    // Fade in / reveal — leave overlay transparent (`alpha = 0`) at completion.
                    0 => {
                        self.state.screen_overlay.apply(
                            *color_or_mode,
                            255,
                            0,
                            *duration_ms,
                            0,
                            false,
                        );
                    }
                    // Fade out to black/white per `color_or_mode`.
                    1 => {
                        self.state.screen_overlay.apply(
                            *color_or_mode,
                            0,
                            255,
                            *duration_ms,
                            0,
                            false,
                        );
                    }
                    // Hold current overlay.
                    2 => {}
                    // Crossfade rule without leaving screen stuck black.
                    3 => {
                        self.state
                            .screen_overlay
                            .apply(*color_or_mode, 0, 0, 0, 0, false);
                        if *duration_ms > 0 {
                            let kind = TransitionKind::from_script_mode(*rule_id);
                            self.state.scene_transition.start(
                                kind,
                                *duration_ms,
                                false,
                                decode_fade_rgb(*color_or_mode),
                            );
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::Portrait {
                opcode,
                slot_expr,
                img_expr,
                params,
                ..
            } => {
                let raw_slot = Self::gen3_parse_i32_expr(slot_expr).unwrap_or(0);
                let slot = if raw_slot == 99 {
                    99
                } else {
                    raw_slot.clamp(0, 63) as u16
                };
                match *opcode {
                    500 => {
                        let resolved_img = params
                            .first()
                            .copied()
                            .or_else(|| img_expr.as_deref().and_then(Self::gen3_parse_i32_expr))
                            .or_else(|| self.state.gen3.slot_sprites.get(&slot).map(|&i| i as i32));
                        if slot == 99 {
                            self.state.gen3.chat_mode = true;
                            let (cx, cy) = match (params.get(1), params.get(2)) {
                                (Some(&px), Some(&py)) => (px as f32, py as f32),
                                _ => (300.0, 535.0),
                            };
                            let panel =
                                self.state
                                    .gen3
                                    .chat_bg_slot
                                    .get_or_insert(Gen3ChatPanelState {
                                        slot: 99,
                                        visible: false,
                                        image_id: -1,
                                        center_x_1280: cx,
                                        center_y_1280: cy,
                                        native_w: 512.0,
                                        native_h: 272.0,
                                        scale_pct: 100.0,
                                        alpha: 1.0,
                                        texture_path: None,
                                        texture: None,
                                    });
                            panel.center_x_1280 = cx;
                            panel.center_y_1280 = cy;
                            if let Some(id) = resolved_img {
                                self.apply_gen3_chat_panel_image(99, id, "script_chat_bg");
                            }
                            return;
                        }
                        if self.state.gen3.chat_mode && slot == 0 {
                            let (cx, cy) = match (params.get(1), params.get(2)) {
                                (Some(&px), Some(&py)) => (px as f32, py as f32),
                                _ => (980.0, 520.0),
                            };
                            let panel = self.state.gen3.chat_portrait_slot.get_or_insert(
                                Gen3ChatPanelState {
                                    slot: 0,
                                    visible: false,
                                    image_id: -1,
                                    center_x_1280: cx,
                                    center_y_1280: cy,
                                    native_w: 512.0,
                                    native_h: 388.0,
                                    scale_pct: 100.0,
                                    alpha: 1.0,
                                    texture_path: None,
                                    texture: None,
                                },
                            );
                            panel.center_x_1280 = cx;
                            panel.center_y_1280 = cy;
                            if let Some(id) = resolved_img {
                                if id >= 0 {
                                    self.state.gen3.slot_sprites.insert(0, id as usize);
                                    self.apply_gen3_chat_panel_image(0, id, "script_character");
                                    self.apply_gen3_window_face_for_sprite(id as usize);
                                } else {
                                    panel.visible = false;
                                }
                            }
                            return;
                        }
                        match resolved_img {
                            Some(id) if id >= 0 => {
                                self.apply_gen3_portrait_sprite(slot, id as usize);
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                // Scale PS3 1280x720 portrait coordinates into 480x272 virtual space.
                                let (vx, vy) = match (params.get(1), params.get(2)) {
                                    (Some(&px), Some(&py)) => (
                                        (px as f32 * PSP_VIRTUAL_WIDTH as f32 / 1280.0)
                                            .clamp(24.0, PSP_VIRTUAL_WIDTH as f32 - 24.0),
                                        (py as f32 * PSP_VIRTUAL_HEIGHT as f32 / 720.0)
                                            .clamp(-20.0, PSP_VIRTUAL_HEIGHT as f32 - 40.0),
                                    ),
                                    _ => (PSP_VIRTUAL_WIDTH as f32 * 0.5, 16.0),
                                };
                                portrait.set_position(vx, vy);
                                portrait.scale = GEN3_TO_PSP_SCALE_X;
                                portrait.show(255, 255, 0);
                            }
                            _ => {
                                if let Some(p) = self.state.portraits.get_mut(&slot) {
                                    p.show(0, 0, 0);
                                }
                            }
                        }
                    }
                    503 => {
                        if let Some(&pct) = params.first() {
                            if pct > 0 {
                                if self.state.gen3.chat_mode && slot == 99 {
                                    if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                        p.scale_pct = pct as f32;
                                    }
                                } else if self.state.gen3.chat_mode && slot == 0 {
                                    if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                        p.scale_pct = pct as f32;
                                    }
                                }
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                portrait.scale = (pct as f32 / 100.0) * GEN3_TO_PSP_SCALE_X;
                            }
                        }
                    }
                    506 | 508 => {
                        let resolved_img = params
                            .first()
                            .copied()
                            .or_else(|| img_expr.as_deref().and_then(Self::gen3_parse_i32_expr));
                        if let Some(id) = resolved_img {
                            if self.state.gen3.chat_mode && slot == 99 {
                                self.apply_gen3_chat_panel_image(99, id, "script_chat_bg");
                            } else if self.state.gen3.chat_mode && slot == 0 {
                                if id >= 0 {
                                    self.state.gen3.slot_sprites.insert(0, id as usize);
                                    self.apply_gen3_chat_panel_image(0, id, "script_character");
                                    self.apply_gen3_window_face_for_sprite(id as usize);
                                } else if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                    p.visible = false;
                                }
                            } else if id >= 0 {
                                self.apply_gen3_portrait_sprite(slot, id as usize);
                                let portrait = self
                                    .state
                                    .portraits
                                    .entry(slot)
                                    .or_insert_with(|| StaticSpritePortrait::new(slot));
                                if !portrait.visible {
                                    portrait.set_position(PSP_VIRTUAL_WIDTH as f32 * 0.5, 16.0);
                                    portrait.scale = GEN3_TO_PSP_SCALE_X;
                                    portrait.show(255, 255, 0);
                                }
                            } else if let Some(p) = self.state.portraits.get_mut(&slot) {
                                p.show(0, 0, 0);
                            }
                        }
                    }
                    507 => {
                        let raw_slot = Self::gen3_parse_i32_expr(slot_expr);
                        if let Some(img_idx) =
                            img_expr.as_deref().and_then(Self::gen3_parse_i32_expr)
                        {
                            if self.state.gen3.chat_mode {
                                if raw_slot == Some(99) || slot == 99 {
                                    self.apply_gen3_chat_panel_image(99, img_idx, "script_chat_bg");
                                } else if raw_slot == Some(0) || slot == 0 {
                                    if img_idx >= 0 {
                                        self.state.gen3.slot_sprites.insert(0, img_idx as usize);
                                        self.apply_gen3_chat_panel_image(
                                            0,
                                            img_idx,
                                            "script_character",
                                        );
                                        self.apply_gen3_window_face_for_sprite(img_idx as usize);
                                    } else if let Some(ref mut p) =
                                        self.state.gen3.chat_portrait_slot
                                    {
                                        p.visible = false;
                                    }
                                } else if img_idx < 0 {
                                    if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                        p.visible = false;
                                    }
                                    if let Some(p) = self.state.portraits.get_mut(&slot) {
                                        p.show(0, 0, 0);
                                    }
                                } else {
                                    // Non-99/non-0 OP 507 inside chat mode drives the active chat BG panel.
                                    self.apply_gen3_chat_panel_image(99, img_idx, "script_chat_bg");
                                }
                            } else if img_idx < 0 {
                                if let Some(p) = self.state.portraits.get_mut(&slot) {
                                    p.show(0, 0, 0);
                                }
                            } else if raw_slot == Some(99)
                                && self.state.layers.contains_key(&LayerSlot::Background)
                            {
                                // Ignore sentinel slot 99 background reset when a real BG is loaded.
                            } else {
                                self.apply_gen3_bg_image(LayerImageCmd {
                                    layer: LayerSlot::Background,
                                    image_id: img_idx,
                                    alpha_from: 255,
                                    alpha_to: 255,
                                    duration_ms: 0,
                                    mode: 0,
                                    scale_pct: 100,
                                });
                            }
                        }
                    }
                    510 => {
                        if let Some(&alpha) = params.first() {
                            let a = alpha.clamp(0, 255) as u32;
                            if self.state.gen3.chat_mode && slot == 99 {
                                if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                    p.alpha = a as f32 / 255.0;
                                    p.visible = a > 0;
                                }
                            } else if self.state.gen3.chat_mode && slot == 0 {
                                if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                    p.alpha = a as f32 / 255.0;
                                    p.visible = a > 0;
                                }
                            }
                            if let Some(p) = self.state.portraits.get_mut(&slot) {
                                p.show(a, a, 0);
                            }
                        }
                    }
                    511 => {
                        if let Some(img_idx) = img_expr
                            .as_deref()
                            .and_then(Self::gen3_parse_i32_expr)
                            .filter(|&id| id >= 0)
                        {
                            self.apply_gen3_bg_image(LayerImageCmd {
                                layer: LayerSlot::Background,
                                image_id: img_idx,
                                alpha_from: 255,
                                alpha_to: 255,
                                duration_ms: 0,
                                mode: 0,
                                scale_pct: 100,
                            });
                        } else if let Some(p) = self.state.portraits.get_mut(&slot) {
                            p.scale = GEN3_TO_PSP_SCALE_X;
                            p.show(0, 0, 0);
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::ActorCmd {
                opcode,
                actor,
                secondary,
                mode,
                floats,
                ints,
                labels,
            } => {
                let key = actor.trim().to_ascii_lowercase();
                if *opcode == 1009 {
                    if let Some(stage_raw) = event.stage_load_name() {
                        let trimmed = stage_raw.trim();
                        if trimmed.is_empty() || trimmed == "-1" {
                            self.state.gen3.stage_name = None;
                            self.state.gen3.stage_bundle_name = None;
                            self.state.gen3.stage_bundle = None;
                        } else {
                            let bundle_stem =
                                gen3_stage_bundle_for_name(trimmed).map(str::to_string);
                            self.state.gen3.stage_name = Some(trimmed.to_string());
                            self.state.gen3.stage_bundle_name = bundle_stem.clone();
                            self.state.gen3.stage_bundle = bundle_stem.and_then(|stem| {
                                self.assets
                                    .resolve_gen3_stage_bundle(&mut self.vfs, &stem)
                                    .ok()
                                    .flatten()
                            });
                        }
                    }
                    return;
                }
                if *opcode == 1012 {
                    let raw_slot = Self::gen3_parse_i32_expr(actor)
                        .or_else(|| ints.first().copied())
                        .unwrap_or(0);
                    let slot = if raw_slot == 99 {
                        99
                    } else {
                        raw_slot.clamp(0, 63) as u16
                    };
                    let enabled = mode.or_else(|| ints.get(1).copied()).unwrap_or(1);
                    if enabled == 0 {
                        if let Some(p) = self.state.portraits.get_mut(&slot) {
                            p.show(0, 0, 0);
                        }
                        if self.state.gen3.chat_mode && slot == 0 {
                            if let Some(ref mut p) = self.state.gen3.chat_portrait_slot {
                                p.visible = false;
                            }
                        } else if self.state.gen3.chat_mode && slot == 99 {
                            if let Some(ref mut p) = self.state.gen3.chat_bg_slot {
                                p.visible = false;
                            }
                        }
                    }
                    return;
                }
                if key.is_empty() {
                    return;
                }
                let (
                    existing_labels,
                    existing_costume_var,
                    prev_bundle_name,
                    prev_visible,
                    has_bundle,
                ) = self
                    .state
                    .gen3
                    .actors
                    .get(&key)
                    .map(|a| {
                        (
                            a.costume_labels.clone(),
                            a.costume_var.clone(),
                            a.bundle_name.clone(),
                            a.visible,
                            a.bundle.is_some(),
                        )
                    })
                    .unwrap_or_default();
                let mut resolve_bundle_name: Option<String> = None;
                let mut actor_visible = prev_visible;

                {
                    let st = self
                        .state
                        .gen3
                        .actors
                        .entry(key.clone())
                        .or_insert_with(|| Gen3ActorState {
                            name: actor.clone(),
                            visible: false,
                            x_offset: 0.0,
                            yaw_rad: 0.0,
                            scale: 1.0,
                            motion_id: None,
                            motion_name: None,
                            motion_is_behave: false,
                            idle_motion_name: None,
                            motion_bundle_name: None,
                            motion_bundle: None,
                            active_body_clip: None,
                            active_hair_clip: None,
                            clip_time_secs: 0.0,
                            prev_body_pose: None,
                            prev_hair_pose: None,
                            blend_elapsed_secs: 0.0,
                            blend_duration_secs: 0.0,
                            blend_ease: PhyreAnimEase::Linear,
                            expression: None,
                            face_clip_name: None,
                            face_clip_time_secs: 0.0,
                            blink_timer_secs: 0.0,
                            costume_var: None,
                            costume_labels: Vec::new(),
                            bundle_name: None,
                            bundle: None,
                            accessories: Vec::new(),
                            fallback_sprite_slot: None,
                        });
                    match *opcode {
                        1022 => {
                            let new_costume_idx = secondary
                                .as_deref()
                                .and_then(Self::gen3_parse_i32_expr)
                                .filter(|&i| i >= 0);
                            if let Some(ref var) = secondary {
                                st.costume_var = Some(var.clone());
                            }
                            if !labels.is_empty() {
                                st.costume_labels = labels.clone();
                            }
                            // Re-resolve when `secondary` supplies a numeric costume index.
                            if new_costume_idx.is_none() {
                                resolve_bundle_name = st.bundle_name.clone();
                            }
                        }
                        1004 | 1025 => {
                            st.visible = true;
                            actor_visible = true;
                            if let Some(&fx) = floats.first() {
                                st.x_offset = fx;
                            }
                            resolve_bundle_name = st.bundle_name.clone();
                        }
                        1027 => {
                            st.visible = false;
                            actor_visible = false;
                        }
                        1003 => {
                            if let Some(&fx) = floats.first() {
                                st.x_offset = fx;
                            } else if let Some(&ix) = ints.first() {
                                st.x_offset = ix as f32 * 0.01;
                            }
                        }
                        1007 => {
                            st.motion_id = ints.first().copied().or(*mode);
                            if let Some((_, raw_motion, is_behave)) = event.motion_cmd() {
                                let aliased = gen3_motion_name_alias(raw_motion).to_string();
                                st.motion_name = Some(aliased.clone());
                                st.motion_is_behave = is_behave;
                                if !is_behave {
                                    st.idle_motion_name = Some(aliased);
                                }
                            }
                        }
                        1023 => {
                            if let Some((_, expr)) = event.face_expr_cmd() {
                                st.expression = Some(expr.to_string());
                            } else {
                                st.expression =
                                    labels.first().cloned().or_else(|| secondary.clone());
                            }
                        }
                        _ => {}
                    }
                }

                if matches!(*opcode, 1004 | 1022 | 1025) {
                    let labels_for_lookup = if !labels.is_empty() {
                        labels.as_slice()
                    } else {
                        existing_labels.as_slice()
                    };
                    let costume_idx = secondary
                        .as_deref()
                        .or(existing_costume_var.as_deref())
                        .and_then(Self::gen3_parse_i32_expr)
                        .and_then(|i| usize::try_from(i).ok());
                    let bname = resolve_bundle_name.or_else(|| {
                        self.gen3_default_bundle_for_actor(actor, labels_for_lookup, costume_idx)
                    });
                    let bundle_changed = bname != prev_bundle_name;
                    if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                        st.bundle_name = bname.clone();
                        if bundle_changed {
                            st.bundle = None;
                        }
                    }
                    // Avoid eager 3D Phyre bundle decoding on `OP 1022` costume registration
                    // when the actor is not yet visible; decode lazily on `OP 1004`/`OP 1025`
                    // (or on `OP 1022` if the actor is already visible and changed costume).
                    if actor_visible && (bundle_changed || !has_bundle) {
                        if let Some(ref bn) = bname {
                            let loaded = self
                                .assets
                                .resolve_gen3_phyre_bundle(&mut self.vfs, bn)
                                .ok()
                                .flatten();
                            if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                                if let Some(b) = loaded {
                                    if !b.meshes.is_empty() {
                                        st.bundle = Some(b);
                                    }
                                }
                            }
                        }
                    }
                    if actor_visible {
                        self.ensure_gen3_actor_motion_bundle(&key);
                    }
                }
                if *opcode == 1007 {
                    if let Some((_, raw_motion, is_behave)) = event.motion_cmd() {
                        let motion_key = gen3_motion_name_alias(raw_motion).to_string();
                        self.ensure_gen3_actor_motion_bundle(&key);
                        let prev_motion = self
                            .state
                            .gen3
                            .actors
                            .get(&key)
                            .and_then(|a| a.motion_name.clone());
                        let mb_name = self
                            .state
                            .gen3
                            .actors
                            .get(&key)
                            .and_then(|a| a.motion_bundle_name.clone());
                        let clip_stem = mb_name
                            .as_deref()
                            .and_then(|bn| self.tables.gen3_motion_lists.get(bn))
                            .and_then(|ml| {
                                ml.entries
                                    .iter()
                                    .find(|e| e.motion_name.eq_ignore_ascii_case(&motion_key))
                                    .map(|e| e.clip_stem.clone())
                            })
                            .unwrap_or_else(|| motion_key.clone());
                        // Resolve cross-fade duration & easing from `motion_complement.dat`.
                        let (mut blend_secs, mut blend_ease) = if is_behave {
                            (0.15f32, PhyreAnimEase::EaseInOut)
                        } else {
                            (0.40f32, PhyreAnimEase::EaseInOut)
                        };
                        if let Some(ref pm) = prev_motion {
                            for comp in self.tables.gen3_motion_complements.values() {
                                if let Some(tr) = comp.find_transition(pm, &motion_key).first() {
                                    if tr.blend_ms > 0 {
                                        blend_secs = tr.blend_ms as f32 / 1000.0;
                                    }
                                    blend_ease = match tr.easing {
                                        ogw_script::MotionEasing::EaseIn => PhyreAnimEase::EaseIn,
                                        ogw_script::MotionEasing::EaseOut => PhyreAnimEase::EaseOut,
                                        ogw_script::MotionEasing::EaseInOut => {
                                            PhyreAnimEase::EaseInOut
                                        }
                                        ogw_script::MotionEasing::Linear
                                        | ogw_script::MotionEasing::Other(_) => {
                                            PhyreAnimEase::Linear
                                        }
                                    };
                                    break;
                                }
                            }
                        }
                        if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                            let prev_body = st.sample_current_body_pose();
                            let prev_hair = st.sample_current_hair_pose();
                            st.prev_body_pose = prev_body;
                            st.prev_hair_pose = prev_hair;
                            st.blend_elapsed_secs = 0.0;
                            st.blend_duration_secs = blend_secs;
                            st.blend_ease = blend_ease;
                            st.clip_time_secs = 0.0;
                            st.motion_name = Some(motion_key.clone());
                            st.motion_is_behave = is_behave;
                            if !is_behave {
                                st.idle_motion_name = Some(motion_key);
                            }
                            if let Some(ref mb) = st.motion_bundle {
                                st.active_body_clip = mb
                                    .body_anim
                                    .as_ref()
                                    .and_then(|s| find_gen3_anim_clip(s, &clip_stem, "body"))
                                    .map(|c| c.name.clone());
                                st.active_hair_clip = mb
                                    .hair_anim
                                    .as_ref()
                                    .and_then(|s| find_gen3_anim_clip(s, &clip_stem, "hair"))
                                    .map(|c| c.name.clone());
                            }
                        }
                    }
                }
                if *opcode == 1023 {
                    if let Some((_, expr_name)) = event.face_expr_cmd() {
                        if expr_name.to_ascii_uppercase().ends_with("_FACE") {
                            if let Ok(Some(asset)) = self
                                .assets
                                .resolve_gen3_window_face_by_code(&mut self.vfs, expr_name)
                            {
                                self.state.gen3.window_face_path = Some(asset.path);
                                self.state.gen3.window_face_texture = Some(asset.layers);
                            }
                        } else {
                            let aliased = gen3_face_expr_alias(expr_name).to_string();
                            self.ensure_gen3_actor_motion_bundle(&key);
                            if let Some(st) = self.state.gen3.actors.get_mut(&key) {
                                st.face_clip_name = Some(aliased);
                                st.face_clip_time_secs = 0.0;
                            }
                        }
                    }
                }
            }
            Gen3Event::Camera { subcmd, params } => {
                match *subcmd {
                    0 => {
                        if let Some(eye) = event.camera_eye() {
                            let dur_ms = event.camera_dur_ms().unwrap_or(0);
                            let g3 = &mut self.state.gen3;
                            if dur_ms > 0 {
                                g3.camera_start_eye = g3.camera.eye;
                                g3.camera_target_eye = eye;
                                g3.camera_tween_elapsed = 0.0;
                                g3.camera_tween_duration = dur_ms as f32 / 1000.0;
                            } else {
                                g3.camera.eye = eye;
                                g3.camera.target = [eye[0], eye[1], 0.0];
                                g3.camera_start_eye = eye;
                                g3.camera_target_eye = eye;
                                g3.camera_tween_duration = 0.0;
                            }
                        }
                    }
                    1 => {
                        let default_cam = Gen3SubsystemState::default().camera;
                        let g3 = &mut self.state.gen3;
                        g3.camera = default_cam;
                        g3.camera_start_eye = default_cam.eye;
                        g3.camera_target_eye = default_cam.eye;
                        g3.camera_tween_elapsed = 0.0;
                        g3.camera_tween_duration = 0.0;
                        g3.camera_shake_offset = [0.0; 3];
                        g3.camera_shake_start = [0.0; 3];
                        g3.camera_shake_target = [0.0; 3];
                        g3.camera_shake_elapsed = 0.0;
                        g3.camera_shake_duration = 0.0;
                    }
                    2 => {
                        // `subcmd == 2` carries a fixed `40.0` camera init preset followed by
                        // `subcmd == 8`; do NOT overwrite the telephoto FOV set by `subcmd == 8`.
                        let _ = params;
                    }
                    3 => {
                        if let Some(&fov) = params.first() {
                            if fov.is_finite() && (5.0..=120.0).contains(&fov) {
                                self.state.gen3.camera.fov_y_deg = fov;
                            }
                        }
                    }
                    4 => {
                        if let Some(delta) = event.camera_shake_delta() {
                            let dur_ms = event.camera_dur_ms().unwrap_or(0);
                            let g3 = &mut self.state.gen3;
                            let next = [
                                (g3.camera_shake_target[0] + delta[0]).clamp(-0.5, 0.5),
                                (g3.camera_shake_target[1] + delta[1]).clamp(-0.5, 0.5),
                                (g3.camera_shake_target[2] + delta[2]).clamp(-0.5, 0.5),
                            ];
                            if dur_ms > 0 {
                                g3.camera_shake_start = g3.camera_shake_offset;
                                g3.camera_shake_target = next;
                                g3.camera_shake_elapsed = 0.0;
                                g3.camera_shake_duration = dur_ms as f32 / 1000.0;
                            } else {
                                g3.camera_shake_offset = next;
                                g3.camera_shake_target = next;
                                g3.camera_shake_duration = 0.0;
                            }
                        }
                    }
                    8 => {
                        if let Some(fov) = event.camera_fov_deg() {
                            if fov.is_finite() && fov > 0.1 {
                                self.state.gen3.camera.fov_y_deg = fov.clamp(1.0, 90.0);
                            }
                        }
                    }
                    _ => {}
                }
            }
            Gen3Event::SePlay {
                se_id, volume_pct, ..
            } => {
                self.on_play_se(*se_id, *volume_pct);
            }
            Gen3Event::SeStop { fade_ms, .. } => {
                self.on_stop_se(*fade_ms);
            }
            Gen3Event::SceneUnlock { scene_id } => {
                self.state.gen3.unlocked_scenes.insert(scene_id.clone());
            }
            Gen3Event::RouteSelect { route_id } => {
                self.state.gen3.active_route_id = Some(*route_id);
            }
            Gen3Event::StateOp {
                opcode,
                ints,
                strings,
                ..
            } => match *opcode {
                1008 => {
                    if let (Some(&slot_i32), Some(&sprite_i32)) = (ints.first(), ints.get(1)) {
                        if slot_i32 >= 0 && sprite_i32 >= 0 {
                            let slot = slot_i32 as u16;
                            let sprite_idx = sprite_i32 as usize;
                            self.state.gen3.slot_sprites.insert(slot, sprite_idx);
                            if let Some(name) = self
                                .assets
                                .gen3_container_entry_name("script_character", sprite_idx)
                            {
                                if let Some(speaker) = gen3_speaker_name_from_asset(name) {
                                    self.state
                                        .gen3
                                        .slot_speaker_names
                                        .insert(slot, speaker.to_string());
                                }
                            }
                        }
                    } else if let Some(s) = strings.first() {
                        if let Some(speaker) = gen3_speaker_name_from_asset(s) {
                            let slot = ints.first().copied().unwrap_or(0).max(0) as u16;
                            self.state
                                .gen3
                                .slot_speaker_names
                                .insert(slot, speaker.to_string());
                        }
                    }
                }
                1010 | 1014 | 1015 | 1017 | 1018..=1021 | 1026 | 1031..=1033 | 1600 => {}
                _ => {}
            },
            Gen3Event::RouteUi { .. } => {
                if let Some(confirm) = event.route_ui_confirm() {
                    self.pending_gen3_route_ui = Some((
                        confirm.prompt.to_string(),
                        confirm.title.to_string(),
                        confirm.var_expr.to_string(),
                    ));
                }
            }
        }
    }

    fn handle_gen10_game_command(&mut self, opcode: u16, operands: &ObjOperands) -> bool {
        match (opcode, operands) {
            // 0x36 BG_SHOW: load loose `data/bg/<name>.gim`
            (0x36, ObjOperands::NamedStringArgs { tag, .. }) => {
                let name = tag.trim();
                if name.is_empty() {
                    return true;
                }
                match self.assets.resolve_loose_gim(&mut self.vfs, name) {
                    Ok(Some(asset)) => {
                        let is_cg = name.to_ascii_lowercase().starts_with("cg");
                        if is_cg {
                            self.state.stats.cg_resolved += 1;
                            self.state.unlocked_cgs.insert(format!(
                                "{}:{}",
                                format_disc_id(&self.disc_id),
                                name.to_ascii_lowercase()
                            ));
                        } else {
                            self.state.stats.bg_resolved += 1;
                        }
                        let slot = if is_cg {
                            LayerSlot::EventCg
                        } else {
                            LayerSlot::Background
                        };
                        let cmd = LayerImageCmd {
                            layer: slot,
                            image_id: 0,
                            alpha_from: 255,
                            alpha_to: 255,
                            duration_ms: 0,
                            mode: 0,
                            scale_pct: 100,
                        };
                        self.state
                            .layers
                            .insert(slot, VisualLayerState::from_cmd(&cmd, Some(asset)));
                    }
                    Ok(None) => self.missing(Category::Asset, format!("BG {name} not found")),
                    Err(err) => {
                        self.resolution_error(Category::Asset, format!("Gen 1.0 BG {name}: {err}"))
                    }
                }
            }
            // 0x37 BG_HIDE
            (0x37, _) => {
                self.state.layers.remove(&LayerSlot::Background);
                self.state.layers.remove(&LayerSlot::EventCg);
            }
            // 0x39 OBJ_SHOW / 0x3a OBJ_HIDE
            (0x39, ObjOperands::NamedStringArgs { tag, .. }) => {
                let result = self.assets.resolve_loose_gim(&mut self.vfs, tag);
                if let Some(asset) =
                    self.resolved(Category::Asset, format_args!("CutIn {tag}"), result)
                {
                    self.state.stats.cutin_resolved += 1;
                    let cmd = LayerImageCmd {
                        layer: LayerSlot::CutIn,
                        image_id: 0,
                        alpha_from: 255,
                        alpha_to: 255,
                        duration_ms: 0,
                        mode: 0,
                        scale_pct: 100,
                    };
                    self.state.layers.insert(
                        LayerSlot::CutIn,
                        VisualLayerState::from_cmd(&cmd, Some(asset)),
                    );
                }
            }
            (0x3a, _) => {
                self.state.layers.remove(&LayerSlot::CutIn);
            }
            // 0x32 CHARA_SHOW: bust sprite (`data/bu/<name>.gim`) or MotionPortrait v1
            (0x32, ObjOperands::NamedStringArgs { tag, args }) => {
                let slot = args.first().copied().unwrap_or(0).clamp(0, 15) as u16;
                let low = tag.trim().to_ascii_lowercase();
                let asset = match self.assets.resolve_loose_gim(&mut self.vfs, &low) {
                    Ok(asset) => asset,
                    Err(err) => {
                        self.resolution_error(Category::Portrait, format!("BustUp {tag}: {err}"));
                        None
                    }
                };
                if let Some(asset) = asset {
                    self.state.stats.portrait_resolved += 1;
                    let p = self
                        .state
                        .portraits
                        .entry(slot)
                        .or_insert_with(|| StaticSpritePortrait::new(slot));
                    p.set_asset(asset.path, asset.layers);
                    p.show(255, 255, 0);
                } else if low.contains("haruhi")
                    || low.contains("mikuru")
                    || low.contains("nagato")
                    || low.contains("koizumi")
                    || low.contains("turuya")
                    || low.contains("shamisen")
                {
                    self.load_mp_v1_actor(&low);
                } else {
                    self.missing(Category::Portrait, format!("BustUp {tag} not found"));
                }
            }
            // 0x33 CHARA_HIDE
            (0x33, ObjOperands::FixedI32(args)) => {
                let slot = args.first().copied().unwrap_or(0).clamp(0, 15) as u16;
                if let Some(p) = self.state.portraits.get_mut(&slot) {
                    p.hide();
                }
            }
            // 0x5e BGM_CMD: sub=0 play `sound/bgm/<name>.adx`, sub=1 stop
            (0x5e, ObjOperands::NamedStringArgs { tag, args }) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 1 || tag.trim().is_empty() {
                    self.state.active_bgm_label[0] = None;
                    self.state.audio_cues.push(AudioCue::StopBgm {
                        channel: 0,
                        fade_ms: 250,
                    });
                } else {
                    if self.verify_audio_headers {
                        match self.assets.inspect_loose_bgm_header(&mut self.vfs, tag) {
                            Ok(Some(hdr)) => {
                                self.state.stats.bgm_headers_ok += 1;
                                self.state.active_bgm_label[0] = Some(hdr.track_label);
                            }
                            Ok(None) => {
                                self.missing(Category::Audio, format!("BGM {tag} not found"))
                            }
                            Err(err) => self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 BGM {tag}: {err}"),
                            ),
                        }
                    } else {
                        self.state.active_bgm_label[0] = Some(tag.clone());
                    }
                    self.state.unlocked_bgms.insert(format!(
                        "{}:{}",
                        format_disc_id(&self.disc_id),
                        tag.trim().to_ascii_lowercase()
                    ));
                    self.state.audio_cues.push(AudioCue::PlayNamedBgm {
                        path: tag.clone(),
                        volume: 0.85,
                        fade_ms: 0,
                    });
                }
            }
            (0x5e, ObjOperands::FixedI32(args)) => {
                if args.first().copied().unwrap_or(0) != 0 {
                    self.state.active_bgm_label[0] = None;
                    self.state.audio_cues.push(AudioCue::StopBgm {
                        channel: 0,
                        fade_ms: 250,
                    });
                }
            }
            // 0x5d SE_CMD: play loose `sound/se/**/<name>.adx`
            (0x5d, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    if self.verify_audio_headers {
                        match self.assets.inspect_loose_se_header(&mut self.vfs, tag) {
                            Ok(Some(hdr)) => {
                                self.state.stats.se_headers_ok += 1;
                                self.state.last_se_label = Some(hdr.track_label);
                            }
                            Ok(None) => {
                                self.missing(Category::Audio, format!("SE {tag} not found"))
                            }
                            Err(err) => self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 SE {tag}: {err}"),
                            ),
                        }
                    } else {
                        self.state.last_se_label = Some(tag.clone());
                    }
                    self.state.audio_cues.push(AudioCue::PlayNamedSe {
                        path: tag.clone(),
                        volume: 0.9,
                    });
                }
            }
            // 0x03 PLAY_VOICE / 0x69 PLAY_MP_VOICE: loose `sound/voice/<name>.dat` (60 Hz lip-sync + AHX)
            (0x03 | 0x69, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    let lip_sync = match self.assets.inspect_loose_voice_header(&mut self.vfs, tag)
                    {
                        Ok(Some((_, env_opt))) => {
                            if self.verify_audio_headers {
                                self.state.stats.voice_headers_ok += 1;
                            }
                            if env_opt.is_none() {
                                self.diagnostics.emit(
                                    Severity::Warn,
                                    Category::Audio,
                                    "missing_lip_sync",
                                    format!("Voice {tag} has no lip envelope"),
                                );
                            }
                            env_opt.map(|env| {
                                self.state.stats.voicepack_entries_synced += 1;
                                vol_envelope_to_voicepack_entry(tag, &env)
                            })
                        }
                        Ok(None) => {
                            self.missing(Category::Audio, format!("Voice {tag} not found"));
                            None
                        }
                        Err(err) => {
                            self.resolution_error(
                                Category::Audio,
                                format!("Gen 1.0 voice {tag}: {err}"),
                            );
                            None
                        }
                    };
                    self.pending_loose_voice_lip_sync = lip_sync.clone();
                    self.pending_loose_voice_name = Some(tag.clone());
                    self.state.audio_cues.push(AudioCue::PlayNamedVoice {
                        path: tag.clone(),
                        lip_sync,
                    });
                }
            }
            // 0x66 MP_EXPR / 0x67 MP_HEAD_GAZE / 0x6a MP_MOOD_DELTA / 0x6b MP_TENSION_SET
            (0x66, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let preset = args.first().copied().unwrap_or(0).max(0) as usize;
                if self.state.motion_portrait.is_none() {
                    let ch = self
                        .state
                        .sos_state
                        .active_character
                        .clone()
                        .unwrap_or_else(|| {
                            let stem = self.current_script_stem.as_deref().unwrap_or("");
                            infer_yakusoku_mp_char(stem).to_string()
                        });
                    self.load_mp_v1_actor(&ch);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_preset(preset);
                }
            }
            (0x67, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let yaw = (args.first().copied().unwrap_or(0) as f32 * 0.05).clamp(-1.0, 1.0);
                let pitch = (args.get(1).copied().unwrap_or(0) as f32 * 0.05).clamp(-1.0, 1.0);
                if self.state.motion_portrait.is_none() {
                    let ch = self
                        .state
                        .sos_state
                        .active_character
                        .clone()
                        .unwrap_or_else(|| {
                            let stem = self.current_script_stem.as_deref().unwrap_or("");
                            infer_yakusoku_mp_char(stem).to_string()
                        });
                    self.load_mp_v1_actor(&ch);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_head_pose(pitch, yaw, 0.0, 220);
                }
            }
            (0x6a, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                for (i, delta) in args.iter().take(4).enumerate() {
                    self.state.sos_state.mood[i] = self.state.sos_state.mood[i]
                        .saturating_add(*delta)
                        .clamp(-100, 100);
                }
            }
            (0x6b, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                if let Some(&val) = args.first() {
                    self.state.sos_state.tension = val.clamp(0, 100);
                }
            }
            // 0x20 SOS_TALK: launch or close Gen 1.0 S.O.S. conversation backed by `data/mp/<stem>.btd`.
            // In retail `OBJ\0` bytecode, `0x20` takes a 16-bit mode operand (`1` = enter S.O.S. using
            // `<current_script_stem_without_s_>.btd`, `0` = exit S.O.S.); named-tag overrides are also supported.
            (0x20, ObjOperands::NamedStringArgs { tag, .. }) => {
                self.launch_gen10_sos_talk(tag.trim());
            }
            (0x20, ObjOperands::FixedI32(args)) => {
                let mode = args.first().copied().unwrap_or(1);
                if mode == 0 {
                    self.state.sos_state.active = false;
                } else {
                    let derived = self
                        .current_script_stem
                        .as_deref()
                        .map(|s| {
                            s.strip_prefix("s_")
                                .or_else(|| s.strip_prefix("S_"))
                                .unwrap_or(s)
                                .to_string()
                        })
                        .unwrap_or_default();
                    self.launch_gen10_sos_talk(&derived);
                }
            }
            // 0x21 LOAD_MAP: School Festival map event table (`data/map/map*.bin`)
            (0x21, ObjOperands::NamedStringArgs { tag, .. }) => {
                let map_name = tag.trim();
                self.state.sos_state.active_map = Some(map_name.to_string());
                self.state.location_name = Some(format!("North High ({map_name})"));
                let result = self.assets.load_yakusoku_map(&mut self.vfs, map_name);
                if let Some(map_tbl) =
                    self.resolved(Category::Subsystem, format_args!("Map {map_name}"), result)
                {
                    self.state.map_pins = map_tbl
                        .events
                        .iter()
                        .enumerate()
                        .map(|(i, ev)| TownMapPin {
                            name: format!("Loc#{} ({})", ev.location_id, ev.script_name),
                            x: 60 + ((i % 4) as i32) * 95,
                            y: 70 + ((i / 4) as i32) * 48,
                        })
                        .collect();
                    self.state.map_overlay_active = !self.state.map_pins.is_empty();
                }
            }
            // 0x7c ENDING_UNLOCK
            (0x7c, ObjOperands::FixedI32(args)) => {
                let end_id = args.first().copied().unwrap_or(0);
                self.state
                    .cleared_endings
                    .insert(format!("{}:END_{end_id:03}", format_disc_id(&self.disc_id)));
            }
            // 0x17 RETURN_SOS: exit S.O.S. interactive conversation mode
            (0x17, _) => {
                self.state.sos_state.active = false;
            }
            // 0x1a PRELOAD_BEGIN / 0x1b PRELOAD_END: asset preload batch brackets
            (0x1a | 0x1b, _) => {}
            // 0x30 MP_POSE_CMD: MotionPortrait v1 pose/expression preset
            (0x30, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let preset = args.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.set_preset(preset);
                }
            }
            // 0x32 CHARA_SHOW (bytecode packed form): `[sub, chara_id, x, ...]`
            (0x32, ObjOperands::FixedI32(args)) => {
                let chara_id = args.get(1).copied().unwrap_or(0);
                if let Some(ch) = yakusoku_chara_id_to_mp_name(chara_id) {
                    self.state.sos_state.active_character = Some(ch.to_string());
                    self.load_mp_v1_actor(ch);
                    if let Some(ref mut mp) = self.state.motion_portrait {
                        mp.instance.visible = true;
                        mp.instance.set_alpha(1.0);
                    }
                }
            }
            // 0x34 CHARA_MOVE: adjust active portrait/MP horizontal placement
            (0x34, ObjOperands::FixedI32(args)) => {
                let x = args.get(2).copied().unwrap_or(240).clamp(0, 480) as f32;
                let y = args.get(3).copied().unwrap_or(0).clamp(-120, 272) as f32;
                if let Some(ref mut p) = self.state.portraits.get_mut(&0) {
                    p.move_to(x, y, 250);
                }
                if let Some(ref mut mp) = self.state.motion_portrait {
                    let [_, vy, vw, vh] = mp.instance.viewport;
                    mp.instance.set_viewport(x - vw * 0.5, vy, vw, vh);
                }
            }
            // 0x35 CHARA_RES: preload/release character MotionPortrait resource
            (0x35, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 2 {
                    self.state.portraits.clear();
                    self.state.motion_portrait = None;
                }
            }
            // 0x38 BG_RES / 0x3c OBJ_RES: preload or release loose GIM resource
            (0x38 | 0x3c, ObjOperands::NamedStringArgs { tag, .. }) => {
                if !tag.trim().is_empty() {
                    let _ = self.assets.resolve_loose_gim(&mut self.vfs, tag);
                }
            }
            (0x38 | 0x3c, _) => {}
            // 0x3d TEXTBOX_SPEAKER: update speaker indicator (`sub=3` clears)
            (0x3d, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 3 {
                    self.state.sos_state.active_character = None;
                } else if let Some(&spk_id) = args.get(1) {
                    if let Some(ch) = yakusoku_chara_id_to_mp_name(spk_id) {
                        self.state.sos_state.active_character = Some(ch.to_string());
                    }
                }
            }
            // 0x40 LAYER_TIME_CMD: layer timing/clock marker
            (0x40, _) => {}
            // 0x59 SCREEN_SHAKE: `[sub, intensity, ...]` (`sub=3` stops shake)
            (0x59, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if sub == 3 {
                    self.state.camera.start_shake(0.0, 0.0, 0);
                } else {
                    let mag = (args.get(1).copied().unwrap_or(4).abs() as f32).clamp(2.0, 16.0);
                    self.state.camera.start_shake(mag, mag * 0.5, 350);
                }
            }
            // 0x5c EFFECT_MODE / 0x76 EFFECT_CMD_76: screen effect toggle/mode
            (0x5c | 0x76, _) => {}
            // 0x5d SE_CMD (bytecode numeric form): `[sub, se_id, ...]`
            (0x5d, ObjOperands::FixedI32(args)) => {
                let sub = args.first().copied().unwrap_or(0);
                if matches!(sub, 2 | 3) {
                    self.state
                        .audio_cues
                        .push(AudioCue::StopSe { fade_ms: 200 });
                } else if let Some(&se_id) = args.get(1) {
                    let tag = format!("se{se_id:03}");
                    self.state.last_se_label = Some(tag.clone());
                    self.state.audio_cues.push(AudioCue::PlayNamedSe {
                        path: tag,
                        volume: 0.9,
                    });
                }
            }
            // 0x65 VOICE_SYNC: voice completion synchronization barrier
            (0x65, _) => {}
            // 0x68 MP_FLAG: enable/disable MotionPortrait v1 auto-blink/overlay state
            (0x68, ObjOperands::FixedI32(args)) => {
                self.state.stats.mp_commands_handled += 1;
                let enabled = args.first().copied().unwrap_or(0) != 0;
                if let Some(ref mut mp) = self.state.motion_portrait {
                    mp.instance.auto_blink = enabled;
                }
            }
            // 0x6c MP_SYNC: MotionPortrait v1 transition sync barrier
            (0x6c, _) => {
                self.state.stats.mp_commands_handled += 1;
            }
            // 0x73 CG_MODE_73: toggle EventCG framing/viewer flag
            (0x73, _) => {}
            // 0x77 MSG_READ_ID: message read-tracking index
            (0x77, _) => {}
            // 0x52 BG_SCROLL: scroll/pan background layer (`tag`, `[mode, dx, dy, frames]`)
            (0x52, ObjOperands::NamedStringArgs { tag, args }) => {
                let name = tag.trim();
                if !name.is_empty() {
                    if let Ok(Some(asset)) = self.assets.resolve_loose_gim(&mut self.vfs, name) {
                        let cmd = LayerImageCmd {
                            layer: LayerSlot::Background,
                            image_id: 0,
                            alpha_from: 255,
                            alpha_to: 255,
                            duration_ms: 0,
                            mode: 0,
                            scale_pct: 100,
                        };
                        self.state.layers.insert(
                            LayerSlot::Background,
                            VisualLayerState::from_cmd(&cmd, Some(asset)),
                        );
                    }
                }
                let dx = args.get(1).copied().unwrap_or(0) as f32;
                let dy = args.get(2).copied().unwrap_or(0) as f32;
                let frames = args.get(3).copied().unwrap_or(0).max(0) as u32;
                self.state.camera.start_pan(
                    dx.clamp(-128.0, 128.0),
                    dy.clamp(-128.0, 128.0),
                    1.0,
                    frames * 16,
                );
            }
            // 0x53 OBJ_SCROLL: scroll/display loose cut-in object (`tag`, `[mode, dx, dy, frames]`)
            (0x53, ObjOperands::NamedStringArgs { tag, .. }) => {
                let name = tag.trim();
                if !name.is_empty() {
                    if let Ok(Some(asset)) = self.assets.resolve_loose_gim(&mut self.vfs, name) {
                        self.state.stats.cutin_resolved += 1;
                        let cmd = LayerImageCmd {
                            layer: LayerSlot::CutIn,
                            image_id: 0,
                            alpha_from: 255,
                            alpha_to: 255,
                            duration_ms: 0,
                            mode: 0,
                            scale_pct: 100,
                        };
                        self.state.layers.insert(
                            LayerSlot::CutIn,
                            VisualLayerState::from_cmd(&cmd, Some(asset)),
                        );
                    }
                }
            }
            // 0x6f / 0x71 / 0x72 / 0x74 / 0x7f: Gen 1.0 UI/demo/scene-sync markers
            (0x6f | 0x71 | 0x72 | 0x74 | 0x7f, _) => {}
            // 0x63 / 0x64 / 0x78..=0x7b / 0x7d / 0x7e: scene/UI/movie sync markers
            (0x63 | 0x64 | 0x78 | 0x79 | 0x7a | 0x7b | 0x7d | 0x7e, _) => {}
            _ => return false,
        }
        true
    }

    fn launch_gen10_sos_talk(&mut self, btd_name: &str) {
        self.state.stats.mp_commands_handled += 1;
        let btd_clean = btd_name.trim();
        self.state.sos_state.active = true;
        if !btd_clean.is_empty() {
            self.state.sos_state.active_btd = Some(btd_clean.to_string());
        }
        let inferred_char = infer_yakusoku_mp_char(btd_clean);
        self.state.sos_state.active_character = Some(inferred_char.to_string());
        self.load_mp_v1_actor(inferred_char);

        if btd_clean.is_empty() {
            return;
        }
        let result = self.assets.load_btd_table(&mut self.vfs, btd_clean);
        if let Some(table) = self.resolved(
            Category::Subsystem,
            format_args!("S.O.S. BTD {btd_clean}"),
            result,
        ) {
            let mut slots = Vec::new();
            let mut targets = Vec::new();
            for (gi, grp) in table.groups.iter().enumerate() {
                let mut opts = Vec::new();
                let mut grp_targets = Vec::new();
                for ch in &grp.choices {
                    let label = if ch.text.trim().is_empty() {
                        ch.target_script.clone()
                    } else {
                        ch.text.clone()
                    };
                    opts.push(TopicMenuOption {
                        label,
                        flag: u32::from(ch.flags),
                        emotion_targets: [0; 8],
                    });
                    let deltas = [
                        ch.mood_weights[0] as i8,
                        ch.mood_weights[1] as i8,
                        ch.mood_weights[2] as i8,
                        ch.mood_weights[3] as i8,
                    ];
                    grp_targets.push((ch.target_script.clone(), deltas));
                }
                if !opts.is_empty() {
                    slots.push(MpTopicSlot {
                        slot_id: gi as u32,
                        title: if grp.category.trim().is_empty() {
                            format!("S.O.S. Topic #{}", gi + 1)
                        } else {
                            grp.category.clone()
                        },
                        options: opts,
                    });
                    targets.push(grp_targets);
                }
            }
            if !slots.is_empty() {
                let m = self.state.sos_state.mood;
                let header = format!(
                    "S.O.S. ({})  Tension:{}  Mood:{}/{}/{}/{}",
                    inferred_char, self.state.sos_state.tension, m[0], m[1], m[2], m[3]
                );
                self.pending_sos_btd_menu = Some(MpTopicPresentation {
                    character_key: inferred_char.to_string(),
                    emotion_level: MpEmotionLevel::Joy1,
                    emotion_state_index: 0,
                    custom_header: Some(header),
                    dispatch: TopicMenuDispatch::YakusokuSos { targets },
                    slots,
                    selected_topic: 0,
                    expanded_topic: None,
                    selected_option: 0,
                });
            }
        }
    }

    /// Handles `CpkAno` (*Anohana*) sprite control (`0x00E7`), window mode (`0x00F9`),
    /// layer toggle (`0x00DB`), and time-of-day (`0x00DF`) commands. Returns `true` if handled.
    fn handle_cpk_ano_game_command(&mut self, opcode: u16, operands: &ObjOperands) -> bool {
        let ObjOperands::FixedI32(vals) = operands else {
            return false;
        };
        match opcode {
            // (0x00, 0xFF) Label anchor / scene header (resolved in `AnoScript::to_ir`)
            0x00FF => true,
            // (0x00, 0xD8) Chapter / transition marker
            0x00D8 => true,
            // (0x00, 0xDF) Time-of-day header marker (`0..=3`)
            0x00DF => true,
            // (0x00, 0xDB) Layer/transition toggle (`0..=2`)
            0x00DB => true,
            // (0x00, 0xE0) Scene-end toggle
            0x00E0 => true,
            // (0x00, 0xE4) Memory / event trigger
            0x00E4 => true,
            // (0x00, 0xF0) Mode toggle
            0x00F0 => true,
            // (0x00, 0xF9) Dialogue window mode `(style, open)`
            0x00F9 => {
                let open = vals.get(1).copied().unwrap_or(1) != 0;
                self.state.window_open = open;
                self.state.window_target_alpha = if open { 1.0 } else { 0.0 };
                true
            }
            // (0x00, 0xE7) Sprite control `[slot, sub, params...]`
            0x00E7 => {
                let slot = vals.first().copied().unwrap_or(0).max(0) as u16;
                let sub = vals.get(1).copied().unwrap_or(0);
                let Some(p) = self.state.portraits.get_mut(&slot) else {
                    return true;
                };
                match sub {
                    // Position `(dur_frames, x_left, y_top)` — signed 16-bit virtual PSP coords.
                    0 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        let x_left = vals.get(3).copied().unwrap_or(0) as u16 as i16 as f32;
                        let y_top = vals.get(4).copied().unwrap_or(0) as u16 as i16 as f32;
                        let body_w = p
                            .layout
                            .as_ref()
                            .map(|l| l.canvas_size[0])
                            .or_else(|| {
                                p.layers
                                    .as_ref()
                                    .and_then(|ls| ls.first())
                                    .map(|g| g.width as f32)
                            })
                            .unwrap_or(256.0);
                        p.move_to(x_left + body_w * 0.5, y_top, dur_ms);
                    }
                    // Scale/move tween `(dur, sx, sy, ex, ey)`
                    1 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        let end_x = vals.get(5).copied().unwrap_or(0) as u16 as i16 as f32;
                        let end_y = vals.get(6).copied().unwrap_or(0) as u16 as i16 as f32;
                        let body_w = p.layout.as_ref().map(|l| l.canvas_size[0]).unwrap_or(256.0);
                        p.move_to(end_x + body_w * 0.5, end_y, dur_ms);
                    }
                    // Reset/stop tween
                    2 => {}
                    // Face expression index (`1..=4` -> 0-based `0..4`)
                    3 => {
                        let expr = vals.get(2).copied().unwrap_or(1).max(1) as u32;
                        p.expression_id = (expr - 1) % 4;
                    }
                    // Hide / fade-out `(dur_frames)`
                    4 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        p.fade_out(dur_ms);
                    }
                    // Show / fade-in `(dur_frames)`
                    5 => {
                        let dur_ms = vals.get(2).copied().unwrap_or(0).max(0) as u32 * 16;
                        p.show(if dur_ms == 0 { 255 } else { 0 }, 255, dur_ms);
                    }
                    // Z-order / draw priority (`0..=9`)
                    9 => {}
                    // Flip/mode flag (`0..=1`)
                    10 => {}
                    _ => {}
                }
                true
            }
            _ => false,
        }
    }

    /// Handles Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II, Timeline Phase-Jump,
    /// Item/Hint, Mikuru Hint Mail, and Chapter Banner commands. Returns `true` if handled.
    fn handle_gen20b_game_command(&mut self, opcode: u16, operands: &ObjOperands) -> bool {
        match (opcode, operands) {
            // OP 1100: Phase-Jump bookmark / node unlock
            (1100, ObjOperands::FixedI32(vals)) => {
                let bm_id = vals.first().copied().unwrap_or(0);
                let tag = format!("PHASE_BM_{bm_id:03}");
                self.state.visited_flowchart_nodes.insert(tag.clone());
                if !self.state.sos2_state.bookmarks.contains(&tag) {
                    self.state.sos2_state.bookmarks.push(tag);
                }
                true
            }
            // OP 1200: TIMELINE_MODE
            (1200, ObjOperands::FixedI32(vals)) => {
                let mode = vals.first().copied().unwrap_or(0);
                self.state.sos2_state.active = mode != 0;
                true
            }
            // OP 1300: SOS2_ITEM_HINT — item acquisition & clue prompt backed by `itemlist.csv`
            (
                1300,
                ObjOperands::Sos2ItemHint {
                    subcmd,
                    args,
                    label,
                },
            ) => {
                let item_id = args.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(ref lbl) = label {
                    if !lbl.trim().is_empty() {
                        self.state.banner_text = Some(lbl.clone());
                        self.state.banner_remaining_secs = 3.5;
                    }
                }
                if *subcmd == 0 || *subcmd == 1 {
                    if let Some(ref tbl) = self.tables.item_list {
                        if let Some(entry) = tbl.entries.iter().find(|e| e.index == item_id) {
                            if !self.state.inventory.iter().any(|i| i.item_id == item_id) {
                                self.state.inventory.push(InventoryItem {
                                    item_id,
                                    tag: format!("SOS2_ITM_{item_id:03}"),
                                    name: entry.name.clone(),
                                    description: entry.description.clone(),
                                });
                                self.state.banner_text =
                                    Some(format!("アイテム入手: {}", entry.name));
                                self.state.banner_remaining_secs = 3.5;
                            }
                        }
                    }
                }
                true
            }
            // OP 1400: SOS2_SCENE_PHASE — timeline day/clock update & Scene Union `.funi` launch
            (
                1400,
                ObjOperands::Sos2ScenePhase {
                    subcmd,
                    param,
                    funi_name,
                    scene_name,
                },
            ) => {
                match *subcmd {
                    0 => {
                        // Verified across `ULJS-00371` scripts: packed `u32` is
                        // `(day << 24) | (hhmm << 8) | phase_sub`
                        // (e.g. `0x01038402` -> Day 1, 900 -> 09:00, sub=2).
                        let raw = *param;
                        let day = ((raw >> 24) & 0xFF).max(1) as u8;
                        let hhmm = (raw >> 8) & 0xFFFF;
                        let hour = ((hhmm / 100) as u8).min(23);
                        let minute = ((hhmm % 100) as u8).min(59);
                        self.state.sos2_state.day = day;
                        self.state.sos2_state.hour = hour;
                        self.state.sos2_state.minute = minute;
                        self.state.calendar_date = Some((day, 12, (17 + day).min(31)));
                        let phase_lbl = self.state.sos2_state.phase_id.as_deref().unwrap_or("A01");
                        self.state.location_name = Some(format!(
                            "Phase {phase_lbl} • Day {day} {hour:02}:{minute:02}"
                        ));
                    }
                    3 => {
                        let target = funi_name
                            .as_deref()
                            .or(scene_name.as_deref())
                            .unwrap_or("Union_MAP01");
                        self.state.sos2_state.active_scene_union = Some(target.to_string());
                        self.load_funi_actor(target, 0, scene_name.as_deref(), &[]);
                    }
                    4 => {
                        self.state.sos2_state.active_scene_union = None;
                    }
                    _ => {}
                }
                true
            }
            // OP 1600: Mikuru Hint Mail trigger backed by `hintmail.csv`
            (1600, ObjOperands::FixedI32(vals)) => {
                let mail_idx = vals.first().copied().unwrap_or(0).max(0) as usize;
                if let Some(mail) = self.tables.hint_mails.get(mail_idx).cloned() {
                    if !self
                        .state
                        .sos2_state
                        .received_hint_mails
                        .contains(&mail_idx)
                    {
                        self.state.sos2_state.received_hint_mails.push(mail_idx);
                    }
                    let lines: Vec<String> = mail.body.lines().map(str::to_string).collect();
                    self.state.document_popup = Some(OreimoDocumentPopup {
                        kind: OreimoDocumentKind::MailBbs,
                        visible: true,
                        title: Some(mail.subject),
                        author: Some(format!("{} -> {}", mail.sender, mail.recipient)),
                        date: Some(format!("{} {} ({})", mail.day, mail.time, mail.location)),
                        lines,
                    });
                    self.pending_document_yield = true;
                }
                true
            }
            // OP 1701..1703: S.O.S. II topic flag & session open/close
            (1701, ObjOperands::FixedI32(vals)) => {
                self.state.stats.mp_commands_handled += 1;
                let sub = vals.first().copied().unwrap_or(0);
                let topic_id = vals.get(1).copied().unwrap_or(0).max(0) as u32;
                self.state.sos2_state.topic_flags.insert(topic_id, sub);
                true
            }
            (1702, _) => {
                self.state.stats.mp_commands_handled += 1;
                self.state.sos2_state.active = true;
                true
            }
            (1703, _) => {
                self.state.stats.mp_commands_handled += 1;
                self.state.sos2_state.active = false;
                true
            }
            // OP 1800: SOS2_CHAPTER_BANNER
            (1800, ObjOperands::Sos2ChapterBanner { asset_name, .. }) => {
                if !asset_name.trim().is_empty() {
                    let clean = asset_name.trim().to_string();
                    self.state.chapter_title = Some(clean.clone());
                    match self.assets.resolve_seekmap_gim(&mut self.vfs, &clean) {
                        Ok(Some(asset)) => {
                            if let Some(gim) = asset.layers.first().cloned() {
                                self.state.banner_texture_key = Some(asset.path);
                                self.state.banner_texture = Some(Arc::new(gim));
                                self.state.banner_text = None;
                            } else {
                                self.state.banner_texture_key = None;
                                self.state.banner_texture = None;
                                self.state.banner_text = Some(clean.clone());
                            }
                        }
                        _ => {
                            self.state.banner_texture_key = None;
                            self.state.banner_texture = None;
                            self.state.banner_text = Some(clean.clone());
                        }
                    }
                    self.state.banner_remaining_secs = 3.5;
                    self.state.visited_flowchart_nodes.insert(clean);
                }
                true
            }
            // OP 1900: Gen 2.0b tutorial / overlay mode toggle (`[1, 0]` enable, `[0, 0]` disable)
            (1900, ObjOperands::FixedI32(vals)) => {
                let enabled = vals.first().copied().unwrap_or(0) != 0;
                self.state.sos2_state.active = enabled;
                true
            }
            // OP 2200: ENDING_COMPLETE
            (2200, ObjOperands::FixedI32(vals)) => {
                let end_id = vals.first().copied().unwrap_or(0);
                self.state.cleared_endings.insert(format!(
                    "{}:SOS2_END_{end_id:03}",
                    format_disc_id(&self.disc_id)
                ));
                true
            }
            _ => false,
        }
    }
}

fn vol_envelope_to_voicepack_entry(name: &str, env: &ogw_audio::VolEnvelope) -> VoicePackEntry {
    let steps: Vec<u8> = env.steps.iter().map(|&v| u8::from(v >= 0.12)).collect();
    let duration_ms = if env.duration_ms > 0 {
        env.duration_ms
    } else {
        (steps.len() as u32) * 16
    };
    VoicePackEntry {
        index: 0,
        name: Some(name.to_string()),
        duration_ms,
        steps,
    }
}

fn yakusoku_chara_id_to_mp_name(id: i32) -> Option<&'static str> {
    match id {
        2 => Some("haruhi"),
        3 => Some("mikuru"),
        4 => Some("nagato"),
        5 => Some("koizumi"),
        6 => Some("turuya"),
        7 => Some("shamisen"),
        _ => None,
    }
}

fn infer_yakusoku_mp_char(btd_name: &str) -> &'static str {
    let low = btd_name.to_ascii_lowercase();
    if low.contains("mik") {
        "mikuru"
    } else if low.contains("nag") || low.contains("yuk") {
        "nagato"
    } else if low.contains("koi") {
        "koizumi"
    } else if low.contains("tur") || low.contains("tsu") {
        "turuya"
    } else if low.contains("sha") {
        "shamisen"
    } else {
        "haruhi"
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
        Self::open_with_diagnostics(vfs, start_script, DiagnosticConfig::from_env())
    }

    /// Configures logging before the first script and translation overrides are loaded.
    pub fn open_with_diagnostics(
        vfs: MountedVfs,
        start_script: Option<&str>,
        config: DiagnosticConfig,
    ) -> Result<Self> {
        let override_dirs = vfs.override_dirs().to_vec();
        let verify_crc = vfs.verify_crc();
        let host = SceneHost::open_with_diagnostics(vfs, config)?;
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
        Self::open_multi_disc_with_diagnostics(mount, start_script, DiagnosticConfig::from_env())
    }

    pub fn open_multi_disc_with_diagnostics(
        mount: MultiDiscMount,
        start_script: Option<&str>,
        config: DiagnosticConfig,
    ) -> Result<Self> {
        let slots = mount.discs().to_vec();
        let active_index = mount.active_index();
        let series_id = mount.logical_series_id().to_string();
        let override_dirs = mount.override_dirs().to_vec();
        let verify_crc = mount.verify_crc();
        let host = SceneHost::open_with_diagnostics(mount.into_active_vfs(), config)?;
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
        // The existing sink is transferred before the first VM instruction on the new disc.
        let mut new_host = SceneHost::open_with_diagnostics(vfs, DiagnosticConfig::default())?;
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
        std::mem::swap(&mut new_host.diagnostics, &mut self.host.diagnostics);
        new_host.diagnostics.new_disc();
        if let Err(err) = new_vm.start_script(&mut new_host, initial_id) {
            std::mem::swap(&mut new_host.diagnostics, &mut self.host.diagnostics);
            let vm = self.vm.state();
            self.host.diagnostics.script(
                vm.script_id,
                self.host.current_script_stem.as_deref().unwrap_or_default(),
            );
            self.host.diagnostics.position(vm.script_id, vm.pc);
            return Err(err.into());
        }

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
        if !active {
            self.host.state.active_voice_label = None;
        }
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
            .resolve_script_name(query)
            .ok_or_else(|| EngineError::Runtime(format!("script {query:?} not found")))?;
        self.start_script_id(script_id)
    }

    /// Jumps cleanly to `(script_id, insn_index)` (used by Route Flowchart node jumps).
    pub fn start_script_at_insn(&mut self, script_id: usize, insn_index: usize) -> Result<()> {
        self.start_script_id(script_id)?;
        if insn_index > 0 {
            self.vm.state_mut().pc = insn_index;
            self.host.diagnostics.position(script_id, insn_index);
            let len = self
                .host
                .ir_cache
                .get(&script_id)
                .map_or(0, |s| s.instructions.len());
            if insn_index >= len {
                self.host
                    .on_invalid_target(script_id, insn_index, "script jump", insn_index, len);
            }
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

    /// Jumps cleanly to `script_id`, resetting transient scene layers, overlays, subsystem visual state,
    /// pending host flags, playback toggles, dialogue, and prompts.
    pub fn start_script_id(&mut self, script_id: usize) -> Result<()> {
        self.host.state.layers.clear();
        self.host.state.portraits.clear();
        self.host.state.live2d_portraits.clear();
        self.host.state.motion_portrait = None;
        self.host.state.gen3.reset_transient_for_script();
        self.host.state.haganai.aaa_active = false;
        self.host.state.haganai.aaa_slots.clear();
        self.host.state.haganai.aaa_bubbles.clear();
        self.host.state.henneko.manpu_id = None;
        self.host.state.henneko.live2d_interactive_active = false;
        self.host.state.anohana.active_map_pins.clear();
        self.host.state.anohana.active_sprite_slots.clear();
        self.host.state.anohana.current_speaker_name = None;
        self.host.state.toaru.active_actors.clear();
        self.host.state.ookami.actpedia_toast = None;
        self.host.state.ookami.layer_group_stack.clear();
        self.host.state.reset_transient_overlays();
        self.host.state.map_pins.clear();
        self.host.reset_pending_flags();
        self.host.state.portrait_tint = [1.0, 1.0, 1.0];
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
        self.host.state.camera = CameraState::default();
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        self.vm.start_script(&mut self.host, script_id)?;
        self.block = RuntimeBlock::Ready;
        Ok(())
    }

    /// Performs a full clean reset for a New Game session before launching `script_id`.
    pub fn reset_for_new_game(&mut self, script_id: usize) -> Result<()> {
        self.vm.state_mut().local_vars.clear();
        self.host.state.backlog.clear();
        self.host.state.chapter_title = None;
        self.host.state.location_name = None;
        self.host.state.location_bg_id = None;
        self.host.state.calendar_date = None;
        self.host.state.inventory.clear();
        self.host.state.sos_state = SosState::default();
        self.host.state.sos2_state = Sos2State::default();
        self.host.state.haganai = HaganaiSubsystemState::default();
        self.host.state.ookami = OokamiSubsystemState::default();
        self.host.state.henneko = HennekoSubsystemState::default();
        self.host.state.anohana = AnohanaSubsystemState::default();
        self.host.state.toaru = ToaruSubsystemState::default();
        self.host.state.gen3 = Gen3SubsystemState::default();
        self.host.state.sys_save_flags = [0, 1, 1];
        self.host.state.sys_transition_speed = 1.0;
        self.host.state.last_sys_transition = None;
        self.host.state.active_bgm_label = [None, None];
        self.host.state.last_se_label = None;
        self.host.state.active_voice_label = None;
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.play_time_secs = 0.0;
        self.host.reset_pending_flags();
        self.host.state.reset_transient_overlays();
        self.start_script_id(script_id)
    }

    /// Resets transient per-script VM `local_vars` and Gen 3.0 scene state before launching an
    /// isolated standalone script (used by `ogw-cli audit` so `L[200]` / transient actors never
    /// leak across unrelated scripts while keeping real in-game handoffs intact).
    pub fn reset_for_standalone_script(&mut self, script_id: usize) -> Result<()> {
        self.vm.state_mut().local_vars.clear();
        self.host.state.gen3.reset_transient_for_script();
        self.start_script_id(script_id)
    }

    /// Advances the scene runtime by real frame delta-time `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) -> Result<()> {
        let dt = dt_seconds.clamp(0.0, 0.1);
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
                self.host.state.banner_texture_key = None;
                self.host.state.banner_texture = None;
            }
        }
        if self.host.state.last_ois_hit_remaining_secs > 0.0 {
            self.host.state.last_ois_hit_remaining_secs =
                (self.host.state.last_ois_hit_remaining_secs - dt).max(0.0);
            if self.host.state.last_ois_hit_remaining_secs <= 0.0 {
                self.host.state.last_ois_hit = None;
            }
        }
        // Tick Gen 2.0c keyword unlock toast & floating AAA bubbles
        if let Some(ref mut toast) = self.host.state.keyword_toast {
            toast.remaining_secs = (toast.remaining_secs - dt).max(0.0);
            if toast.remaining_secs <= 0.0 {
                self.host.state.keyword_toast = None;
            }
        }
        if !self.host.state.haganai.aaa_bubbles.is_empty() {
            let dt_ms = dt * 1000.0;
            for b in &mut self.host.state.haganai.aaa_bubbles {
                b.remaining_ms = (b.remaining_ms - dt_ms).max(0.0);
            }
            self.host
                .state
                .haganai
                .aaa_bubbles
                .retain(|b| b.remaining_ms > 0.0);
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
        } else if let Some(b) = self.host.state.haganai.aaa_bubbles.last() {
            (b.speaker_id >= 0).then_some(b.speaker_id as u32)
        } else {
            None
        };
        let is_gen20c = self.host.generation == EngineGeneration::Gen2_0c;
        let target_char_exists = is_gen20c
            && target_l2d_slot.is_some_and(|tgt| {
                self.host
                    .state
                    .live2d_portraits
                    .values()
                    .any(|p| p.visible && p.character_id == tgt)
            });
        let target_l2d_exists = target_char_exists
            || target_l2d_slot
                .is_some_and(|tgt| self.host.state.live2d_portraits.contains_key(&tgt));
        let mut meshes_evaluated = 0usize;
        for (&slot, actor) in self.host.state.live2d_portraits.iter_mut() {
            let is_speaking = match target_l2d_slot {
                Some(tgt) => {
                    if target_char_exists {
                        actor.visible && actor.character_id == tgt
                    } else {
                        tgt == slot
                            || (visible_l2d_count == 1 && actor.visible && !target_l2d_exists)
                    }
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

        // Update Gen 3.0 PhyreEngine 3D camera tweens, shake, and `.ags.phyre` skeletal animation.
        if self.host.generation == EngineGeneration::Gen3_0 {
            self.host.state.gen3.update_camera(dt);
            for actor in self.host.state.gen3.actors.values_mut() {
                actor.advance_animation(dt, mouth_open);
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
            RuntimeBlock::AaaChoice => {
                let timed_out = if let Some(ref mut aaa) = self.host.state.aaa_choice {
                    aaa.remaining_secs = (aaa.remaining_secs - dt).max(0.0);
                    aaa.remaining_secs <= 0.0
                } else {
                    false
                };
                if timed_out {
                    self.resolve_aaa_timeout()?;
                }
            }
            RuntimeBlock::Ready
            | RuntimeBlock::Choice
            | RuntimeBlock::OisChoice
            | RuntimeBlock::MpTopicMenu
            | RuntimeBlock::DocumentPopup
            | RuntimeBlock::MapSelect
            | RuntimeBlock::Movie
            | RuntimeBlock::Halted => {}
        }

        // 4. Step the ScriptVm when unblocked until the next interactive yield.
        if self.block == RuntimeBlock::Ready {
            self.step_until_blocked(256)?;
        } else {
            self.host.check_anomalies();
        }

        Ok(())
    }

    /// Steps the VM until it hits a blocking yield (Dialogue, Choice, Wait, Movie, Tsukkomi, Halted).
    fn step_until_blocked(&mut self, max_steps: usize) -> Result<()> {
        let result = self.run_until_blocked(max_steps);
        self.host.check_anomalies();
        if let Err(err) = &result {
            self.host
                .diagnostics
                .emit(Severity::Error, Category::Vm, "vm_error", err.to_string());
        }
        result
    }

    fn run_until_blocked(&mut self, max_steps: usize) -> Result<()> {
        for _ in 0..max_steps {
            match self.vm.step(&mut self.host)? {
                VmYield::Continue => {
                    if self.host.take_pending_gen11_clock_end() {
                        let script_id = self.vm.state().script_id;
                        let op_pc = self.vm.state().pc.saturating_sub(1);
                        let result = self.host.next_gen11_clock_result(script_id, op_pc);
                        self.vm.set_var(ogw_script::VarScope::Local, 120, 1);
                        self.vm.set_var(ogw_script::VarScope::Local, 125, result);
                    }
                    for (var_id, value) in self.host.take_pending_local_writes() {
                        self.vm.set_var(ogw_script::VarScope::Local, var_id, value);
                    }
                    if let Some(btd_pres) = self.host.take_pending_sos_btd_menu() {
                        self.host.state.mp_topic_menu = Some(btd_pres);
                        self.block = RuntimeBlock::MpTopicMenu;
                        return Ok(());
                    }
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
                    if let Some((prompt, title, var_expr)) = self.host.pending_gen3_route_ui.take()
                    {
                        // Verified `APR_NONE0000` `OP 721` contract: `0` = Yes (proceed), `1` = No (cancel).
                        self.host.active_gen3_route_ui_var = Some(var_expr);
                        let yes_label = if title.trim().is_empty() {
                            "Yes".to_string()
                        } else {
                            format!("Yes ({})", title.trim())
                        };
                        let no_label = "No".to_string();
                        self.host.state.choice = Some(ChoicePresentation {
                            script_id: self.vm.state().script_id,
                            insn_index: self.vm.state().pc.saturating_sub(1),
                            global_choice_id: None,
                            is_debug_menu: false,
                            options: vec![
                                ChoiceItemView {
                                    index: 0,
                                    text: yes_label,
                                    target_insn: 0,
                                    visited: false,
                                    enabled: true,
                                },
                                ChoiceItemView {
                                    index: 1,
                                    text: no_label,
                                    target_insn: 0,
                                    visited: false,
                                    enabled: true,
                                },
                            ],
                            cancel_option: None,
                            selected: 0,
                        });
                        if !prompt.trim().is_empty() {
                            self.host.state.banner_text = Some(prompt);
                            self.host.state.banner_remaining_secs = 3.0;
                        }
                        self.block = RuntimeBlock::Choice;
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
                    let pending_voice_name = self.host.take_pending_loose_voice_name();
                    let vp_entry = if voice_id >= 0 {
                        let entry = self.host.lookup_voicepack_entry(script_id, insn_index);
                        if entry
                            .as_ref()
                            .is_some_and(|e| !e.steps.is_empty() && e.duration_ms > 0)
                        {
                            self.host.state.stats.voicepack_entries_synced += 1;
                        } else if !is_silence_only_dialogue(&line) {
                            self.host.diagnostics.emit(
                                Severity::Warn,
                                Category::Audio,
                                "missing_lip_sync",
                                format!("Voice {voice_id} has no lip envelope"),
                            );
                        }
                        if self.host.verify_audio_headers {
                            match self.host.inspect_voice_header(voice_id as u32) {
                                Ok(Some(_)) => self.host.state.stats.voice_headers_ok += 1,
                                Ok(None) => self.host.missing(
                                    Category::Audio,
                                    format!("Voice bank or clip {voice_id} not found"),
                                ),
                                Err(err) => {
                                    self.host.resolution_error(
                                        Category::Audio,
                                        format!("Voice id={voice_id}: {err}"),
                                    );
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
                    } else if let Some(loose_env) = self.host.take_pending_loose_voice_lip_sync() {
                        Some(loose_env)
                    } else if pending_voice_name.is_some() {
                        None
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
                        voice_name: pending_voice_name.clone(),
                        voice_volume: 1.0,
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
                    if pending_voice_name.is_some() {
                        dlg.voice_playing = true;
                    }
                    dlg.chars_per_second = self.typewriter_chars_per_sec;
                    if self.typewriter_chars_per_sec >= 220.0 {
                        dlg.reveal_all();
                    }
                    self.host.state.dialogue = Some(dlg);
                    if self.host.generation == EngineGeneration::Gen3_0 && speaker_id >= 0 {
                        if let Some(&sprite_idx) =
                            self.host.state.gen3.slot_sprites.get(&(speaker_id as u16))
                        {
                            self.host.apply_gen3_window_face_for_sprite(sprite_idx);
                        }
                    }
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
                        Ok(None) => {
                            self.host.missing(
                                Category::Asset,
                                format!("Tukkomi cutin={cutin_id} not found"),
                            );
                            (None, None)
                        }
                        Err(err) => {
                            self.host.resolution_error(
                                Category::Asset,
                                format!("Tukkomi cutin={cutin_id}: {err}"),
                            );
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
                VmYield::Sos2TopicMenu { groups, .. } => {
                    let pres = build_sos2_topic_presentation(&groups, &self.host.state.sos2_state);
                    if !pres.slots.is_empty() {
                        self.host.state.sos2_state.active = true;
                        self.host.state.mp_topic_menu = Some(pres);
                        self.block = RuntimeBlock::MpTopicMenu;
                        return Ok(());
                    }
                    self.vm.choose(0)?;
                }
                VmYield::MapSelect {
                    map_id, hide_flags, ..
                } => {
                    let places = self
                        .host
                        .tables
                        .map_csvs
                        .get(&map_id)
                        .map(|m| {
                            m.visible_places(&hide_flags)
                                .into_iter()
                                .map(|(raw_index, p)| MapSelectPlaceView {
                                    raw_index,
                                    map_name: p.map_name.clone(),
                                    place_name: p.place_name.clone(),
                                    x: p.x,
                                    y: p.y,
                                    script_stem: p.script_stem.clone(),
                                    chara_image: p.chara_image.clone(),
                                    scale: p.scale,
                                    target_script_id: None,
                                    place_id: None,
                                })
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default();
                    self.host.state.map_select = Some(MapSelectPresentation {
                        map_id,
                        hide_flags,
                        places,
                        selected: 0,
                    });
                    self.block = RuntimeBlock::MapSelect;
                    return Ok(());
                }
                VmYield::HennekoMapSelect { entries, .. } => {
                    let places = entries
                        .into_iter()
                        .enumerate()
                        .map(|(raw_index, (target_sid, place_id, _icon))| {
                            let place_name = self
                                .host
                                .tables
                                .henneko_map_select
                                .as_ref()
                                .and_then(|t| {
                                    t.places
                                        .iter()
                                        .find(|p| p.data_id == place_id as u32)
                                        .map(|p| p.name.clone())
                                })
                                .unwrap_or_else(|| format!("place:{place_id}"));
                            let script_stem = (target_sid >= 0)
                                .then(|| {
                                    self.host
                                        .resolved_scripts
                                        .get(target_sid as usize)
                                        .map(|r| r.stem.clone())
                                })
                                .flatten()
                                .unwrap_or_default();
                            MapSelectPlaceView {
                                raw_index,
                                map_name: String::new(),
                                place_name,
                                x: 0,
                                y: 0,
                                script_stem,
                                chara_image: String::new(),
                                scale: 1.0,
                                target_script_id: (target_sid >= 0).then_some(target_sid as usize),
                                place_id: Some(place_id),
                            }
                        })
                        .collect();
                    self.host.state.map_select = Some(MapSelectPresentation {
                        map_id: self
                            .host
                            .state
                            .chapter_title
                            .clone()
                            .unwrap_or_else(|| "MAP".into()),
                        hide_flags: Vec::new(),
                        places,
                        selected: 0,
                    });
                    self.block = RuntimeBlock::MapSelect;
                    return Ok(());
                }
                VmYield::AaaDialogue { .. } => {
                    // Non-blocking floating bubble already pushed via `on_aaa_dialogue`; keep stepping.
                    continue;
                }
                VmYield::AaaChoice {
                    script_id,
                    insn_index,
                    options,
                    default_target,
                    targets,
                    mode,
                    flag,
                    voice_id,
                } => {
                    let timeout_secs = 12.0f32;
                    self.host.state.aaa_choice = Some(AaaChoicePresentation {
                        script_id,
                        insn_index,
                        options,
                        default_target,
                        targets,
                        mode,
                        flag,
                        voice_id,
                        selected: 0,
                        timeout_secs,
                        remaining_secs: timeout_secs,
                    });
                    self.block = RuntimeBlock::AaaChoice;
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
            RuntimeBlock::MapSelect => {
                let sel = self
                    .host
                    .state
                    .map_select
                    .as_ref()
                    .map(|m| m.selected)
                    .unwrap_or(0);
                self.select_map_place(sel)
            }
            RuntimeBlock::AaaChoice => {
                let (sel, has_opts) = self
                    .host
                    .state
                    .aaa_choice
                    .as_ref()
                    .map(|a| (a.selected, !a.options.is_empty()))
                    .unwrap_or((0, false));
                if has_opts {
                    self.resolve_aaa_choice(sel)
                } else {
                    self.resolve_aaa_timeout()
                }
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
        if let Some(var_expr) = self.host.active_gen3_route_ui_var.take() {
            // `OP 721` writes `0` for Yes (proceed) and `1` for No (cancel).
            let val = if option_index == 0 { 0 } else { 1 };
            if let Some((scope, var_id)) = SceneHost::parse_gen3_var_expr(&var_expr) {
                self.vm.set_var(scope, var_id, val);
            }
            self.host.state.choice = None;
            self.block = RuntimeBlock::Ready;
            return self.step_until_blocked(256);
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
            custom_header: None,
            dispatch: TopicMenuDispatch::ToradoraMp,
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

        // Dispatch according to active topic menu protocol (Toradora MP / Yakusoku S.O.S. / Tsuisou S.O.S. II)
        match menu.dispatch {
            TopicMenuDispatch::YakusokuSos { ref targets } => {
                if let Some((target_script, deltas)) = targets
                    .get(topic_idx)
                    .and_then(|grp| grp.get(option_idx).or_else(|| grp.first()))
                {
                    for (i, &d) in deltas.iter().enumerate() {
                        self.host.state.sos_state.mood[i] = self.host.state.sos_state.mood[i]
                            .saturating_add(i32::from(d))
                            .clamp(-100, 100);
                    }
                    let delta_sum: i32 = deltas.iter().map(|&d| i32::from(d)).sum();
                    self.host.state.sos_state.tension =
                        (self.host.state.sos_state.tension + delta_sum).clamp(0, 100);
                    if let Some(found) = self.host.find_script(target_script) {
                        let next_sid = found.script_id;
                        self.vm.start_script(&mut self.host, next_sid)?;
                    }
                }
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)?;
                return Ok(self.vm.state().pc);
            }
            TopicMenuDispatch::TsuisouSos2 { ref flat_indices } => {
                let flat_idx = flat_indices
                    .get(topic_idx)
                    .and_then(|grp| grp.get(option_idx).or_else(|| grp.first()))
                    .copied()
                    .unwrap_or(0);
                self.vm.choose(flat_idx)?;
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)?;
                return Ok(self.vm.state().pc);
            }
            TopicMenuDispatch::ToradoraMp => {}
        }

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
            let masks = match self
                .host
                .assets
                .resolve_hit_masks_for_character(&mut self.host.vfs, char_id)
            {
                Ok(masks) => masks,
                Err(err) => {
                    self.host.resolution_error(
                        Category::Portrait,
                        format!("Live2D hit mask {char_id}: {err}"),
                    );
                    return None;
                }
            };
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

    /// Resolves an active Gen 2.0c `OP 1005` or Gen 2.2 `OP 1003` Map Select prompt by picking visible destination index.
    pub fn select_map_place(&mut self, visible_index: usize) -> Result<()> {
        let selected = self
            .host
            .state
            .map_select
            .as_ref()
            .and_then(|m| m.places.get(visible_index))
            .cloned();
        if selected
            .as_ref()
            .is_some_and(|p| p.place_id.is_some() || p.target_script_id.is_some())
        {
            if let Some(pid) = self
                .vm
                .resolve_henneko_map_select(&mut self.host, visible_index)?
            {
                self.host.state.henneko.visited_map_places.insert(pid);
            }
        } else {
            let target_stem = selected.map(|p| p.script_stem);
            self.vm
                .resolve_map_select(&mut self.host, target_stem.as_deref())?;
        }
        self.host.state.map_select = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Gen 2.0c `OP 1010` Neighbor's Club `AAA` choice prompt by option index.
    pub fn resolve_aaa_choice(&mut self, option_index: usize) -> Result<()> {
        self.vm.choose(option_index)?;
        self.host.state.aaa_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Gen 2.0c `OP 1010` Neighbor's Club `AAA` choice prompt via timeout fallback.
    pub fn resolve_aaa_timeout(&mut self) -> Result<()> {
        self.vm.resolve_aaa_timeout()?;
        self.host.state.aaa_choice = None;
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
        } else if let Some(ref mut ms) = self.host.state.map_select {
            let total = ms.places.len();
            if total > 0 {
                let next = (ms.selected as isize + delta).rem_euclid(total as isize) as usize;
                ms.selected = next;
            }
        } else if let Some(ref mut aaa) = self.host.state.aaa_choice {
            let total = aaa.options.len();
            if total > 0 {
                let next = (aaa.selected as isize + delta).rem_euclid(total as isize) as usize;
                aaa.selected = next;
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

    /// Re-emits the voice audio cue associated with `backlog[entry_index]` (numeric or named).
    /// Returns `true` if the entry had a replayable voice cue.
    pub fn replay_backlog_voice(&mut self, entry_index: usize) -> bool {
        let Some(entry) = self.host.state.backlog.get(entry_index).cloned() else {
            return false;
        };
        if entry.voice_id >= 0 {
            self.host.state.audio_cues.push(AudioCue::PlayVoice {
                voice_id: entry.voice_id as u32,
                script_id: entry.script_id,
                insn_index: entry.insn_index,
                lip_sync: None,
            });
            true
        } else if let Some(name) = entry.voice_name {
            self.host.state.audio_cues.push(AudioCue::PlayNamedVoice {
                path: name,
                lip_sync: None,
            });
            true
        } else {
            false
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
        let (last_speaker, last_dialogue, dialogue_preview) = self
            .host
            .state
            .dialogue
            .as_ref()
            .map(|d| {
                (
                    d.speaker_name.clone(),
                    d.line.plain_text(),
                    build_dialogue_preview_clean(d.speaker_name.as_deref(), &d.line),
                )
            })
            .or_else(|| {
                self.host.state.backlog.back().map(|b| {
                    (
                        b.speaker.clone(),
                        b.line.plain_text(),
                        build_dialogue_preview_clean(b.speaker.as_deref(), &b.line),
                    )
                })
            })
            .unwrap_or((None, String::new(), String::new()));

        let scene_layers: BTreeMap<LayerSlot, i32> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .map(|(&k, v)| (k, v.image_id))
            .collect();
        let scene_layer_paths: BTreeMap<LayerSlot, String> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .filter_map(|(&k, v)| v.asset_path.clone().map(|p| (k, p)))
            .collect();
        let scene_layer_states: BTreeMap<LayerSlot, SavedLayerState> = self
            .host
            .state
            .layers
            .iter()
            .filter(|(_, v)| v.visible)
            .map(|(&k, v)| {
                (
                    k,
                    SavedLayerState {
                        image_id: v.image_id,
                        alpha: v.alpha,
                        scale: v.scale,
                        mode: v.mode,
                        asset_path: v.asset_path.clone(),
                    },
                )
            })
            .collect();
        let active_bgm_paths: [Option<String>; 2] = if matches!(
            self.host.generation,
            EngineGeneration::Gen1_0 | EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            self.host.state.active_bgm_label.clone()
        } else {
            [None, None]
        };
        let gen3_state = if self.host.generation == EngineGeneration::Gen3_0 {
            let g3 = &self.host.state.gen3;
            let save_panel = |p: &Gen3ChatPanelState| SavedGen3ChatPanelState {
                slot: p.slot,
                visible: p.visible,
                image_id: p.image_id,
                center_x_1280: p.center_x_1280,
                center_y_1280: p.center_y_1280,
                native_w: p.native_w,
                native_h: p.native_h,
                scale_pct: p.scale_pct,
                alpha: p.alpha,
                texture_path: p.texture_path.clone(),
            };
            Some(SavedGen3State {
                stage_name: g3.stage_name.clone(),
                stage_bundle_name: g3.stage_bundle_name.clone(),
                actors: g3
                    .actors
                    .values()
                    .map(|a| SavedGen3ActorState {
                        name: a.name.clone(),
                        visible: a.visible,
                        x_offset: a.x_offset,
                        yaw_rad: a.yaw_rad,
                        scale: a.scale,
                        motion_id: a.motion_id,
                        motion_name: a.motion_name.clone(),
                        idle_motion_name: a.idle_motion_name.clone(),
                        expression: a.expression.clone(),
                        bundle_name: a.bundle_name.clone(),
                        motion_bundle_name: a.motion_bundle_name.clone(),
                        costume_var: a.costume_var.clone(),
                        costume_labels: a.costume_labels.clone(),
                    })
                    .collect(),
                chat_mode: g3.chat_mode,
                chat_bg_slot: g3.chat_bg_slot.as_ref().map(save_panel),
                chat_portrait_slot: g3.chat_portrait_slot.as_ref().map(save_panel),
                camera_eye: g3.camera.eye,
                camera_target: g3.camera.target,
                camera_fov_y_deg: g3.camera.fov_y_deg,
                window_face_path: g3.window_face_path.clone(),
                slot_sprites: g3.slot_sprites.clone(),
                slot_speaker_names: g3.slot_speaker_names.clone(),
                bg_offset: g3.bg_offset,
                active_route_id: g3.active_route_id,
                unlocked_scenes: g3.unlocked_scenes.clone(),
            })
        } else {
            None
        };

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

        let dialogue_preview = if !dialogue_preview.is_empty() {
            dialogue_preview
        } else {
            build_dialogue_preview(last_speaker.as_deref(), &last_dialogue)
        };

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
            scene_layer_paths,
            scene_layer_states,
            active_bgm_paths,
            active_bgm_volumes: [0.8, 0.8],
            window_open: Some(self.host.state.window_open),
            window_alpha: Some(self.host.state.window_alpha),
            gen3_state,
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
            sos_state: if self.host.generation == EngineGeneration::Gen1_0 {
                Some(self.host.state.sos_state.clone())
            } else {
                None
            },
            sos2_state: if self.host.generation == EngineGeneration::Gen2_0b {
                Some(self.host.state.sos2_state.clone())
            } else {
                None
            },
            haganai_state: if self.host.generation == EngineGeneration::Gen2_0c {
                Some(self.host.state.haganai.clone())
            } else {
                None
            },
            ookami_state: if self.host.generation == EngineGeneration::Gen1_1b {
                Some(self.host.state.ookami.clone())
            } else {
                None
            },
            henneko_state: if self.host.generation == EngineGeneration::Gen2_2 {
                Some(self.host.state.henneko.clone())
            } else {
                None
            },
            anohana_state: if self.host.generation == EngineGeneration::CpkAno {
                Some(self.host.state.anohana.clone())
            } else {
                None
            },
            toaru_state: if self.host.generation == EngineGeneration::CpkSsb {
                Some(self.host.state.toaru.clone())
            } else {
                None
            },
        }
    }

    /// Restores a previously saved `SaveSnapshot`, reloading scripts, GIM textures, portraits, and BGM.
    pub fn restore_snapshot(&mut self, snap: SaveSnapshot) -> Result<()> {
        let active_bgm = snap.vm_state.active_bgm;
        self.vm.restore(&mut self.host, snap.vm_state)?;

        // Reset Gen 3.0 state first so restoring sprites/actors never inherits stale scene data.
        self.host.state.gen3 = Gen3SubsystemState::default();
        if let Some(ref g3_saved) = snap.gen3_state {
            self.host.state.gen3.chat_mode = g3_saved.chat_mode;
            self.host.state.gen3.slot_sprites = g3_saved.slot_sprites.clone();
            self.host.state.gen3.slot_speaker_names = g3_saved.slot_speaker_names.clone();
            self.host.state.gen3.bg_offset = g3_saved.bg_offset;
            self.host.state.gen3.active_route_id = g3_saved.active_route_id;
            self.host.state.gen3.unlocked_scenes = g3_saved.unlocked_scenes.clone();
            self.host.state.gen3.camera.eye = g3_saved.camera_eye;
            self.host.state.gen3.camera.target = g3_saved.camera_target;
            self.host.state.gen3.camera.fov_y_deg = if g3_saved.camera_fov_y_deg > 0.1 {
                g3_saved.camera_fov_y_deg
            } else {
                7.5
            };
            self.host.state.gen3.camera_start_eye = g3_saved.camera_eye;
            self.host.state.gen3.camera_target_eye = g3_saved.camera_eye;
            if let Some(ref stage_bundle_name) = g3_saved.stage_bundle_name {
                self.host.state.gen3.stage_name = g3_saved.stage_name.clone();
                self.host.state.gen3.stage_bundle_name = Some(stage_bundle_name.clone());
                self.host.state.gen3.stage_bundle = self
                    .host
                    .assets
                    .resolve_gen3_stage_bundle(&mut self.host.vfs, stage_bundle_name)
                    .ok()
                    .flatten();
            }
            for saved_actor in &g3_saved.actors {
                let bundle = saved_actor.bundle_name.as_deref().and_then(|bn| {
                    self.host
                        .assets
                        .resolve_gen3_phyre_bundle(&mut self.host.vfs, bn)
                        .ok()
                        .flatten()
                });
                let motion_bundle = saved_actor.motion_bundle_name.as_deref().and_then(|mb| {
                    self.host
                        .assets
                        .resolve_gen3_motion_bundle(&mut self.host.vfs, mb)
                        .ok()
                        .flatten()
                });
                let key = saved_actor.name.trim().to_ascii_lowercase();
                self.host.state.gen3.actors.insert(
                    key,
                    Gen3ActorState {
                        name: saved_actor.name.clone(),
                        visible: saved_actor.visible,
                        x_offset: saved_actor.x_offset,
                        yaw_rad: saved_actor.yaw_rad,
                        scale: saved_actor.scale,
                        motion_id: saved_actor.motion_id,
                        motion_name: saved_actor.motion_name.clone(),
                        motion_is_behave: false,
                        idle_motion_name: saved_actor.idle_motion_name.clone(),
                        motion_bundle_name: saved_actor.motion_bundle_name.clone(),
                        motion_bundle,
                        active_body_clip: None,
                        active_hair_clip: None,
                        clip_time_secs: 0.0,
                        prev_body_pose: None,
                        prev_hair_pose: None,
                        blend_elapsed_secs: 0.0,
                        blend_duration_secs: 0.0,
                        blend_ease: PhyreAnimEase::EaseInOut,
                        expression: saved_actor.expression.clone(),
                        face_clip_name: saved_actor.expression.clone(),
                        face_clip_time_secs: 0.0,
                        blink_timer_secs: 0.0,
                        costume_var: saved_actor.costume_var.clone(),
                        costume_labels: saved_actor.costume_labels.clone(),
                        bundle_name: saved_actor.bundle_name.clone(),
                        bundle,
                        accessories: Vec::new(),
                        fallback_sprite_slot: None,
                    },
                );
            }
            if let Some(ref bg_panel) = g3_saved.chat_bg_slot {
                if bg_panel.image_id >= 0 {
                    self.host.apply_gen3_chat_panel_image(
                        bg_panel.slot,
                        bg_panel.image_id,
                        "script_chat_bg",
                    );
                }
                if let Some(ref mut p) = self.host.state.gen3.chat_bg_slot {
                    p.visible = bg_panel.visible;
                    p.center_x_1280 = bg_panel.center_x_1280;
                    p.center_y_1280 = bg_panel.center_y_1280;
                    p.scale_pct = bg_panel.scale_pct;
                    p.alpha = bg_panel.alpha;
                }
            }
            if let Some(ref pr_panel) = g3_saved.chat_portrait_slot {
                if pr_panel.image_id >= 0 {
                    self.host.apply_gen3_chat_panel_image(
                        pr_panel.slot,
                        pr_panel.image_id,
                        "script_character",
                    );
                }
                if let Some(ref mut p) = self.host.state.gen3.chat_portrait_slot {
                    p.visible = pr_panel.visible;
                    p.center_x_1280 = pr_panel.center_x_1280;
                    p.center_y_1280 = pr_panel.center_y_1280;
                    p.scale_pct = pr_panel.scale_pct;
                    p.alpha = pr_panel.alpha;
                }
            }
            if let Some(ref wf_path) = g3_saved.window_face_path {
                if let Some(idx) = self
                    .host
                    .assets
                    .gen3_container_entry_index_by_path("script_window_face", wf_path)
                {
                    self.host.apply_gen3_window_face_for_sprite(idx);
                }
            }
        }

        let prev_layers = std::mem::take(&mut self.host.state.layers);
        if matches!(
            self.host.generation,
            EngineGeneration::CpkAno | EngineGeneration::CpkSsb
        ) {
            for (layer, &image_id) in &snap.scene_layers {
                let saved_meta = snap.scene_layer_states.get(layer);
                if let Some(prev) = prev_layers.get(layer) {
                    if prev.asset_path.is_some() {
                        let mut restored = prev.clone();
                        if let Some(meta) = saved_meta {
                            restored.alpha = meta.alpha;
                            restored.scale = meta.scale;
                            restored.mode = meta.mode;
                        }
                        self.host.state.layers.insert(*layer, restored);
                        continue;
                    }
                }
                if let Some(path) = saved_meta
                    .and_then(|m| m.asset_path.as_deref())
                    .or_else(|| snap.scene_layer_paths.get(layer).map(String::as_str))
                {
                    let res = if self.host.generation == EngineGeneration::CpkAno {
                        self.host
                            .assets
                            .resolve_ano_psp_tex(&mut self.host.vfs, path)
                    } else {
                        self.host.assets.resolve_toaru_gim(&mut self.host.vfs, path)
                    };
                    if let Ok(Some(asset)) = res {
                        let cmd = LayerImageCmd {
                            layer: *layer,
                            image_id,
                            alpha_from: (saved_meta.map_or(1.0, |m| m.alpha) * 255.0).round()
                                as i32,
                            alpha_to: (saved_meta.map_or(1.0, |m| m.alpha) * 255.0).round() as i32,
                            duration_ms: 0,
                            mode: saved_meta.map_or(0, |m| m.mode),
                            scale_pct: (saved_meta.map_or(1.0, |m| m.scale) * 100.0).round() as i32,
                        };
                        self.host
                            .state
                            .layers
                            .insert(*layer, VisualLayerState::from_cmd(&cmd, Some(asset)));
                    }
                }
            }
        } else {
            for (layer, image_id) in snap.scene_layers {
                let meta = snap.scene_layer_states.get(&layer);
                let alpha_u8 = (meta.map_or(1.0, |m| m.alpha) * 255.0).round() as i32;
                let scale_pct = (meta.map_or(1.0, |m| m.scale) * 100.0).round() as i32;
                let mode = meta.map_or(0, |m| m.mode);
                if self.host.generation == EngineGeneration::Gen1_0 {
                    if let Some(path) = meta
                        .and_then(|m| m.asset_path.as_deref())
                        .or_else(|| snap.scene_layer_paths.get(&layer).map(String::as_str))
                    {
                        if let Ok(Some(asset)) =
                            self.host.assets.resolve_loose_gim(&mut self.host.vfs, path)
                        {
                            let cmd = LayerImageCmd {
                                layer,
                                image_id,
                                alpha_from: alpha_u8,
                                alpha_to: alpha_u8,
                                duration_ms: 0,
                                mode,
                                scale_pct,
                            };
                            self.host
                                .state
                                .layers
                                .insert(layer, VisualLayerState::from_cmd(&cmd, Some(asset)));
                        }
                    }
                    continue;
                }
                let cmd = LayerImageCmd {
                    layer,
                    image_id,
                    alpha_from: alpha_u8,
                    alpha_to: alpha_u8,
                    duration_ms: 0,
                    mode,
                    scale_pct,
                };
                self.host.on_layer_image(&cmd);
            }
        }

        self.host.state.portraits.clear();
        self.host.state.portrait_tint = snap.portrait_tint;
        match self.host.generation {
            EngineGeneration::CpkAno => {
                let slots = snap
                    .anohana_state
                    .as_ref()
                    .map(|s| s.active_sprite_slots.clone())
                    .unwrap_or_default();
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    if let Some(name) = slots.get(&saved_p.slot) {
                        if !name.to_ascii_lowercase().ends_with(".gmo") {
                            let result = self.host.assets.resolve_ano_psp_portrait(
                                &mut self.host.vfs,
                                name,
                                self.host.tables.ano_uv_table.as_ref(),
                            );
                            if let Some(asset) = self.host.resolved(
                                Category::Portrait,
                                format_args!("Sprite {name} slot {}", saved_p.slot),
                                result,
                            ) {
                                p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                            }
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            EngineGeneration::CpkSsb => {
                let actors = snap
                    .toaru_state
                    .as_ref()
                    .map(|s| s.active_actors.clone())
                    .unwrap_or_default();
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    if let Some(name) = actors.get(&saved_p.slot) {
                        if !name.to_ascii_lowercase().ends_with(".lbd") {
                            let result =
                                self.host.assets.resolve_toaru_gim(&mut self.host.vfs, name);
                            if let Some(asset) = self.host.resolved(
                                Category::Portrait,
                                format_args!("Sprite {name} slot {}", saved_p.slot),
                                result,
                            ) {
                                p.set_asset(asset.path, asset.layers);
                            }
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            EngineGeneration::Gen3_0 => {
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    let sprite_idx = saved_p
                        .asset_path
                        .as_deref()
                        .and_then(|path| {
                            self.host
                                .assets
                                .gen3_container_entry_index_by_path("script_character", path)
                        })
                        .or_else(|| {
                            self.host
                                .state
                                .gen3
                                .slot_sprites
                                .get(&saved_p.slot)
                                .copied()
                        });
                    if let Some(idx) = sprite_idx {
                        if let Ok(Some(asset)) = self.host.assets.resolve_gen3_container_image(
                            &mut self.host.vfs,
                            "script_character",
                            idx,
                        ) {
                            p.set_asset(asset.path, asset.layers);
                        }
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
            _ => {
                for saved_p in &snap.portraits {
                    let mut p = StaticSpritePortrait::from_saved(saved_p);
                    let result = self
                        .host
                        .assets
                        .resolve_portrait_bundle(&mut self.host.vfs, saved_p.slot);
                    if let Some(asset) = self.host.resolved(
                        Category::Portrait,
                        format_args!("Portrait/BustUp slot {}", saved_p.slot),
                        result,
                    ) {
                        p.set_asset_with_layout(asset.path, asset.layers, asset.layout);
                    }
                    self.host.state.portraits.insert(saved_p.slot, p);
                }
            }
        }

        self.host.state.live2d_portraits.clear();
        if self.host.generation == EngineGeneration::CpkSsb {
            let actors = snap
                .toaru_state
                .as_ref()
                .map(|s| s.active_actors.clone())
                .unwrap_or_default();
            for saved_l2d in &snap.live2d_portraits {
                if let Some(name) = actors.get(&(saved_l2d.slot as u16)) {
                    if name.to_ascii_lowercase().ends_with(".lbd") {
                        self.host
                            .on_load_sprite_by_name(saved_l2d.slot as u16, name);
                    }
                }
            }
        } else {
            for saved_l2d in &snap.live2d_portraits {
                self.host.restore_live2d_actor(saved_l2d);
            }
        }

        self.host.state.motion_portrait = None;
        if let Some(ref saved_mp) = snap.motion_portrait {
            self.host.restore_motionportrait_actor(saved_mp);
        }

        self.host.state.reset_transient_overlays();
        self.host.reset_pending_flags();
        self.host.state.screen_overlay = ScreenOverlayState::default();
        self.host.state.scene_transition = SceneTransitionState::default();
        self.host.state.color_grading = ColorGradingState::default();
        self.host.sync_gen21_flashback_filter(0);
        self.host.state.camera = CameraState::default();
        self.host.state.chapter_title = snap.chapter_title;
        self.host.state.location_name = snap.location_name;
        self.host.state.location_bg_id = snap.location_bg_id;
        self.host.state.calendar_date = snap.calendar_date;
        self.host.state.map_pins = snap.map_pins;
        self.host.state.map_overlay_active = false;
        self.host.state.inventory = snap.inventory;
        self.host.state.document_popup = snap.document_popup;
        self.host.state.sos_state = snap.sos_state.unwrap_or_default();
        self.host.state.sos2_state = snap.sos2_state.unwrap_or_default();
        self.host.state.haganai = snap.haganai_state.unwrap_or_default();
        self.host.state.ookami = snap.ookami_state.unwrap_or_default();
        self.host.state.henneko = snap.henneko_state.unwrap_or_default();
        self.host.state.anohana = snap.anohana_state.unwrap_or_default();
        self.host.state.toaru = snap.toaru_state.unwrap_or_default();
        self.host.state.window_open = snap.window_open.unwrap_or(true);
        self.host.state.window_alpha =
            snap.window_alpha.unwrap_or(if self.host.state.window_open {
                1.0
            } else {
                0.0
            });
        self.host.state.window_target_alpha = self.host.state.window_alpha;
        self.host.state.sys_save_flags = [0, 1, 1];
        self.host.state.sys_transition_speed = 1.0;
        self.host.state.last_sys_transition = None;
        self.host.state.last_se_label = None;
        self.host.state.active_voice_label = None;
        self.auto_mode = false;
        self.skip_read_mode = false;
        self.ui_hidden = false;
        self.backlog_open = false;
        self.backlog_scroll = 0;
        self.external_voice_rms = 0.0;
        self.host.state.backlog = snap.backlog.into_iter().collect();
        self.play_time_secs = snap.play_time_secs as f64;

        // Re-emit active BGM playback cues
        self.host.state.audio_cues.push(AudioCue::StopVoice);
        for (ch, track) in active_bgm.iter().enumerate() {
            if let Some(tid) = track {
                let vol_pct = (snap.active_bgm_volumes[ch] * 100.0).round() as u32;
                self.host.on_play_bgm(ch as u8, *tid, vol_pct);
            } else if let Some(ref named_path) = snap.active_bgm_paths[ch] {
                if ch == 0 {
                    self.host.on_play_bgm_by_name(named_path, 0);
                }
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
                          src_uv: [f32; 4],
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
                let sv = src_uv[1] + v * (src_uv[3] - src_uv[1]);
                let src_y = ((sv * src_h as f32) as usize).min(src_h as usize - 1);
                for px in dx0..dx1 {
                    let vx = (px as f32 + 0.5) / sx_scale;
                    let u = ((vx - dest_virtual[0]) / dest_virtual[2]).clamp(0.0, 0.9999);
                    let su = src_uv[0] + u * (src_uv[2] - src_uv[0]);
                    let src_x = ((su * src_w as f32) as usize).min(src_w as usize - 1);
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

        let generation = self.host.generation();
        // 1. Background & Event CG layers
        for slot in background_layer_slots(generation) {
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
                            layer_source_uv(img),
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
            if let Some(composed) = portrait.composed_sprite() {
                blit_layer(
                    &mut fb,
                    composed.image.width,
                    composed.image.height,
                    &composed.image.rgba,
                    composed.src_uv,
                    composed.dest_rect,
                    [tint[0], tint[1], tint[2], portrait.alpha],
                );
            } else if let Some(ref layers) = portrait.layers {
                for part in portrait.render_parts() {
                    if let Some(img) = layers.get(part.layer_index) {
                        blit_layer(
                            &mut fb,
                            img.width,
                            img.height,
                            &img.rgba,
                            part.src_uv,
                            part.dest_rect,
                            [tint[0], tint[1], tint[2], portrait.alpha],
                        );
                    }
                }
            }
        }

        // 3. Foreground Cut-Ins / Effect overlays
        for slot in foreground_layer_slots(generation) {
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
                            layer_source_uv(img),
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

fn build_sos2_topic_presentation(
    groups: &[Sos2TopicGroup],
    sos2: &Sos2State,
) -> MpTopicPresentation {
    let mut slots = Vec::with_capacity(groups.len());
    let mut flat_indices = Vec::with_capacity(groups.len());
    let mut flat_cursor = 0usize;

    for (gi, g) in groups.iter().enumerate() {
        let mut opts = Vec::with_capacity(g.options.len());
        let mut idxs = Vec::with_capacity(g.options.len());
        for opt in &g.options {
            let label = if opt.label.trim().is_empty() {
                format!("Topic #{}", opt.topic_id)
            } else {
                opt.label.clone()
            };
            opts.push(TopicMenuOption {
                label,
                flag: opt.topic_id,
                emotion_targets: [opt.target_insn; 8],
            });
            idxs.push(flat_cursor);
            flat_cursor += 1;
        }
        if !opts.is_empty() {
            slots.push(MpTopicSlot {
                slot_id: g.group_id,
                title: if g.title.trim().is_empty() {
                    format!("S.O.S. II Group #{}", gi + 1)
                } else {
                    g.title.clone()
                },
                options: opts,
            });
            flat_indices.push(idxs);
        }
    }

    let phase_lbl = sos2.phase_id.as_deref().unwrap_or("A01");
    let header = format!(
        "S.O.S. II • Phase {phase_lbl} Day {} {:02}:{:02}",
        sos2.day, sos2.hour, sos2.minute
    );

    MpTopicPresentation {
        character_key: "sos2".into(),
        emotion_level: MpEmotionLevel::Joy1,
        emotion_state_index: 0,
        custom_header: Some(header),
        dispatch: TopicMenuDispatch::TsuisouSos2 { flat_indices },
        slots,
        selected_topic: 0,
        expanded_topic: None,
        selected_option: 0,
    }
}

fn clean_choice_label(opt: &ChoiceOption) -> String {
    opt.text.trim_start_matches('\t').trim().to_string()
}

/// Empirically verified speaker names for Gen 2.0c (*Boku wa Tomodachi ga Sukunai Portable*).
pub fn haganai_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        0 => Some("夜空"),
        1 => Some("星奈"),
        2 => Some("幸村"),
        3 => Some("理科"),
        4 => Some("小鳩"),
        5 => Some("マリア"),
        6 => Some("天馬"),
        7 => Some("小鷹"),
        _ => None,
    }
}

/// Verified speaker ID table (`1..=22, 24`) for `CpkSsb` (*Toaru Majutsu to Kagaku no Ensemble*).
pub fn toaru_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        1 => Some("上条当麻"),
        2 => Some("インデックス"),
        3 => Some("ステイル"),
        4 => Some("神裂火織"),
        5 => Some("土御門"),
        6 => Some("舞夏"),
        7 => Some("御坂美琴"),
        8 => Some("白井黒子"),
        9 => Some("佐天涙子"),
        10 => Some("初春飾利"),
        11 => Some("総監督"),
        12 => Some("ウレアパディ"),
        13 => Some("ひびき"),
        14 => Some("フレンダ"),
        15 => Some("マス"),
        16 => Some("パン"),
        17 => Some("御坂妹"),
        18 => Some("一方通行"),
        19 => Some("打ち止め"),
        20 => Some("小萌"),
        21 => Some("アレ"),
        22 => Some("ヘブン"),
        24 => Some("婚后光子"),
        _ => None,
    }
}

fn default_aaa_slot(slot: u32, character_id: u32) -> HaganaiAaaSlotBinding {
    HaganaiAaaSlotBinding {
        slot,
        character_id,
        visible: true,
        alpha: 1.0,
        pos_x: 0,
        pos_y: 0,
        scale_x: 1.0,
        scale_y: 1.0,
        idle_motion_id: None,
        expr_id: None,
    }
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

        // Typewriter & fade interpolation + VoicePack lip-sync (step in <=0.1s frames per dt clamp)
        for _ in 0..3 {
            rt.update(0.1).unwrap();
        }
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

        for _ in 0..3 {
            rt.update(0.1).unwrap();
        }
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
    fn oreimo_tsuzuku_maps_flashback_bg_cutin_cg_and_flashback_filter() {
        let unique = format!(
            "ogw_oreimo_gen21_layers_{}_{}",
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
        std::fs::write(
            root.join("PSP_GAME/USRDIR/bgm.awb"),
            build_synthetic_afs2(&[(0, b"HCA\0")], 32),
        )
        .unwrap();

        let mut env = Vec::new();
        env.extend_from_slice(&1u16.to_le_bytes());
        env.extend_from_slice(&[1u8, 0u8]);
        for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "NPJH50568",
            "NPJH50569",
            "NPJH50568",
            "Oreimo Tsuzuku Disc 1",
            "Save",
            "Detail",
        ] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&7u32.to_le_bytes());
        std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

        let layer = |img: i32| -> Vec<u8> {
            [img, 255, 255, 0, 0, 100]
                .into_iter()
                .flat_map(i32::to_le_bytes)
                .collect()
        };
        let msg = |text: &str| -> Vec<u8> {
            let mut m = vec![0u8];
            m.extend_from_slice(&(-1i16).to_le_bytes());
            m.extend_from_slice(&(-1i16).to_le_bytes());
            m.extend_from_slice(&utf16_prefixed(text));
            m
        };
        let msg1 = msg("回想シーン");
        let msg2 = msg("ＣＧ表示");
        let msg3 = msg("通常へ戻る");
        let obj_bytes = build_synthetic_obj(
            "2012/05/17 00:00:00",
            &[
                (204, &layer(0)), // BG_SET img=0 -> image_bg[0]
                (208, &layer(6)), // EVENT_CG_SET img=6 -> image_bg[6] + flashback filter
                (100, &msg1),
                (212, &layer(0)), // CUTIN_SET img=0 -> image_event[0]
                (100, &msg2),
                (208, &layer(-1)), // clear flashback
                (100, &msg3),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[]);

        let gim = build_synthetic_gim(16, 16);
        let mut archive = vec![0u8; 131072];
        let mut cursor = 2048usize;
        let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
            let off = cursor;
            archive[off..off + bytes.len()].copy_from_slice(bytes);
            cursor = (off + bytes.len() + 2047) & !2047;
            (off, bytes.len(), crc32_mpeg2(bytes))
        };
        let mut bg_meta = Vec::new();
        for _ in 0..7 {
            bg_meta.push(put(&gim));
        }
        let event_meta = put(&gim);
        let (obj_off, obj_len, obj_crc) = put(&obj_bytes);
        let (vp_off, vp_len, vp_crc) = put(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let bg_names = [
            "BG00A.gim",
            "BG00B.gim",
            "BG00C.gim",
            "BG00D.gim",
            "BG01A.gim",
            "BG01B.gim",
            "BG01C.gim",
        ];
        let mut sm = String::from("res.dat 0 131072 0 0 3 \r\n");
        sm.push_str("\timage_bg 2048 32768 0 0 7 \r\n");
        for (name, (off, len, crc)) in bg_names.iter().zip(bg_meta.iter()) {
            sm.push_str(&format!("\t\t{name} {off} {len} {crc} \r\n"));
        }
        sm.push_str("\timage_event 49152 16384 0 0 1 \r\n");
        sm.push_str(&format!(
            "\t\tCG001A.gim {} {} {} \r\n",
            event_meta.0, event_meta.1, event_meta.2
        ));
        sm.push_str("\tscript 65536 32768 0 0 1 \r\n");
        sm.push_str("\t\tAASTARTPOINT 65536 32768 0 0 1 \r\n");
        sm.push_str("\t\t\t000 65536 32768 0 0 2 \r\n");
        sm.push_str(&format!(
            "\t\t\t\t000scriptAASTARTPOINT.obj.gz {obj_off} {obj_len} {obj_crc} \r\n"
        ));
        sm.push_str(&format!(
            "\t\t\t\t001voicepack.gz {vp_off} {vp_len} {vp_crc} \r\n"
        ));
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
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

        let vfs = MountedVfs::open(&root).unwrap();
        assert_eq!(vfs.features().generation, EngineGeneration::Gen2_1);
        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        for _ in 0..5 {
            rt.update(0.1).unwrap();
        }

        // First dialogue: EVENT_CG_SET img=6 resolves image_bg/BG01C (not image_event/CG005A!),
        // counts as a background, and enables the sepia flashback filter.
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        let layers = &rt.state().layers;
        assert_eq!(
            layers[&LayerSlot::Background].asset_path.as_deref(),
            Some("res.dat/image_bg/BG00A.gim")
        );
        assert_eq!(
            layers[&LayerSlot::EventCg].asset_path.as_deref(),
            Some("res.dat/image_bg/BG01C.gim")
        );
        assert_eq!(
            rt.state().build_post_effect_state().filter_kind,
            ColorFilterKind::Flashback
        );
        assert_eq!(rt.state().stats.bg_resolved, 2);
        assert_eq!(rt.state().stats.cg_resolved, 0);
        let flashback_snap = rt.save_snapshot();

        // Advance: CUTIN_SET img=0 resolves image_event/CG001A, records CG unlock,
        // and the flashback filter stays active while EventCg is still present.
        rt.advance().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(
            rt.state().layers[&LayerSlot::CutIn].asset_path.as_deref(),
            Some("res.dat/image_event/CG001A.gim")
        );
        assert_eq!(rt.state().stats.cg_resolved, 1);
        assert!(rt.state().unlocked_cgs.contains("NPJH-50568:0"));
        assert_eq!(
            rt.state().build_post_effect_state().filter_kind,
            ColorFilterKind::Flashback
        );

        // Gallery full-screen CG resolution still indexes image_event directly on Gen 2.1.
        let gallery_cg = rt
            .host_mut()
            .resolve_event_cg_asset(0)
            .expect("gallery CG 0");
        assert_eq!(gallery_cg.path, "res.dat/image_event/CG001A.gim");

        // Advance: clearing EVENT_CG_SET removes the flashback filter.
        rt.update(0.25).unwrap();
        rt.advance().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert!(!rt.state().layers.contains_key(&LayerSlot::EventCg));
        assert_eq!(
            rt.state().build_post_effect_state().filter_kind,
            ColorFilterKind::None
        );

        // Restoring a mid-flashback snapshot re-derives the flashback filter after reset.
        rt.restore_snapshot(flashback_snap).unwrap();
        assert!(rt.state().layers.contains_key(&LayerSlot::EventCg));
        assert_eq!(
            rt.state().build_post_effect_state().filter_kind,
            ColorFilterKind::Flashback
        );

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

    fn build_synthetic_obj_v1_blob(body: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"OBJ\0");
        out.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    fn build_synthetic_yakusoku_voice_dat() -> Vec<u8> {
        // Minimal valid silent AHX frame (mono, 22050 Hz, 1152 samples)
        let mut ahx = vec![0u8; 0x24];
        ahx[0] = 0x80;
        ahx[1] = 0x00;
        ahx[2..4].copy_from_slice(&0x0020u16.to_be_bytes());
        ahx[4] = 0x11;
        ahx[7] = 1;
        ahx[8..12].copy_from_slice(&22050u32.to_be_bytes());
        ahx[12..16].copy_from_slice(&1152u32.to_be_bytes());
        ahx[18] = 6;
        ahx[19] = 0;
        ahx[0x1E..0x24].copy_from_slice(b"(c)CRI");
        ahx.extend_from_slice(&[0xFF, 0xF5, 0xE0, 0xC0]);
        ahx.extend_from_slice(&[0u8; 10]);
        ahx.extend_from_slice(&[0x80, 0x01, 0x00, 0x0C]);
        ahx.extend_from_slice(b"AHXE(c)CRI\0\0");

        let lip_samples: [i16; 4] = [0, 8000, 16000, 4000];
        let audio_offset = (8 + lip_samples.len() * 2) as u32;
        let file_size = audio_offset + ahx.len() as u32;
        let mut out = Vec::with_capacity(file_size as usize);
        out.extend_from_slice(&file_size.to_le_bytes());
        out.extend_from_slice(&audio_offset.to_le_bytes());
        for s in lip_samples {
            out.extend_from_slice(&s.to_le_bytes());
        }
        out.extend_from_slice(&ahx);
        out
    }

    #[test]
    fn drives_gen10_yakusoku_loose_assets_sos_btd_mp_v1_and_translations() {
        let unique = format!(
            "ogw_gen10_yakusoku_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));

        let usr = root.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(usr.join("data/script")).unwrap();
        std::fs::create_dir_all(usr.join("data/bg")).unwrap();
        std::fs::create_dir_all(usr.join("data/mp")).unwrap();
        std::fs::create_dir_all(usr.join("data/map")).unwrap();
        std::fs::create_dir_all(usr.join("data/mp_haruhi/haruhi0101")).unwrap();
        std::fs::create_dir_all(usr.join("sound/bgm")).unwrap();
        std::fs::create_dir_all(usr.join("sound/voice")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00124|0000000000000000|0001|G             |",
        )
        .unwrap();

        // Loose GIMs (BG + CG + MP v1 face/hair) & grayscale TGA depth maps + ITOM .mpb
        let bg_gim = build_synthetic_gim(16, 16);
        let cg_gim = build_synthetic_gim(16, 16);
        std::fs::write(usr.join("data/bg/bg001.gim"), &bg_gim).unwrap();
        std::fs::write(usr.join("data/bg/cg001.gim"), &cg_gim).unwrap();
        let mpb = ogw_motionportrait::build_synthetic_itom();
        let tga = ogw_gfx::build_synthetic_grayscale_tga(16, 16, &vec![128u8; 256]);
        std::fs::write(usr.join("data/mp_haruhi/haruhi0101/haruhi0101.mpb"), &mpb).unwrap();
        std::fs::write(usr.join("data/mp_haruhi/haruhi0101/facez.tga"), &tga).unwrap();
        std::fs::write(usr.join("data/mp_haruhi/haruhi0101/hairz.tga"), &tga).unwrap();
        std::fs::write(usr.join("data/mp_haruhi/haruhi0101/face.gim"), &bg_gim).unwrap();
        std::fs::write(usr.join("data/mp_haruhi/haruhi0101/hair.gim"), &bg_gim).unwrap();

        // Loose ADX BGM + Yakusoku voice .dat (60 Hz lip-sync + AHX)
        let bgm_adx = ogw_audio::build_synthetic_adx(&[0i16; 64], 1, 22050, None, 0);
        std::fs::write(usr.join("sound/bgm/bgm01.adx"), &bgm_adx).unwrap();
        let voice_dat = build_synthetic_yakusoku_voice_dat();
        std::fs::write(usr.join("sound/voice/v_001.dat"), &voice_dat).unwrap();

        // S.O.S. BTD table (`data/mp/0000ess0.btd`) pointing choice 0 -> `s_har0101.dat`
        let mut btd = vec![0u8; 12 + 244 + 12];
        btd[0..4].copy_from_slice(b"BTD\0");
        btd[4..8].copy_from_slice(&1u32.to_le_bytes());
        let goff = 12;
        btd[goff..goff + 6].copy_from_slice(b"AskSOS");
        btd[goff + 50..goff + 54].copy_from_slice(&[3, 1, 0, 2]);
        btd[goff + 54..goff + 67].copy_from_slice(b"s_har0101.dat");
        btd[goff + 212..goff + 219].copy_from_slice(b"Culture");
        std::fs::write(usr.join("data/mp/0000ess0.btd"), &btd).unwrap();

        // School Festival map table (`data/map/map01.bin`)
        std::fs::write(
            usr.join("data/map/map01.bin"),
            b"\x01\x00\x0e\x00s_har0101.dat",
        )
        .unwrap();

        // Entry script `s_0000ess0.dat`:
        // 0x36 BG_SHOW "bg001" | 0x5e BGM_CMD sub=0 "bgm01" | 0x03 PLAY_VOICE "v_001"
        // 0x6a MP_MOOD_DELTA (+2,+1,0,0) | 0x6b MP_TENSION_SET (65) | 0x66 MP_EXPR (0)
        // 0x21 LOAD_MAP "map01" | 0x20 SOS_TALK mode=1 | 0x00 END
        let push_len_str = |buf: &mut Vec<u8>, s: &[u8]| {
            buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
            buf.extend_from_slice(s);
        };
        let mut s0 = Vec::new();
        s0.extend_from_slice(&[0x36, 0x02]); // BG_SHOW sub=2 + 5 trailing bytes
        push_len_str(&mut s0, b"bg001");
        s0.extend_from_slice(&[0u8; 5]);
        s0.extend_from_slice(&[0x5e, 0x00]); // BGM_CMD sub=0 + string + 4 bytes
        push_len_str(&mut s0, b"bgm01");
        s0.extend_from_slice(&[0u8; 4]);
        s0.push(0x03); // PLAY_VOICE
        push_len_str(&mut s0, b"v_001");
        s0.extend_from_slice(&[0x6a, 2, 0]); // MP_MOOD_DELTA (2 bytes)
        s0.extend_from_slice(&[0x6b, 65, 0, 0]); // MP_TENSION_SET (3 bytes)
        s0.extend_from_slice(&[0x66, 0, 0, 0, 0]); // MP_EXPR sub=0 (3 bytes)
        s0.push(0x21); // LOAD_MAP
        push_len_str(&mut s0, b"map01");
        s0.extend_from_slice(&[0x20, 0x01, 0x00]); // SOS_TALK mode=1 -> loads `0000ess0.btd`
        s0.push(0x00);
        std::fs::write(
            usr.join("data/script/s_0000ess0.dat"),
            build_synthetic_obj_v1_blob(&s0),
        )
        .unwrap();

        // Target script `s_har0101.dat`:
        // 0x3d TEXTBOX_SPEAKER sub=0 speaker=2 (Haruhi) | 0x01 PRINT_TEXT "テスト" | 0x7c ENDING_UNLOCK(1) | 0x00 END
        let mut s1 = Vec::new();
        s1.extend_from_slice(&[0x3d, 0x00, 0x02, 0x00, 0x00, 0x00]);
        s1.push(0x01);
        push_len_str(&mut s1, &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]); // Shift-JIS "テスト"
        s1.extend_from_slice(&[0x7c, 0x01, 0x00]);
        s1.push(0x00);
        std::fs::write(
            usr.join("data/script/s_har0101.dat"),
            build_synthetic_obj_v1_blob(&s1),
        )
        .unwrap();

        // Loose-file JSON translation override for `s_har0101`
        let tr_dir = ovr_dir.join("ULJS-00124/translations");
        std::fs::create_dir_all(&tr_dir).unwrap();
        let tr_json = r#"{
            "1": "SOS Brigade Test!"
        }"#;
        std::fs::write(tr_dir.join("s_har0101.json"), tr_json).unwrap();

        // Mount with override dir & verify auto-detection
        let vfs = MountedVfs::open(&root)
            .unwrap()
            .with_override_dir(ovr_dir.clone());
        assert_eq!(vfs.features().generation, EngineGeneration::Gen1_0);
        assert!(vfs.features().is_loose_filesystem);
        assert!(vfs.features().has_mpb_v1);
        assert_eq!(
            vfs.features().audio_middleware,
            ogw_vfs::AudioMiddleware::CriLooseAdxAhx
        );
        assert_eq!(
            vfs.features().portrait_backend,
            ogw_vfs::PortraitBackend::MotionPortraitV1
        );
        let known = crate::profile::lookup_known_game("ULJS-00124").unwrap();
        assert_eq!(known.expected_generation, EngineGeneration::Gen1_0);

        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        rt.set_verify_audio_headers(true);
        rt.update(0.05).unwrap();
        // Second frame ticks the loaded MotionPortrait v1 actor and evaluates its meshes
        rt.update(0.05).unwrap();

        // Stopped at S.O.S. `.btd` topic menu with live MotionPortrait v1 actor + map pins + BG + audio headers!
        assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
        assert_eq!(rt.state().stats.bg_resolved, 1);
        assert_eq!(rt.state().stats.bgm_headers_ok, 1);
        assert_eq!(rt.state().stats.voice_headers_ok, 1);
        assert_eq!(rt.state().stats.voicepack_entries_synced, 1);
        assert_eq!(rt.state().stats.mp_models_loaded, 1);
        assert!(rt.state().sos_state.active);
        assert_eq!(rt.state().sos_state.tension, 65);
        assert_eq!(rt.state().sos_state.mood[0], 2);
        assert_eq!(rt.state().map_pins.len(), 1);
        assert!(rt.state().motion_portrait.is_some());
        assert!(rt.state().stats.mp_meshes_evaluated > 0);

        // SaveManager snapshot round-trip + restore preserves `sos_state` & reloads Gen 1.0 MP v1 rig!
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        assert!(snap.sos_state.is_some());
        assert!(snap.motion_portrait.is_some());
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded, snap);

        // Choose S.O.S. topic `(0, 0)` -> adds mood weights `[3,1,0,2]` and jumps to `s_har0101.dat`
        rt.expand_mp_topic(0);
        let _ = rt.choose_mp_topic_option(0, 0).unwrap();
        assert_eq!(rt.state().sos_state.mood[0], 5); // 2 + 3
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert_eq!(rt.state().stats.translation_overrides_applied, 1);
        let dlg_text = rt.state().dialogue.as_ref().unwrap().line.plain_text();
        assert!(
            dlg_text.contains("SOS Brigade Test!"),
            "expected translated dialogue, got: {dlg_text:?}"
        );

        // Advance to finish `s_har0101.dat` (triggers 0x7c ENDING_UNLOCK)
        rt.advance().unwrap();
        if *rt.block() == RuntimeBlock::Dialogue {
            rt.advance().unwrap();
        }
        assert!(rt.state().cleared_endings.contains("ULJS-00124:END_001"));

        // Verify FlowchartGraph & GalleryCatalog on Gen 1.0
        let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
        assert_eq!(flowchart.nodes.len(), 2);
        let gallery = rt.host_mut().build_gallery_catalog();
        assert_eq!(gallery.cg_groups.len(), 1);
        assert_eq!(gallery.bgm_tracks.len(), 1);

        // Verify restore_snapshot reloads Gen 1.0 MP v1 actor and loose BG path cleanly
        assert!(!loaded.scene_layer_paths.is_empty());
        rt.restore_snapshot(loaded).unwrap();
        assert_eq!(rt.state().sos_state.tension, 65);
        assert!(rt.state().motion_portrait.is_some());
        assert!(rt.state().stats.resolution_errors.is_empty());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&ovr_dir);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn drives_gen20b_tsuisou_res_dat_funi_sos2_and_phase_jump_flowchart() {
        let unique = format!(
            "ogw_gen20b_tsuisou_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));

        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00371|0000000000000000|0001|G             |",
        )
        .unwrap();
        let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

        // Synthetic `.funi` 3D Union archive with FSKL + FMDL + FMOT + GIM + 0-byte external ref GIM
        let fskl = ogw_motionportrait::build_synthetic_fskl();
        let fmdl = ogw_motionportrait::build_synthetic_fmdl("tex0", "Face");
        let fmot = ogw_motionportrait::build_synthetic_fmot("Face", 4);
        let gim = build_synthetic_gim(16, 16);
        let funi_bytes = ogw_motionportrait::build_synthetic_funi(&[
            (
                ogw_motionportrait::FuniEntryKind::Fskl,
                "MG_HARU.fskl",
                &fskl,
            ),
            (ogw_motionportrait::FuniEntryKind::Fmdl, "body.fmdl", &fmdl),
            (ogw_motionportrait::FuniEntryKind::Fmot, "idle.fmot", &fmot),
            (ogw_motionportrait::FuniEntryKind::Gim, "tex0", &gim),
            // 0-byte external placeholder (must be skipped cleanly, just like retail `03.funi`)
            (
                ogw_motionportrait::FuniEntryKind::Gim,
                "shared_ext_ref",
                &[],
            ),
        ]);

        // Synthetic Gen 2.0b RES.DAT CSV tables (Shift-JIS, matching exact retail schemas)
        let (charas_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("ハルヒ,sg_name000\r\n");
        let (items_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("0,腕章,select0,get0,list0\r\n");
        let (mails_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
            "朝比奈みくる,キョン,北高,1日目,10:30,みくるからの連絡,\"部室に来てください\"\r\n",
        );
        let (pamphlet_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("1030,A01_07AA0,北高文化祭\r\n");
        let (stamps_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("0,1,120,80,32,7\r\n");

        // Debug script #0 (`A00_00AA0`): just returns
        let debug_obj = build_synthetic_obj("2011/03/28 00:00:00", &[(705, &[0; 4])]);

        // Story script #1 (`A01_07AA0`):
        // [0] OP 1100 bookmark #5
        // [1] OP 1300 sub=0 item #0 (団長腕章)
        // [2] OP 1400 day=1 hour=10 min=30 + "Union_MAP01"
        // [3] OP 1706 sub=0 actor="MG_HARU" (loads `.funi` 3D Union rig)
        // [4] OP 1600 sub=0 mail #0 (Mikuru Hint Mail -> DocumentPopup)
        // [5] OP 1700 S.O.S. II topic menu -> option 0 jumps to [6]
        // [6] OP 100 Dialogue ("追想テスト")
        // [7] OP 1800 chapter banner
        // [8] OP 2200 ending #3
        // [9] OP 705 RETURN
        let op1100 = 5i32.to_le_bytes().to_vec();
        let mut op1300 = Vec::new();
        op1300.extend_from_slice(&0u16.to_le_bytes()); // subcmd 0 = acquire item
        op1300.extend_from_slice(&0u16.to_le_bytes());
        op1300.extend_from_slice(&0i32.to_le_bytes()); // item_id 0

        let mut op1400 = Vec::new();
        op1400.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0 = day/clock
        let packed_time = (1u32 << 24) | (1030u32 << 8); // Day 1 10:30
        op1400.extend_from_slice(&packed_time.to_le_bytes());

        let mut op1706 = Vec::new();
        op1706.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0
        op1706.extend_from_slice(&utf16_prefixed("MG_HARU"));
        op1706.extend_from_slice(&0.0f32.to_le_bytes());
        op1706.extend_from_slice(&0.0f32.to_le_bytes());
        op1706.extend_from_slice(&0.0f32.to_le_bytes());

        let mut op1600 = Vec::new();
        op1600.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0
        op1600.extend_from_slice(&0u32.to_le_bytes()); // mail_id 0

        let mut op1700 = Vec::new();
        op1700.extend_from_slice(&1u32.to_le_bytes()); // 1 group
        op1700.extend_from_slice(&utf16_prefixed("話題グループ")); // group title
        op1700.extend_from_slice(&0u32.to_le_bytes()); // group_id
        op1700.extend_from_slice(&1u32.to_le_bytes()); // 1 option
        op1700.extend_from_slice(&utf16_prefixed("元の話題")); // option label
        op1700.extend_from_slice(&6u32.to_le_bytes()); // target_insn = 6
        op1700.extend_from_slice(&10u32.to_le_bytes()); // topic_id

        let mut op100 = Vec::new();
        op100.extend_from_slice(&(-1i16).to_le_bytes()); // voice_id (Gen 2.0b uses 4-byte header)
        op100.extend_from_slice(&0i16.to_le_bytes()); // speaker_id 0 -> ハルヒ from Charactersname.csv
        op100.extend_from_slice(&utf16_prefixed("追想テスト"));

        let mut op1800 = Vec::new();
        op1800.extend_from_slice(&1u32.to_le_bytes()); // banner id
        op1800.extend_from_slice(&utf16_prefixed("Phase 1 Start"));
        let op2200 = 3i32.to_le_bytes().to_vec();

        let story_obj = build_synthetic_obj(
            "2011/03/28 00:00:00",
            &[
                (1100, &op1100),
                (1300, &op1300),
                (1400, &op1400),
                (1706, &op1706),
                (1600, &op1600),
                (1700, &op1700),
                (100, &op100),
                (1800, &op1800),
                (2200, &op2200),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[]);

        let mut archive = vec![0u8; 65536];
        let mut cursor = 2048usize;
        let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
            let off = cursor;
            archive[off..off + bytes.len()].copy_from_slice(bytes);
            cursor = (off + bytes.len() + 2047) & !2047;
            (off, bytes.len(), crc32_mpeg2(bytes))
        };
        let (off_funi, len_funi, crc_funi) = put(&funi_bytes);
        let (off_ch, len_ch, crc_ch) = put(charas_sjis.as_ref());
        let (off_it, len_it, crc_it) = put(items_sjis.as_ref());
        let (off_ml, len_ml, crc_ml) = put(mails_sjis.as_ref());
        let (off_pm, len_pm, crc_pm) = put(pamphlet_sjis.as_ref());
        let (off_st, len_st, crc_st) = put(stamps_sjis.as_ref());
        let (off_s0, len_s0, crc_s0) = put(&debug_obj);
        let (off_s1, len_s1, crc_s1) = put(&story_obj);
        let (off_vp, len_vp, crc_vp) = put(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "res.dat 0 65536 0 0 3 \r\n\
             \tunion 2048 16384 0 0 1 \r\n\
             \t\tMG_HARU.funi {off_funi} {len_funi} {crc_funi} \r\n\
             \ttext 16384 16384 0 0 5 \r\n\
             \t\tCharactersname.csv {off_ch} {len_ch} {crc_ch} \r\n\
             \t\titemlist.dat 16384 4096 0 0 1 \r\n\
             \t\t\titemlist.csv {off_it} {len_it} {crc_it} \r\n\
             \t\thintmail.csv {off_ml} {len_ml} {crc_ml} \r\n\
             \t\tpamphlet.dat 16384 4096 0 0 1 \r\n\
             \t\t\tA1.csv {off_pm} {len_pm} {crc_pm} \r\n\
             \t\tstamp.dat 16384 4096 0 0 1 \r\n\
             \t\t\tstamp.csv {off_st} {len_st} {crc_st} \r\n\
             \tscript 32768 32768 0 0 2 \r\n\
             \t\tA00_00AA0 32768 8192 0 0 2 \r\n\
             \t\t\t000scriptA00_00AA0.obj.gz {off_s0} {len_s0} {crc_s0} \r\n\
             \t\t\t001voicepack.gz {off_vp} {len_vp} {crc_vp} \r\n\
             \t\tA01_07AA0 40960 16384 0 0 2 \r\n\
             \t\t\t000scriptA01_07AA0.obj.gz {off_s1} {len_s1} {crc_s1} \r\n\
             \t\t\t001voicepack.gz {off_vp} {len_vp} {crc_vp} \r\n"
        );
        let text_gpda =
            build_synthetic_gpda(&[("scriptname.txt  ", b"A00_00AA0.txt\r\nA01_07AA0.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&2u32.to_le_bytes());
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&10u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&6u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp ", &z1), ("zz2.tmp ", &z2), ("zz3.tmp ", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap.dat ", sm_text.as_bytes()),
            ("text.dat    ", &text_gpda),
            ("script.dat  ", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        // Loose-file JSON translation override for `A01_07AA0` (both dialogue + Sos2TopicMenu!)
        let tr_dir = ovr_dir.join("ULJS-00371/translations");
        std::fs::create_dir_all(&tr_dir).unwrap();
        let tr_json = r#"{
            "5": ["Translated SOS II Topic"],
            "6": "Tsuisou Reminiscence!"
        }"#;
        std::fs::write(tr_dir.join("A01_07AA0.json"), tr_json).unwrap();

        // Mount & verify Gen 2.0b auto-detection + RES.DAT CSV tables
        let vfs = MountedVfs::open(&root)
            .unwrap()
            .with_override_dir(ovr_dir.clone());
        assert_eq!(vfs.features().generation, EngineGeneration::Gen2_0b);
        assert!(vfs.features().has_funi_union);
        assert_eq!(
            vfs.features().audio_middleware,
            ogw_vfs::AudioMiddleware::CriAwbHca
        );
        assert_eq!(
            vfs.features().portrait_backend,
            ogw_vfs::PortraitBackend::MotionPortraitUnion
        );
        let known = crate::profile::lookup_known_game("ULJS-00371").unwrap();
        assert_eq!(known.expected_generation, EngineGeneration::Gen2_0b);

        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        rt.set_verify_audio_headers(true);
        assert_eq!(rt.host().entry_script_id(), 1);
        assert_eq!(rt.host().tables().hint_mails.len(), 1);
        assert_eq!(rt.host().tables().pamphlet_phases.len(), 1);
        assert_eq!(rt.host().tables().stamps.len(), 1);

        // Step 1: executes OP 1100, 1300, 1400, 1706, and pauses on OP 1600 Mikuru Hint Mail popup!
        rt.update(0.05).unwrap();
        // Second frame ticks the loaded `.funi` 3D Union rig and evaluates its skinned meshes
        rt.update(0.05).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
        assert!(rt
            .state()
            .sos2_state
            .bookmarks
            .contains(&"PHASE_BM_005".to_string()));
        assert_eq!(rt.state().inventory.len(), 1);
        assert_eq!(rt.state().inventory[0].name, "腕章");
        assert_eq!(rt.state().sos2_state.hour, 10);
        assert_eq!(rt.state().sos2_state.minute, 30);
        assert_eq!(rt.state().stats.mp_models_loaded, 1);
        assert!(rt.state().stats.mp_meshes_evaluated > 0);
        let mail = rt.state().document_popup.as_ref().unwrap();
        assert_eq!(mail.title.as_deref(), Some("みくるからの連絡"));

        // SaveManager snapshot round-trip + restore preserves `sos2_state` & reloads `.funi` 3D rig
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        assert!(snap.sos2_state.is_some());
        assert!(snap.motion_portrait.is_some());
        mgr.save_slot(0, &snap).unwrap();
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded, snap);

        // Advance past Mikuru Hint Mail -> stops at OP 1700 S.O.S. II Topic Menu (with translated label!)
        rt.advance().unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
        assert_eq!(rt.state().stats.translation_overrides_applied, 2);
        let menu = rt.state().mp_topic_menu.as_ref().unwrap();
        assert_eq!(menu.slots[0].options[0].label, "Translated SOS II Topic");

        // Choose topic `(0, 0)` -> jumps to [6] translated dialogue with Charactersname.csv speaker!
        rt.expand_mp_topic(0);
        let _ = rt.choose_mp_topic_option(0, 0).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        let dlg = rt.state().dialogue.as_ref().unwrap();
        assert_eq!(dlg.insn_index, 6);
        assert_eq!(dlg.speaker_name.as_deref(), Some("ハルヒ"));
        assert!(dlg.line.plain_text().contains("Tsuisou Reminiscence!"));

        // Advance past dialogue -> executes OP 1800 banner + OP 2200 ending unlock + OP 705 RETURN
        rt.advance().unwrap();
        if *rt.block() == RuntimeBlock::Dialogue {
            rt.advance().unwrap();
        }
        assert_eq!(*rt.block(), RuntimeBlock::Halted);
        assert!(rt
            .state()
            .cleared_endings
            .contains("ULJS-00371:SOS2_END_003"));

        // Verify Timeline / Phase-Jump FlowchartGraph skips `A00_00AA0` debug script
        let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
        assert_eq!(flowchart.nodes.len(), 1);
        assert_eq!(flowchart.nodes[0].script_stem, "A01_07AA0");

        // Verify restore_snapshot reloads `.funi` 3D Union rig cleanly
        rt.restore_snapshot(loaded).unwrap();
        assert_eq!(rt.state().sos2_state.hour, 10);
        assert!(rt.state().motion_portrait.is_some());
        assert!(rt.state().stats.resolution_errors.is_empty());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&ovr_dir);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    fn push_u16_str(buf: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            buf.extend_from_slice(&u.to_le_bytes());
        }
    }

    fn build_synthetic_haganai_flowmap_dat() -> Vec<u8> {
        let mut out = Vec::new();
        for w in [1u32, 1, 1] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        push_u16_str(&mut out, "header");
        for w in [1u32, 1] {
            out.extend_from_slice(&w.to_le_bytes());
        }
        push_u16_str(&mut out, "header");
        out.extend_from_slice(&2u32.to_le_bytes()); // 2 nodes

        // Node 0: Start
        out.push(1); // kind
        out.push(24); // grid_y
        out.extend_from_slice(&1u16.to_be_bytes()); // grid_x
        out.push(0); // flag
        out.extend_from_slice(&1u16.to_le_bytes()); // 1 CG id
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // 1 keyword id
        out.extend_from_slice(&9u16.to_le_bytes());
        push_u16_str(&mut out, "プロローグ");
        push_u16_str(&mut out, "南の島で");
        push_u16_str(&mut out, "");
        push_u16_str(&mut out, "");
        push_u16_str(&mut out, "");
        push_u16_str(&mut out, "共通ルート");

        // Node 1: Ending
        out.push(4); // kind = ending
        out.push(13); // grid_y
        out.extend_from_slice(&2u16.to_be_bytes()); // grid_x
        out.push(0);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        push_u16_str(&mut out, "夜空ルートED");
        push_u16_str(&mut out, "エンディング");
        push_u16_str(&mut out, "選択肢A");
        push_u16_str(&mut out, "");
        push_u16_str(&mut out, "");
        push_u16_str(&mut out, "夜空ルート");

        // 1 edge: 0 -> 1
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out
    }

    #[test]
    fn haganai_gen20c_full_subsystem_live2d_flowmap_gallery_translation_and_save_roundtrip() {
        let unique = format!(
            "ogw_haganai_full_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
        let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
        let sys_dir = root.join("PSP_GAME/SYSDIR");
        let usr_dir = root.join("PSP_GAME/USRDIR");
        let ins_dir = root.join("PSP_GAME/INSDIR");
        std::fs::create_dir_all(&sys_dir).unwrap();
        std::fs::create_dir_all(&usr_dir).unwrap();
        std::fs::create_dir_all(&ins_dir).unwrap();
        std::fs::create_dir_all(ovr_dir.join("ULJS-00459/translations")).unwrap();

        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00459|0000000000000000|0001|G",
        )
        .unwrap();
        std::fs::write(sys_dir.join("EBOOT.BIN"), b"\x7fELF").unwrap();

        // Minimal synthetic Live2D .moc v9 & .gim
        let moc_bytes = ogw_live2d::build_synthetic_moc(1280, 1380, ogw_live2d::BlendMode::Alpha);
        let gim_bytes = build_synthetic_gim(4, 4);

        // Script 0: `_0000Index` (developer jump menu — must be skipped!)
        let s0_raw = build_synthetic_obj("2012/01/12", &[(705, &[0u8; 4])]);

        // Script 1: `_0011ess0` (real entry!)
        //   [0] OP 1800 flowmap node 0
        //   [1] OP 1004 keyword 9 (ビーチバレー)
        //   [2] OP 1900 mode (1, 2)
        //   [3] OP 1901 tomo rank check -> L[997]
        //   [4] OP 227  bg preload (14, 15)
        //   [5] OP 226  dual bg effect (0, 3, 2, 14, 15)
        //   [6] OP 229  layer fx 229 (245, 400)
        //   [7] OP 1500 sub=2 load model 0 into slot 0
        //   [8] OP 1500 sub=3 visible slot 0 = 1
        //   [9] OP 1500 sub=7 slot 0 char_id = 1 (星奈)
        //  [10] OP 1500 sub=19 special_state slot 0 = 1
        //  [11] OP 1500 sub=22 layer_flag slot 0 = 2
        //  [12] OP 1500 sub=24 tint_u8 all slots (-1) -> (128, 192, 255, 0)
        //  [13] OP 100  dialogue with ≪RUBY≫ markup & speaker_id=1 (星奈)
        //  [14] OP 1005 map select "0", hide [0]
        //  [15] OP 705  return
        let l2d_load: Vec<u8> = [2i32, 1, 0, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let l2d_vis: Vec<u8> = [3i32, 0, 1, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let l2d_char: Vec<u8> = [7i32, 0, 1, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let l2d_spec: Vec<u8> = [19i32, 0, 1]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let l2d_lflag: Vec<u8> = [22i32, 0, 2, 0, 0, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();
        let l2d_tint_all: Vec<u8> = [24i32, -1, 128, 192, 255, 0]
            .into_iter()
            .flat_map(i32::to_le_bytes)
            .collect();

        let mut op100_msg = vec![0u8];
        op100_msg.extend_from_slice(&(-1i16).to_le_bytes());
        op100_msg.extend_from_slice(&1i16.to_le_bytes()); // 星奈
        push_u16_str(
            &mut op100_msg,
            "≪RUBY≫隣人部≪RT COLOR=#FFFFFF≫りんじんぶ≪/RUBY≫よ！",
        );

        let mut op1005 = Vec::new();
        push_u16_str(&mut op1005, "0");
        op1005.extend_from_slice(&1u32.to_le_bytes());
        op1005.extend_from_slice(&0u32.to_le_bytes()); // hide index 0

        let s1_raw = build_synthetic_obj(
            "2012/01/12",
            &[
                (1800, &[0u8; 8]),
                (1004, &[9, 0, 0, 0, 0, 0, 0, 0]),
                (1900, &[1, 0, 0, 0, 2, 0, 0, 0]),
                (1901, &[0u8; 8]),
                (
                    227,
                    &[14i32, 15]
                        .into_iter()
                        .flat_map(i32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
                (
                    226,
                    &[0i32, 3, 2, 14, 15, 0]
                        .into_iter()
                        .flat_map(i32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
                (
                    229,
                    &[245i32, 400, 0, 0, 0, 0]
                        .into_iter()
                        .flat_map(i32::to_le_bytes)
                        .collect::<Vec<_>>(),
                ),
                (1500, &l2d_load),
                (1500, &l2d_vis),
                (1500, &l2d_char),
                (1500, &l2d_spec),
                (1500, &l2d_lflag),
                (1500, &l2d_tint_all),
                (100, &op100_msg),
                (1005, &op1005),
                (705, &[0u8; 4]),
            ],
        );

        // Script 2: `_0021yoz0` (destination jumped to by MapSelect -> runs AAA conversation!)
        let mut aaa_opt0 = Vec::new();
        for w in [0u32, 0, 0, 0] {
            aaa_opt0.extend_from_slice(&w.to_le_bytes());
        }
        push_u16_str(&mut aaa_opt0, "夜空に話す");
        let mut aaa_dlg = Vec::new();
        aaa_dlg.extend_from_slice(&0u32.to_le_bytes()); // voice_id = 0
        aaa_dlg.extend_from_slice(&0i32.to_le_bytes()); // speaker_id = 0 (夜空)
        push_u16_str(&mut aaa_dlg, "ふっ、おせーぞ。");
        for w in [1u32, 80, 60, 0.7f32.to_bits(), 2500, 250, 0, 1] {
            aaa_dlg.extend_from_slice(&w.to_le_bytes());
        }
        let aaa_result: Vec<u8> = [0u32, 5, 0, 0, 1, 6]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let s2_raw = build_synthetic_obj(
            "2012/01/12",
            &[
                (1800, &[1u8, 0, 0, 0, 0, 0, 0, 0]),
                (1007, &[0, 0, 0, 0, 0, 0, 0, 0]),
                (1013, &aaa_opt0),
                (1012, &aaa_dlg),
                (1010, &aaa_result),
                (705, &[0u8; 4]),                   // @5 default timeout
                (1004, &[22, 0, 0, 0, 0, 0, 0, 0]), // @6 selected opt0 -> keyword 22!
                (705, &[0u8; 4]),                   // @7
            ],
        );

        let (map_csv_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
            "ON,SET_MAP,無人島,mujin_hiru,0,0,480,272\r\n\
             ON,SET_PLACE,無人島,波打ち際,355,210,_0000Index,1,yozo_03,52,80,2,2,0.8,0,1,2,2,1\r\n\
             ON,SET_PLACE,無人島,海,400,135,_0021yoz0,1,sena_02,55,80,2,1,0.8,0,2,0,0,2\r\n",
        );
        let settings_raw = b"SET_MAP, 3\r\nSET_PLACE, 3\r\n";
        let flowmap_bytes = build_synthetic_haganai_flowmap_dat();
        let (album_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
            "\"#line 1 \"\"temp2.txt\"\"\"\r\n\
             隣人部活動中,0,-1,,,,0,,,,,,\r\n\
             合宿だ！,-2,,,,,-1,,,,,,\r\n",
        );
        let vp_bytes = build_synthetic_gpda(&[]);

        let mut archive = vec![0u8; 131072];
        let mut cursor = 2048usize;
        let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
            let off = cursor;
            archive[off..off + bytes.len()].copy_from_slice(bytes);
            cursor = (off + bytes.len() + 2047) & !2047;
            (off, bytes.len(), crc32_mpeg2(bytes))
        };
        let (o_moc, l_moc, c_moc) = put(&moc_bytes);
        let (o_tex, l_tex, c_tex) = put(&gim_bytes);
        let (o_s0, l_s0, c_s0) = put(&s0_raw);
        let (o_s1, l_s1, c_s1) = put(&s1_raw);
        let (o_s2, l_s2, c_s2) = put(&s2_raw);
        let (o_vp, l_vp, c_vp) = put(&vp_bytes);
        let (o_mp, l_mp, c_mp) = put(map_csv_sjis.as_ref());
        let (o_ms, l_ms, c_ms) = put(settings_raw);
        let (o_fm, l_fm, c_fm) = put(&flowmap_bytes);
        let (o_al, l_al, c_al) = put(album_sjis.as_ref());
        std::fs::write(ins_dir.join("RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "resource.dat 0 131072 0 0 5 \r\n\
             \tlive2d.dat  2048 8192 0 0 2 \r\n\
             \t\tlive2d_model.dat  2048 4096 0 0 1 \r\n\
             \t\t\tCG022.moc {o_moc} {l_moc} {c_moc} \r\n\
             \t\tlive2d_texture.dat  4096 4096 0 0 1 \r\n\
             \t\t\tCG022_texture_00.gim {o_tex} {l_tex} {c_tex} \r\n\
             \tscript.dat  8192 32768 0 0 3 \r\n\
             \t\t_0000Index.dat  8192 8192 0 0 2 \r\n\
             \t\t\t_0000Index.obj.gz {o_s0} {l_s0} {c_s0} \r\n\
             \t\t\t_0000Index.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
             \t\t_0011ess0.dat  16384 8192 0 0 2 \r\n\
             \t\t\t_0011ess0.obj.gz {o_s1} {l_s1} {c_s1} \r\n\
             \t\t\t_0011ess0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
             \t\t_0021yoz0.dat  24576 8192 0 0 2 \r\n\
             \t\t\t_0021yoz0.obj.gz {o_s2} {l_s2} {c_s2} \r\n\
             \t\t\t_0021yoz0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
             \timage_map.dat  40960 8192 0 0 1 \r\n\
             \t\tcsv.dat  40960 8192 0 0 2 \r\n\
             \t\t\tmap00.csv {o_mp} {l_mp} {c_mp} \r\n\
             \t\t\tsettings.txt {o_ms} {l_ms} {c_ms} \r\n\
             \tmain_resource.dat  49152 8192 0 0 1 \r\n\
             \t\tmain_resource_data.dat  49152 8192 0 0 1 \r\n\
             \t\t\tflowmap.dat  49152 8192 0 0 1 \r\n\
             \t\t\t\tmap.dat {o_fm} {l_fm} {c_fm} \r\n\
             \tomake.dat  57344 8192 0 0 1 \r\n\
             \t\tomake_cg.dat  57344 8192 0 0 1 \r\n\
             \t\t\tdata.dat  57344 8192 0 0 1 \r\n\
             \t\t\t\tAlbumList.txt {o_al} {l_al} {c_al} \r\n"
        );

        // first.dat with trailing spaces, vl_flg.txt.gz, AND leftover Oreimo loadscriptimage.csv.gz
        let (vl_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
            "#define VL_KEYWORD_BEACHVOLLEY ?L9 //ビーチバレー\r\n\
             #define VL_KEYWORD_BUINNOKIZUNA ?L22 //部員の絆\r\n",
        );
        let text_gpda = build_synthetic_gpda(&[
            (
                "scriptname.txt.gz",
                b"_0000Index.txt\r\n_0011ess0.txt\r\n_0021yoz0.txt\r\n",
            ),
            ("selist.txt.gz", b"se001.hca\r\n"),
            ("loadscriptimage.csv.gz", b"AASTARTPOINT.txt,0,0,0,1\r\n"),
            ("vl_flg.txt.gz", vl_sjis.as_ref()),
        ]);
        let zz1_bytes: Vec<u8> = [3u32, 0, 0, 0]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .collect();
        let zz2_bytes = 0u32.to_le_bytes().to_vec();
        let zz3_bytes = 0u32.to_le_bytes().to_vec();
        let script_meta = build_synthetic_gpda(&[
            ("zz1.tmp", &zz1_bytes),
            ("zz2.tmp", &zz2_bytes),
            ("zz3.tmp", &zz3_bytes),
        ]);
        let first_bytes = build_synthetic_gpda(&[
            ("text.dat ", &text_gpda),
            ("script.dat ", &script_meta),
            ("seekmap.dat ", sm_text.as_bytes()),
        ]);
        std::fs::write(usr_dir.join("first.dat"), &first_bytes).unwrap();
        std::fs::write(usr_dir.join("bgm.awb"), build_synthetic_afs2(&[], 32)).unwrap();
        std::fs::write(usr_dir.join("se.awb"), build_synthetic_afs2(&[], 32)).unwrap();
        std::fs::write(usr_dir.join("voice.awb"), build_synthetic_afs2(&[], 32)).unwrap();
        std::fs::write(usr_dir.join("comment.awb"), build_synthetic_afs2(&[], 32)).unwrap();

        // Loose-file JSON translation overrides for `_0021yoz0` (OP 1012 + OP 1013!)
        std::fs::write(
            ovr_dir.join("ULJS-00459/translations/_0021yoz0.json"),
            r#"{
                "2": "Talk to Yozora",
                "3": "Heh, you're late."
            }"#,
        )
        .unwrap();

        let vfs = MountedVfs::open(&root)
            .unwrap()
            .with_override_dir(ovr_dir.clone());
        assert_eq!(vfs.features().generation, EngineGeneration::Gen2_0c);
        assert_eq!(
            crate::profile::lookup_known_game("ULJS-00459")
                .unwrap()
                .expected_generation,
            EngineGeneration::Gen2_0c
        );

        let mut rt = SceneRuntime::open(vfs, None).unwrap();
        // Skips _0000Index (0) and boots _0011ess0 (1)!
        assert_eq!(rt.host().entry_script_id(), 1);
        // Leftover Oreimo 1 loadscriptimage.csv.gz ignored on Gen 2.0c!
        assert!(rt.host().tables().load_script_image.is_none());
        assert_eq!(
            rt.host().tables().vl_flags.as_ref().unwrap().entries.len(),
            2
        );
        assert_eq!(rt.host().tables().map_csvs.len(), 1);

        // Execute _0011ess0 up to dialogue [13]
        rt.update(0.05).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        let dlg = rt.state().dialogue.as_ref().unwrap();
        assert_eq!(dlg.speaker_name.as_deref(), Some("星奈"));
        assert_eq!(dlg.line.plain_text(), "隣人部(りんじんぶ)よ！");
        assert_eq!(rt.state().haganai.current_flowmap_node, Some(0));
        assert_eq!(rt.state().haganai.unlocked_keywords.len(), 1);
        assert_eq!(
            rt.state().haganai.unlocked_keywords[0].display_name,
            "ビーチバレー"
        );
        assert_eq!(
            rt.state().keyword_toast.as_ref().unwrap().display_name,
            "ビーチバレー"
        );
        assert_eq!(rt.state().haganai.active_mode_id, Some(2));
        assert_eq!(rt.vm().get_var(ogw_script::VarScope::Local, 997), 4);
        assert_eq!(rt.state().haganai.preloaded_bgs, [14, 15]);
        assert_eq!(rt.state().haganai.last_dual_bg_ids, [14, 15]);
        assert_eq!(rt.state().haganai.last_layer_fx_229, Some((245, 400)));

        // Verify Live2D subcmds 15/19/22/24 + effective_tint()
        let actor = rt.state().live2d_portraits.get(&0).unwrap();
        assert_eq!(actor.character_id, 1);
        assert!(actor.special_state());
        assert_eq!(actor.layer_flag(), 2);
        let eff = actor.effective_tint();
        assert!((eff[0] - 128.0 / 255.0).abs() < 0.02);
        assert!((eff[1] - 192.0 / 255.0).abs() < 0.02);
        assert!((eff[2] - 1.0).abs() < 0.02);

        // SaveManager JSON + 160x90 PNG thumbnail round-trip
        let mgr = SaveManager::new(&save_dir);
        let snap = rt.save_snapshot();
        assert!(snap.haganai_state.is_some());
        let thumb_rgba = vec![200u8; 4 * 4 * 4];
        mgr.save_slot_with_thumbnail(0, &snap, Some((4, 4, &thumb_rgba)))
            .unwrap();
        let slots = mgr.list_slots(2);
        assert!(slots[0].thumbnail_path.is_some());
        let loaded = mgr.load_slot(0).unwrap();
        assert_eq!(loaded, snap);

        // Advance past dialogue -> OP 1005 MapSelect (index 0 hidden, only 海 -> _0021yoz0 visible!)
        rt.advance().unwrap();
        if *rt.block() == RuntimeBlock::Dialogue {
            rt.advance().unwrap();
        }
        assert_eq!(*rt.block(), RuntimeBlock::MapSelect);
        let ms = rt.state().map_select.as_ref().unwrap();
        assert_eq!(ms.places.len(), 1);
        assert_eq!(ms.places[0].place_name, "海");
        assert_eq!(ms.places[0].script_stem, "_0021yoz0");

        // Select destination -> jumps to _0021yoz0, runs AAA bubble + AAA choice with translations!
        rt.select_map_place(0).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::AaaChoice);
        assert_eq!(rt.state().haganai.aaa_bubbles.len(), 1);
        assert_eq!(rt.state().haganai.aaa_bubbles[0].text, "Heh, you're late.");
        assert_eq!(
            rt.state().aaa_choice.as_ref().unwrap().options[0].text,
            "Talk to Yozora"
        );
        assert!(rt.state().stats.translation_overrides_applied >= 2);

        // Resolve AAA choice option 0 -> unlocks keyword 22 (部員の絆) and halts!
        rt.resolve_aaa_choice(0).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Halted);
        assert_eq!(rt.state().haganai.unlocked_keywords.len(), 2);
        assert_eq!(
            rt.state().haganai.unlocked_keywords[1].display_name,
            "部員の絆"
        );

        // Verify FlowchartGraph extracts Haganai flowmap.dat + OP 1800 script bindings
        let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
        assert_eq!(flowchart.generation, EngineGeneration::Gen2_0c);
        assert_eq!(flowchart.nodes.len(), 2);
        assert_eq!(flowchart.edges.len(), 1);
        assert_eq!(flowchart.nodes[0].script_stem, "_0011ess0");
        assert_eq!(flowchart.nodes[1].script_stem, "_0021yoz0");
        assert_eq!(
            flowchart.nodes[1].kind,
            crate::flowchart::FlowchartNodeKind::Ending
        );

        // Verify GalleryCatalog parses negated-ID AlbumList.txt cleanly
        let gallery = rt.host_mut().build_gallery_catalog();
        assert_eq!(gallery.cg_groups.len(), 2);
        assert_eq!(gallery.cg_groups[0].event_image_ids, vec![0, 1]);
        assert_eq!(gallery.cg_groups[1].event_image_ids, vec![2]);
        assert_eq!(gallery.cg_groups[1].commentary_ids, vec![1]);

        // Verify restore_snapshot brings back pre-MapSelect state cleanly
        rt.restore_snapshot(loaded).unwrap();
        assert_eq!(rt.state().haganai.unlocked_keywords.len(), 1);
        assert!(rt.state().live2d_portraits.get(&0).unwrap().special_state());
        assert_eq!(rt.state().live2d_portraits.get(&0).unwrap().layer_flag(), 2);

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&ovr_dir);
        let _ = std::fs::remove_dir_all(&save_dir);
    }

    #[test]
    fn toradora_effect_and_bg_extra_layers_render_behind_portraits() {
        let unique = format!(
            "ogw_toradora_layer_order_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00186|0000000000000000|0001|G             |",
        )
        .unwrap();

        // Distinct solid colors so final composite pixels identify layer order precisely.
        let solid_gim = |rgba: [u8; 4]| -> Vec<u8> {
            let mut g = build_synthetic_gim(16, 16);
            let n = 16 * 16 * 4;
            let start = g.len() - n;
            for px in g[start..].as_chunks_mut::<4>().0 {
                px.copy_from_slice(&rgba);
            }
            g
        };
        let bg_gim = solid_gim([10, 20, 200, 255]); // blue background
        let effect_gim = solid_gim([230, 30, 30, 255]); // red OP 214 lamp/effect overlay
        let portrait_gim = solid_gim([30, 220, 30, 255]); // green character portrait

        let pack_i32 =
            |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
        let bg_cmd = pack_i32(&[0, 0, 255, 0, 0, 100]);
        let effect_cmd = pack_i32(&[0, 0, 255, 0, 0, 100]);
        let mut chara_pos = Vec::new();
        chara_pos.extend_from_slice(&0u16.to_le_bytes());
        chara_pos.extend_from_slice(&240i16.to_le_bytes());
        chara_pos.extend_from_slice(&10i16.to_le_bytes());
        let mut chara_show = Vec::new();
        chara_show.extend_from_slice(&0u16.to_le_bytes());
        chara_show.extend_from_slice(&0u32.to_le_bytes());
        chara_show.extend_from_slice(&255u32.to_le_bytes());
        chara_show.extend_from_slice(&0u32.to_le_bytes());
        chara_show.extend_from_slice(&1u32.to_le_bytes());
        let mut msg = Vec::new();
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed("竜児「テスト」"));

        // 0 BG_SET, 1 EFFECT_IMG_SET, 2 CHARA_POS, 3 CHARA_SHOW, 4 MSG, 5 end
        let obj_bytes = build_synthetic_obj(
            "2009/03/23 00:00:00",
            &[
                (204, &bg_cmd),
                (214, &effect_cmd),
                (501, &chara_pos),
                (500, &chara_show),
                (100, &msg),
                (705, &[0; 4]),
            ],
        );
        let vp_bytes = build_synthetic_gpda(&[("", b"1000,1111")]);

        let mut archive = vec![0u8; 65536];
        archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        archive[12288..12288 + bg_gim.len()].copy_from_slice(&bg_gim);
        archive[16384..16384 + effect_gim.len()].copy_from_slice(&effect_gim);
        archive[20480..20480 + portrait_gim.len()].copy_from_slice(&portrait_gim);
        std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.afs"), b"AFS\0").unwrap();

        let sm_text = format!(
            "resource.dat 0 65536 0 0 1 \r\n\
             \tact.dat 24576 4096 0 0 1 \r\n\
             \t\tMP_TAIGA03.fmdl 24576 4 0 0 1 \r\n\
             \timage_bg.dat 12288 4096 0 0 1 \r\n\
             \t\tBG00A.gim 12288 {} {} \r\n\
             \timage_event.dat 16384 4096 0 0 1 \r\n\
             \t\tBG017E.gim 16384 {} {} \r\n\
             \timage_charactor.dat 20480 4096 0 0 1 \r\n\
             \t\tTA_A1.gim 20480 {} {} \r\n\
             \tscript.dat 2048 96256 0 0 1 \r\n\
             \t\t_TEST.dat 2048 96256 0 0 2 \r\n\
             \t\t\t_TEST.dat 2048 96256 0 0 2 \r\n\
             \t\t\t\t_TEST.obj.gz 2048 {} {} \r\n\
             \t\t\t\t_TEST.dat.gz 8192 {} {} \r\n",
            bg_gim.len(),
            crc32_mpeg2(&bg_gim),
            effect_gim.len(),
            crc32_mpeg2(&effect_gim),
            portrait_gim.len(),
            crc32_mpeg2(&portrait_gim),
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes),
        );
        let text_gpda = build_synthetic_gpda(&[
            ("scriptlist.txt.gz", b"_TEST\r\n"),
            ("scriptname.txt.gz", b"_TEST.txt\r\n"),
        ]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&6u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&4u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap.dat", sm_text.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        assert_eq!(vfs.features().generation, EngineGeneration::Gen1_1);
        let mut rt = SceneRuntime::open(vfs, Some("_TEST")).unwrap();
        rt.update(0.1).unwrap();
        assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
        assert!(rt.state().layers.contains_key(&LayerSlot::Background));
        assert!(rt.state().layers.contains_key(&LayerSlot::EffectOverlay));
        assert!(rt.state().portraits.contains_key(&0));

        let thumb = rt.capture_thumbnail_rgba();
        let pixel = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 160 + x) * 4;
            [thumb[i], thumb[i + 1], thumb[i + 2], thumb[i + 3]]
        };
        // Inside the portrait footprint (virtual x=240,y=18 -> thumbnail 80,6), the green
        // character must cover the red OP 214 overlay; before the fix this pixel was red.
        let covered = pixel(80, 6);
        assert!(
            covered[1] > 180 && covered[0] < 80 && covered[2] < 80,
            "expected portrait above EffectOverlay, got RGBA {covered:?}"
        );
        // Outside the portrait, the red overlay is visibly composited over the blue BG.
        let overlay = pixel(10, 10);
        assert!(
            overlay[0] > 180 && overlay[1] < 80 && overlay[2] < 80,
            "expected red EffectOverlay outside portrait, got RGBA {overlay:?}"
        );

        // Layer-order helpers: Gen 1.1 moves OP 214/215 behind portraits; Gen 2.x keeps
        // OP 214 as a foreground overlay.
        assert!(layer_renders_behind_portraits(
            EngineGeneration::Gen1_1,
            LayerSlot::EffectOverlay
        ));
        assert!(layer_renders_behind_portraits(
            EngineGeneration::Gen1_1,
            LayerSlot::Auxiliary(215)
        ));
        assert!(
            background_layer_slots(EngineGeneration::Gen1_1).contains(&LayerSlot::EffectOverlay)
        );
        assert!(
            !foreground_layer_slots(EngineGeneration::Gen1_1).contains(&LayerSlot::EffectOverlay)
        );
        assert!(!layer_renders_behind_portraits(
            EngineGeneration::Gen2_0,
            LayerSlot::EffectOverlay
        ));
        assert!(
            foreground_layer_slots(EngineGeneration::Gen2_0).contains(&LayerSlot::EffectOverlay)
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn handles_gen22_gen20_and_gen11b_opcodes_without_unhandled_warnings() {
        // Test via direct SceneHost dispatch + VmHost callbacks using synthetic VFS stubs.
        let unique = format!(
            "ogw_m13_w2_opcodes_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        let make_host =
            |subdir: &str, umd_id: &str, res_rel: &str, extra_files: &[(&str, &[u8])]| {
                let dir = root.join(subdir);
                std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
                std::fs::write(
                    dir.join("UMD_DATA.BIN"),
                    format!("{umd_id}|0000000000000000|0001|G             |"),
                )
                .unwrap();
                let obj0 = build_synthetic_obj("2013/01/01", &[(705, &[0; 4])]);
                let obj1 = build_synthetic_obj("2013/01/01", &[(705, &[0; 4])]);
                let empty_vp = build_synthetic_gpda(&[]);
                let sprite_gpda = build_synthetic_gpda(&[("", b"0,0,280,512,\r\n")]);
                let mut archive = vec![0u8; 32768];
                archive[2048..2048 + obj0.len()].copy_from_slice(&obj0);
                archive[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
                archive[10240..10240 + obj1.len()].copy_from_slice(&obj1);
                archive[14336..14336 + empty_vp.len()].copy_from_slice(&empty_vp);
                archive[18432..18432 + sprite_gpda.len()].copy_from_slice(&sprite_gpda);
                let res_path = dir.join(res_rel);
                if let Some(parent) = res_path.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(&res_path, &archive).unwrap();

                let sm = format!(
                    "resource.dat 0 32768 0 0 1 \r\n\
                 \tactpedia.dat 0 0 0 0 1 \r\n\
                 \timage_charactor.dat 18432 4096 0 0 1 \r\n\
                 \t\tAN_A1.gim 18432 {} 0 \r\n\
                 \tscript.dat 2048 16384 0 0 1 \r\n\
                 \t\tS0.dat 2048 8192 0 0 2 \r\n\
                 \t\t\tS0.dat 2048 8192 0 0 2 \r\n\
                 \t\t\t\tS0.obj.gz 2048 {} 0 \r\n\
                 \t\t\t\tS0.dat.gz 6144 {} 0 \r\n\
                 \t\tS1.dat 10240 8192 0 0 2 \r\n\
                 \t\t\tS1.dat 10240 8192 0 0 2 \r\n\
                 \t\t\t\tS1.obj.gz 10240 {} 0 \r\n\
                 \t\t\t\tS1.dat.gz 14336 {} 0 \r\n",
                    sprite_gpda.len(),
                    obj0.len(),
                    empty_vp.len(),
                    obj1.len(),
                    empty_vp.len()
                );
                let text_gpda =
                    build_synthetic_gpda(&[("scriptname.txt.gz", b"S0.txt\r\nS1.txt\r\n")]);
                let mut z1 = Vec::new();
                z1.extend_from_slice(&2u32.to_le_bytes());
                z1.extend_from_slice(&1u32.to_le_bytes());
                z1.extend_from_slice(&1u32.to_le_bytes());
                let z2 = 0u32.to_le_bytes().to_vec();
                let z3 = 0u32.to_le_bytes().to_vec();
                let script_gpda =
                    build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
                let first_dat = build_synthetic_gpda(&[
                    ("seekmap.dat", sm.as_bytes()),
                    ("text.dat", &text_gpda),
                    ("script.dat", &script_gpda),
                ]);
                std::fs::write(dir.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
                for (rel, bytes) in extra_files {
                    let p = dir.join(rel);
                    if let Some(parent) = p.parent() {
                        std::fs::create_dir_all(parent).unwrap();
                    }
                    std::fs::write(p, bytes).unwrap();
                }
                let vfs = MountedVfs::open(&dir).unwrap();
                SceneRuntime::open(vfs, Some("S0")).unwrap()
            };

        // 1. Gen 2.2 (Henneko): OP 900, OP 1007, OP 1008, channel 1 -> se.awb
        let mut env22 = Vec::new();
        env22.extend_from_slice(&1u16.to_le_bytes());
        env22.extend_from_slice(&[1u8, 0u8]);
        for s in ["ULJM06305", "Henneko", "Save", "Detail"] {
            env22.extend_from_slice(&utf16_prefixed(s));
        }
        env22.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "ULJM06305",
            "ULJM06305",
            "ULJM06305",
            "Henneko",
            "Save",
            "Detail",
        ] {
            env22.extend_from_slice(&utf16_prefixed(s));
        }
        env22.extend_from_slice(&7u32.to_le_bytes());
        let mut rt22 = make_host(
            "gen22",
            "ULJM-06305",
            "PSP_GAME/INSDIR/RES.DAT",
            &[
                ("PSP_GAME/USRDIR/envpsp.dat", &env22),
                ("PSP_GAME/USRDIR/Font.gf", b"FONT"),
                ("PSP_GAME/USRDIR/se.awb", b"AFS2"),
                ("PSP_GAME/USRDIR/bgm.awb", b"AFS2"),
                ("PSP_GAME/USRDIR/music.awb", b"AFS2"),
            ],
        );
        assert_eq!(rt22.host.generation, EngineGeneration::Gen2_2);
        assert_eq!(
            rt22.host.assets.bgm_bank_path(1),
            Some("PSP_GAME/USRDIR/se.awb")
        );
        assert_eq!(
            rt22.host.assets.bgm_bank_path(0),
            Some("PSP_GAME/USRDIR/bgm.awb")
        );
        assert!(rt22.host.dispatch_game_command(
            900,
            "FLOW_LINK",
            &ObjOperands::FixedI32(vec![1, 2])
        ));
        assert!(rt22
            .host
            .state
            .visited_flowchart_nodes
            .contains("HENNEKO_FLOW_1_2"));
        assert!(rt22.host.dispatch_game_command(
            1007,
            "LIVE2D_INTERACTIVE",
            &ObjOperands::FixedI32(vec![1, 1, 2, 0, 0, 0])
        ));
        assert!(rt22.host.state.henneko.live2d_interactive_active);
        assert!(rt22.host.dispatch_game_command(
            1007,
            "LIVE2D_INTERACTIVE",
            &ObjOperands::FixedI32(vec![0, -1, -1, -1, -1, 0])
        ));
        assert!(!rt22.host.state.henneko.live2d_interactive_active);
        assert!(rt22.host.dispatch_game_command(
            1008,
            "LIVE2D_BRANCH",
            &ObjOperands::FixedI32(vec![2, 49, 68, 0, 0, 0])
        ));
        assert!(rt22.host.state.henneko.live2d_interactive_active);
        assert!(rt22.host.dispatch_game_command(
            516,
            "CHARA_MODE_516",
            &ObjOperands::FixedI16(vec![1, 0, 1, 0, 2, 0])
        ));
        assert_eq!(
            rt22.host.state.henneko.active_accessories,
            vec!["slot1_acc2".to_string()]
        );
        assert!(rt22.host.dispatch_game_command(
            516,
            "CHARA_MODE_516",
            &ObjOperands::FixedI16(vec![1, 0, 0, 0, 2, 0])
        ));
        assert!(rt22.host.state.henneko.active_accessories.is_empty());
        assert!(rt22.host.dispatch_game_command(
            1010,
            "AAA_RESULT_SCORE",
            &ObjOperands::FixedI32(vec![10, 0])
        ));
        assert!(rt22
            .host
            .state
            .visited_flowchart_nodes
            .contains("HENNEKO_CHECKPOINT_10"));

        // 2. Gen 2.0 (Oreimo): OP 1002, OP 1000, OP 1003 (distinct from Gen 2.2 OP 1003 map select)
        let mut rt20 = make_host(
            "gen20",
            "ULJS-00358",
            "PSP_GAME/INSDIR/RES.DAT",
            &[("PSP_GAME/USRDIR/bgm.awb", b"CPK ")],
        );
        assert!(rt20.host.dispatch_game_command(
            1002,
            "SYS_SAVE_ALLOW",
            &ObjOperands::FixedI32(vec![0, 1, 0, 0, 0, 0])
        ));
        assert_eq!(rt20.host.state.sys_save_flags, [0, 1, 0]);
        assert!(rt20.host.dispatch_game_command(
            1000,
            "SYS_TRANSITION",
            &ObjOperands::MixedWords {
                words: vec![66, 116, 512, 108, 4.0f32.to_bits()],
            }
        ));
        assert!((rt20.host.state.sys_transition_speed - 4.0).abs() < 1e-5);
        assert!(rt20.host.dispatch_game_command(
            1003,
            "SYS_MODE",
            &ObjOperands::MixedWords {
                words: vec![8.0f32.to_bits()],
            }
        ));
        assert!((rt20.host.state.sys_transition_speed - 8.0).abs() < 1e-5);

        // 3. Gen 1.1b (Ookami Kakushi): OP 222, OP 224, OP 708
        let mut rt11b = make_host(
            "gen11b",
            "ULJM-05413",
            "PSP_GAME/USRDIR/resource.dat",
            &[
                ("PSP_GAME/USRDIR/bgm.afs", b"AFS\0"),
                ("PSP_GAME/USRDIR/1flist.dir", b"bgm.afs\r\n"),
            ],
        );
        assert_eq!(rt11b.host.generation, EngineGeneration::Gen1_1b);
        assert!(rt11b.host.on_layer_group(true, 26));
        assert!(rt11b.host.on_layer_group(true, 58));
        assert_eq!(rt11b.host.state.ookami.layer_group_stack, vec![26, 58]);
        assert!(rt11b.host.on_layer_group(false, 26));
        assert_eq!(rt11b.host.state.ookami.layer_group_stack, vec![58]);
        assert!(rt11b.host.dispatch_game_command(
            708,
            "ALT_SCENE_MARK",
            &ObjOperands::FixedI32(vec![0, 0])
        ));
        assert!(rt11b.host.state.ookami.alt_scene);
        rt11b.host.on_ir_step(0, 0, &IrOp::ScriptHeader { tag: 1 });
        assert!(!rt11b.host.state.ookami.alt_scene);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn voicepack_ordinals_deduplicate_repeated_voice_ids() {
        let root = std::env::temp_dir().join(format!(
            "ogw_vp_dedup_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let usr_dir = root.join("PSP_GAME/USRDIR");
        let ins_dir = root.join("PSP_GAME/INSDIR");
        std::fs::create_dir_all(&usr_dir).unwrap();
        std::fs::create_dir_all(&ins_dir).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50569|0000000000000000|0001|G             |",
        )
        .unwrap();

        let make_dlg = |voice_id: i16, txt: &str| -> Vec<u8> {
            let mut p = Vec::new();
            p.push(0); // Gen 2.1 leading byte? Wait: Gen 2.1 OP 100 uses standard layout when wait flag absent; use Gen 2.0 ULJS-00358 layout.
            p.extend_from_slice(&voice_id.to_le_bytes());
            p.extend_from_slice(&(-1i16).to_le_bytes());
            let units: Vec<u16> = txt.encode_utf16().collect();
            p.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                p.extend_from_slice(&u.to_le_bytes());
            }
            p
        };
        let pack_obj = |insns: &[(u16, Vec<u8>)]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x30u32.to_le_bytes());
            let mut ts = [0u16; 20];
            for (i, u) in "2012/01/01".encode_utf16().enumerate() {
                ts[i] = u;
            }
            for u in ts {
                out.extend_from_slice(&u.to_le_bytes());
            }
            for (op, pay) in insns {
                let raw = 6 + pay.len();
                let rsz = raw.div_ceil(16) * 16;
                out.extend_from_slice(&(rsz as u32).to_le_bytes());
                out.extend_from_slice(&op.to_le_bytes());
                out.extend_from_slice(pay);
                out.resize(out.len() + (rsz - raw), 0);
            }
            out
        };
        let obj = pack_obj(&[
            (100, make_dlg(42, "A")),
            (100, make_dlg(99, "B")),
            (100, make_dlg(42, "A-again")),
            (705, vec![0; 4]),
        ]);
        let vp = build_synthetic_gpda(&[
            ("V_42.wav.vol", b"500,111100"),
            ("V_99.wav.vol", b"600,001111"),
        ]);
        let mut res = vec![0u8; 16384];
        res[2048..2048 + obj.len()].copy_from_slice(&obj);
        res[6144..6144 + vp.len()].copy_from_slice(&vp);
        std::fs::write(ins_dir.join("RES.DAT"), &res).unwrap();

        let sm = format!(
            "resource.dat 0 16384 0 0 1 \r\n\
             \tscript.dat 2048 8192 0 0 1 \r\n\
             \t\t_TEST.dat 2048 8192 0 0 2 \r\n\
             \t\t\t_TEST.dat 2048 8192 0 0 2 \r\n\
             \t\t\t\t_TEST.obj.gz 2048 {} 0 \r\n\
             \t\t\t\t001voicepack.gz 6144 {} 0 \r\n",
            obj.len(),
            vp.len()
        );
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt.gz", b"_TEST.txt\r\n")]);
        let z1 = [1u32, 1]
            .into_iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        let z2 = 0u32.to_le_bytes().to_vec();
        let z3 = 0u32.to_le_bytes().to_vec();
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first = build_synthetic_gpda(&[
            ("seekmap.dat", sm.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(usr_dir.join("first.dat"), &first).unwrap();
        std::fs::write(usr_dir.join("bgm.awb"), build_synthetic_afs2(&[], 32)).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let mut host = SceneHost::open(vfs).unwrap();
        let ir = host.load_script(0).unwrap();
        assert_eq!(ir.instructions.len(), 4);
        assert_eq!(
            host.lookup_voicepack_entry(0, 0).and_then(|e| e.name),
            Some("V_42.wav.vol".into())
        );
        assert_eq!(
            host.lookup_voicepack_entry(0, 1).and_then(|e| e.name),
            Some("V_99.wav.vol".into())
        );
        assert_eq!(
            host.lookup_voicepack_entry(0, 2).and_then(|e| e.name),
            Some("V_42.wav.vol".into())
        );

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn gen11_bgm_ch1_routes_to_se_and_op1001_sets_l125_and_gen21_op1900_and_gen10_ops() {
        let root = std::env::temp_dir().join(format!(
            "ogw_tail_ops_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let make_rt = |sub: &str, umd_id: &str, res_path: &str, files: &[(&str, &[u8])]| {
            let dir = root.join(sub);
            std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
            std::fs::write(
                dir.join("UMD_DATA.BIN"),
                format!("{umd_id}|0000000000000000|0001|G             |"),
            )
            .unwrap();
            if let Some(parent) = dir.join(res_path).parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            for (rel, bytes) in files {
                let p = dir.join(rel);
                if let Some(parent) = p.parent() {
                    std::fs::create_dir_all(parent).unwrap();
                }
                std::fs::write(p, bytes).unwrap();
            }
            let text_gpda = build_synthetic_gpda(&[("scriptname.txt.gz", b"TEST.txt\r\n")]);
            let mut z1 = Vec::new();
            z1.extend_from_slice(&1u32.to_le_bytes());
            z1.extend_from_slice(&1u32.to_le_bytes());
            let script_gpda = build_synthetic_gpda(&[
                ("zz1.tmp", &z1),
                ("zz2.tmp", &0u32.to_le_bytes()),
                ("zz3.tmp", &0u32.to_le_bytes()),
            ]);
            let obj = {
                let mut out = Vec::new();
                out.extend_from_slice(&1u32.to_le_bytes());
                out.extend_from_slice(&0x30u32.to_le_bytes());
                out.resize(0x30, 0);
                out.extend_from_slice(&16u32.to_le_bytes());
                out.extend_from_slice(&705u16.to_le_bytes());
                out.resize(0x40, 0);
                out
            };
            let mut res = vec![0u8; 4096];
            res[2048..2048 + obj.len()].copy_from_slice(&obj);
            std::fs::write(dir.join(res_path), &res).unwrap();
            let sm = format!(
                "resource.dat 0 4096 0 0 1 \r\n\
                 \tact.dat 2048 2048 0 0 1 \r\n\
                 \t\tMP_TEST.fmdl 2048 4 0 0 1 \r\n\
                 \tscript.dat 2048 2048 0 0 1 \r\n\
                 \t\tTEST.dat 2048 2048 0 0 1 \r\n\
                 \t\t\tTEST.dat 2048 2048 0 0 1 \r\n\
                 \t\t\t\tTEST.obj.gz 2048 {} 0 \r\n",
                obj.len()
            );
            let first = build_synthetic_gpda(&[
                ("seekmap.dat", sm.as_bytes()),
                ("text.dat", &text_gpda),
                ("script.dat", &script_gpda),
            ]);
            std::fs::write(dir.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();
            let vfs = MountedVfs::open(&dir).unwrap();
            SceneRuntime::open(vfs, Some("TEST")).unwrap()
        };

        // Gen 1.1 (Toradora): BGM ch=1 routes to AudioCue::PlaySe; OP 1001 queues L[125] = -3.
        let mut rt11 = make_rt(
            "gen11",
            "ULJS-00186",
            "PSP_GAME/USRDIR/resource.dat",
            &[
                ("PSP_GAME/USRDIR/bgm.afs", b"AFS\0"),
                ("PSP_GAME/USRDIR/bgm2.afs", b"AFS\0"),
                ("PSP_GAME/USRDIR/se.afs", b"AFS\0"),
                ("PSP_GAME/USRDIR/voice.afs", b"AFS\0"),
            ],
        );
        assert_eq!(rt11.host.generation, EngineGeneration::Gen1_1);
        rt11.host.verify_audio_headers = false;
        rt11.host.state.audio_cues.clear();
        rt11.host.on_play_bgm(1, 153, 100);
        assert!(matches!(
            rt11.host.state.audio_cues.as_slice(),
            [AudioCue::PlaySe { se_id: 153, .. }]
        ));
        assert!(rt11.host.dispatch_game_command(
            1001,
            "SYS_CLOCK_END",
            &ObjOperands::FixedI32(vec![0, 0])
        ));
        assert!(rt11.host.take_pending_gen11_clock_end());
        assert_eq!(rt11.host.next_gen11_clock_result(0, 0), -1);

        // Gen 2.1 (Oreimo Tsuzuku): OP 1900 queues dst_local_var = 0.
        let mut rt21 = make_rt(
            "gen21",
            "NPJH-50569",
            "PSP_GAME/INSDIR/RES.DAT",
            &[("PSP_GAME/USRDIR/bgm.awb", b"AFS2")],
        );
        rt21.host.generation = EngineGeneration::Gen2_1;
        assert!(rt21.host.dispatch_game_command(
            1900,
            "OREIMO2_EXT",
            &ObjOperands::FixedI32(vec![1, 14])
        ));
        assert_eq!(rt21.host.take_pending_local_writes(), vec![(14, 0)]);

        // Gen 1.0 (Haruhi no Yakusoku): OP 82, 83, 111, 113, 114, 116, 127 all handled cleanly.
        rt11.host.generation = EngineGeneration::Gen1_0;
        for (op, operands) in [
            (
                82u16,
                ObjOperands::NamedStringArgs {
                    tag: String::new(),
                    args: vec![0, -16, 32, 4],
                },
            ),
            (
                83,
                ObjOperands::NamedStringArgs {
                    tag: String::new(),
                    args: vec![0, 0, 60, 0],
                },
            ),
            (111, ObjOperands::FixedI32(vec![0, 3])),
            (113, ObjOperands::FixedI32(vec![])),
            (114, ObjOperands::FixedI32(vec![0])),
            (116, ObjOperands::FixedI32(vec![0])),
            (127, ObjOperands::FixedI32(vec![])),
        ] {
            assert!(
                rt11.host.handle_gen10_game_command(op, &operands),
                "expected Gen 1.0 OP {op} to be handled"
            );
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn silence_only_dialogue_detector_distinguishes_ellipsis_from_speech() {
        assert!(is_silence_only_dialogue(&DialogueLine::parse("「……」")));
        assert!(is_silence_only_dialogue(&DialogueLine::parse("「…………」")));
        assert!(is_silence_only_dialogue(&DialogueLine::parse("……！？")));
        assert!(!is_silence_only_dialogue(&DialogueLine::parse(
            "「えっ……」"
        )));
        assert!(!is_silence_only_dialogue(&DialogueLine::parse("Hello...")));
        assert!(!is_silence_only_dialogue(&DialogueLine::parse("   ")));
    }

    #[test]
    fn gen3_ps3_integrates_events_phyre_assets_and_flowchart() {
        use ogw_gfx::build_synthetic_phyre_texture;
        use ogw_script::{build_synthetic_obj, EventListCsv, SceneListCsv};
        use ogw_vfs::build_synthetic_gpda64;

        let dir = std::env::temp_dir().join(format!(
            "ogw_gen3_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let usrdir = dir.join("PS3_GAME/USRDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();
        std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
        std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();

        let bg_tex = build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &[0x20, 0x40, 0x80, 0xff].repeat(16),
        );
        let ev_tex = build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &[0xaa, 0x30, 0x60, 0xff].repeat(16),
        );
        let ch_tex = build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &[0xff, 0xcc, 0x99, 0xff].repeat(16),
        );
        let bg_err = build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &[0xff, 0x00, 0x00, 0xff].repeat(16),
        );

        let script_bg = build_synthetic_gpda64(&[
            ("BG_000.dds.phyre", &bg_tex, 0),
            ("ERROR.dds.phyre", &bg_err, 0),
        ]);
        let script_event = build_synthetic_gpda64(&[("EV_000.dds.phyre", &ev_tex, 0)]);
        let script_char = build_synthetic_gpda64(&[("CH_KIR_000.dds.phyre", &ch_tex, 0)]);

        let dummy_obj = build_synthetic_obj("2013/08/01 00:00:00", &[]);
        let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
        let apr_bundle = build_synthetic_gpda64(&[
            ("APR_NONE0000.obj.gz", &dummy_obj, 0),
            ("APR_NONE0000.dat.gz", &dummy_vp, 0),
            ("APR_NONE0000.dat", &dummy_vp, 0),
        ]);
        let script_dat = build_synthetic_gpda64(&[("APR_NONE0000.dat", &apr_bundle, 0)]);
        let resource_dat = build_synthetic_gpda64(&[
            ("script_bg.dat", &script_bg, 0),
            ("script_event.dat", &script_event, 0),
            ("script_character.dat", &script_char, 0),
            ("script.dat", &script_dat, 0),
        ]);
        let res_path = usrdir.join("RESOURCE.DAT");
        std::fs::write(&res_path, &resource_dat).unwrap();

        // Build real offsets via parsed GPDA archive (leaf entries have 4 fields: name offset size crc32).
        let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
        let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 4", resource_dat.len())];
        for (i, e) in res_gpda.entries().iter().enumerate() {
            let child_bytes = res_gpda.entry_bytes(i).unwrap();
            let child_gpda = GpdaArchive::parse(child_bytes).unwrap();
            sm_lines.push(format!(
                "\t{} {} {} 0 0 {}",
                e.name,
                e.offset,
                e.size,
                child_gpda.entries().len()
            ));
            for ce in child_gpda.entries() {
                sm_lines.push(format!(
                    "\t\t{} {} {} 0",
                    ce.name,
                    e.offset + ce.offset,
                    ce.size
                ));
            }
        }
        let sm_str = sm_lines.join("\r\n") + "\r\n";

        let zz1 = vec![0u8; 4];
        let zz2 = vec![0u8; 4];
        let zz3 = vec![0u8; 4];
        let first_script = build_synthetic_gpda64(&[
            ("zz1.tmp", &zz1, 0),
            ("zz2.tmp", &zz2, 0),
            ("zz3.tmp", &zz3, 0),
        ]);
        let scene_csv = b"ON,0,KIR,08/01,Prologue,Desc,0,APR_NONE0000.obj,SC000\r\n";
        let model_csv = b"uniform,kirino_uni_a\r\n";
        let first_text = build_synthetic_gpda64(&[
            ("scriptname.txt", b"APR_NONE0000\r\n", 0),
            ("bgm.txt", b"BGM_00\r\n", 0),
            ("selist.txt", b"se000.hca\r\n", 0),
            ("voice.txt", b"V_000\r\n", 0),
            ("scene_list.csv", scene_csv, 0),
            ("model.csv", model_csv, 0),
        ]);
        let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
        let first_dat = build_synthetic_gpda64(&[
            ("seekmap", &seekmap_gpda, 0),
            ("script.dat", &first_script, 0),
            ("text.dat", &first_text, 0),
        ]);
        std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

        let vfs = MountedVfs::open(&dir).unwrap();
        assert_eq!(vfs.features().generation, EngineGeneration::Gen3_0);
        let mut host = SceneHost::open(vfs).unwrap();
        assert_eq!(host.entry_script_id(), 0);
        assert_eq!(gen3_speaker_name(1), Some("桐乃"));
        assert_eq!(
            gen3_speaker_name_from_asset("CH_KIR_000.dds.phyre"),
            Some("桐乃")
        );

        // Drive key Gen3Event variants through VmHost::on_gen3_event
        // OP 206 (`?L202`) sets `LayerSlot::Background`; OP 203 (`?L203`) sets `BackgroundOverlay`.
        host.on_gen3_event(&Gen3Event::BgOffset {
            expr_id: "0".into(),
            mode: 0,
            x: 1.22,
            y: -3.0,
            z: 1.7,
        });
        assert!(host.state.layers.contains_key(&LayerSlot::Background));
        assert_eq!(host.state.stats.bg_resolved, 1);

        host.on_gen3_event(&Gen3Event::BgImage {
            mode: 0,
            expr_id: "0".into(),
            param_a: 0,
            alpha_from: 255,
            alpha_to: 255,
            duration_ms: 0,
            scale_pct: 100,
            extra: vec![],
        });
        assert!(host
            .state
            .layers
            .contains_key(&LayerSlot::BackgroundOverlay));
        assert_eq!(host.state.stats.bg_resolved, 2);

        // Index 1 is ERROR.dds.phyre — should be skipped cleanly without replacing overlay
        host.on_gen3_event(&Gen3Event::BgImage {
            mode: 0,
            expr_id: "1".into(),
            param_a: 0,
            alpha_from: 255,
            alpha_to: 255,
            duration_ms: 0,
            scale_pct: 100,
            extra: vec![],
        });
        assert_eq!(host.state.stats.bg_resolved, 2);

        // Clearing OP 203 with "-1" removes only BackgroundOverlay and preserves OP 206 Background
        host.on_gen3_event(&Gen3Event::BgImage {
            mode: 1,
            expr_id: "-1".into(),
            param_a: 0,
            alpha_from: 0,
            alpha_to: 0,
            duration_ms: 0,
            scale_pct: 0,
            extra: vec![],
        });
        assert!(!host
            .state
            .layers
            .contains_key(&LayerSlot::BackgroundOverlay));
        assert!(host.state.layers.contains_key(&LayerSlot::Background));

        // `OP 208` brackets `OP 203` as a transition rule rather than loading `LayerSlot::EventCg`.
        host.on_gen3_event(&Gen3Event::EventCg {
            mode: 1,
            expr_id: String::new(),
            param_a: 0,
            cg_id: 31,
            param_b: 0,
            duration_ms: 250,
        });
        assert!(!host.state.layers.contains_key(&LayerSlot::EventCg));
        assert!(host.state.scene_transition.is_active());
        host.on_gen3_event(&Gen3Event::EventCg {
            mode: 0,
            expr_id: String::new(),
            param_a: 0,
            cg_id: 31,
            param_b: 0,
            duration_ms: 0,
        });
        assert!(host.state.scene_transition.is_active());

        // Fade in leaves overlay transparent
        host.on_gen3_event(&Gen3Event::FadeRule {
            flag: 0,
            rule_id: 0,
            duration_ms: 0,
            color_or_mode: 0,
        });
        assert!(host.state.screen_overlay.alpha <= 0.001);

        // `gen3_parse_i32_expr` trims trailing ')' (e.g. "193)" -> 193)
        assert_eq!(SceneHost::gen3_parse_i32_expr("193)"), Some(193));

        // OP 203 with alpha_from=0, alpha_to=255 stays visible immediately for transition swaps
        host.on_gen3_event(&Gen3Event::BgImage {
            mode: 1,
            expr_id: "0".into(),
            param_a: 0,
            alpha_from: 0,
            alpha_to: 255,
            duration_ms: 255,
            scale_pct: 0,
            extra: vec![],
        });
        assert!(
            host.state
                .layers
                .get(&LayerSlot::BackgroundOverlay)
                .unwrap()
                .alpha
                > 0.99
        );

        // OP 1008 + OP 500 uses params[0]=sprite_id, params[1]=x, params[2]=y
        host.on_gen3_event(&Gen3Event::StateOp {
            opcode: 1008,
            mnemonic: "SET_CHARA".into(),
            ints: vec![0, 0],
            strings: vec![],
        });
        host.on_gen3_event(&Gen3Event::Portrait {
            opcode: 500,
            slot_expr: "0".into(),
            img_expr: None,
            var_expr: None,
            params: vec![0, 640, 360],
        });
        let p0 = host.state.portraits.get(&0).unwrap();
        assert!(p0.visible);
        assert!((p0.x - 240.0).abs() < 0.5);
        assert!((p0.y - 136.0).abs() < 0.5);
        assert_eq!(
            host.state
                .gen3
                .slot_speaker_names
                .get(&0)
                .map(String::as_str),
            Some("桐乃")
        );

        // OP 506 reads sprite_id from params[0]
        host.on_gen3_event(&Gen3Event::Portrait {
            opcode: 506,
            slot_expr: "3".into(),
            img_expr: None,
            var_expr: None,
            params: vec![0, 0, 0],
        });
        assert!(host.state.portraits.get(&3).unwrap().visible);

        // OP 507 loads script_bg into Background (and ignores slot 99 when BG is already loaded)
        host.state.layers.remove(&LayerSlot::Background);
        host.on_gen3_event(&Gen3Event::Portrait {
            opcode: 507,
            slot_expr: "0".into(),
            img_expr: Some("0)".into()),
            var_expr: None,
            params: vec![],
        });
        assert_eq!(
            host.state
                .layers
                .get(&LayerSlot::Background)
                .unwrap()
                .image_id,
            0
        );
        host.on_gen3_event(&Gen3Event::Portrait {
            opcode: 507,
            slot_expr: "99".into(),
            img_expr: Some("193)".into()),
            var_expr: None,
            params: vec![],
        });
        assert_eq!(
            host.state
                .layers
                .get(&LayerSlot::Background)
                .unwrap()
                .image_id,
            0
        );

        // 3D actor + camera + scene unlock + route select
        host.on_gen3_event(&Gen3Event::ActorCmd {
            opcode: 1022,
            actor: "kirino".into(),
            secondary: Some("?L255".into()),
            mode: None,
            floats: vec![],
            ints: vec![],
            labels: vec!["uniform".into()],
        });
        host.on_gen3_event(&Gen3Event::ActorCmd {
            opcode: 1004,
            actor: "kirino".into(),
            secondary: None,
            mode: Some(1),
            floats: vec![0.25],
            ints: vec![],
            labels: vec![],
        });
        // Japanese actor name with no prior OP 1004 still resolves + marks visible on OP 1025
        host.on_gen3_event(&Gen3Event::ActorCmd {
            opcode: 1025,
            actor: "あやせ".into(),
            secondary: None,
            mode: None,
            floats: vec![],
            ints: vec![],
            labels: vec![],
        });
        assert!(host.state.gen3.actors.get("あやせ").unwrap().visible);
        assert_eq!(
            host.state
                .gen3
                .actors
                .get("あやせ")
                .unwrap()
                .bundle_name
                .as_deref(),
            Some("ayase_uni_a")
        );
        // Kyosuke has no 3D model bundle — should skip gracefully
        host.on_gen3_event(&Gen3Event::ActorCmd {
            opcode: 1025,
            actor: "KYOname".into(),
            secondary: None,
            mode: None,
            floats: vec![],
            ints: vec![],
            labels: vec![],
        });
        assert!(host
            .state
            .gen3
            .actors
            .get("kyoname")
            .unwrap()
            .bundle_name
            .is_none());
        // `subcmd == 2` is the fixed 40.0 preset and must NOT overwrite telephoto `fov_y_deg`.
        host.on_gen3_event(&Gen3Event::Camera {
            subcmd: 8,
            params: [7.5, 0.0, f32::from_bits(1), 0.0, 0.0],
        });
        host.on_gen3_event(&Gen3Event::Camera {
            subcmd: 2,
            params: [40.0, 0.0, f32::from_bits(1), 0.0, 0.0],
        });
        host.on_gen3_event(&Gen3Event::SceneUnlock {
            scene_id: "SC000".into(),
        });
        host.on_gen3_event(&Gen3Event::RouteSelect { route_id: 2 });
        let actor = host.state.gen3.actors.get("kirino").unwrap();
        assert!(actor.visible);
        assert_eq!(actor.bundle_name.as_deref(), Some("kirino_uni_a"));
        assert!((actor.x_offset - 0.25).abs() < 0.001);
        assert!((host.state.gen3.camera.fov_y_deg - 7.5).abs() < 0.001);
        assert!(host.state.gen3.unlocked_scenes.contains("SC000"));
        assert_eq!(host.state.gen3.active_route_id, Some(2));

        // Flowchart extraction from scene_list.csv + EventList
        let parsed_scene = SceneListCsv::parse(scene_csv).unwrap();
        let parsed_ev = EventListCsv::parse(b"ON,2013,8,2,APR_NONE0000,EV\r\n").unwrap();
        let graph = crate::flowchart::FlowchartGraph::extract_from_gen3_tables(
            "BLJS-10238",
            Some(&parsed_scene),
            &[parsed_ev],
            &[(0, "APR_NONE0000".into())],
        );
        assert_eq!(graph.generation, EngineGeneration::Gen3_0);
        assert_eq!(graph.nodes.len(), 1);
        assert_eq!(graph.nodes[0].id, "G3_SC000");

        // Snapshot restore for Gen 3.0 portraits resolves `script_character` by saved
        // `asset_path` / `slot_sprites` with zero `missing_asset` warnings.
        let mut rt = SceneRuntime::open(MountedVfs::open(&dir).unwrap(), None).unwrap();
        rt.host_mut().on_gen3_event(&Gen3Event::Portrait {
            opcode: 500,
            slot_expr: "3".into(),
            img_expr: None,
            var_expr: None,
            params: vec![0, 640, 360],
        });
        let snap = rt.save_snapshot();
        assert_eq!(snap.portraits.len(), 1);
        assert!(snap.portraits[0].asset_path.is_some());
        rt.host_mut().state.portraits.clear();
        rt.host_mut().state.gen3.slot_sprites.clear();
        rt.host_mut().diagnostics = RuntimeDiagnostics::default();
        rt.restore_snapshot(snap).unwrap();
        let restored_p3 = rt.state().portraits.get(&3).unwrap();
        assert!(restored_p3.visible);
        assert!(restored_p3.layers.is_some());
        assert!(rt.diagnostics().warnings_and_errors().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn gen3_stage_motion_face_camera_route_ui_and_chat_geometry() {
        // Stage aliases (6 Japanese OP 1009 names + ENV_FREE_PHOTO_SESSION mismatches)
        assert_eq!(gen3_stage_bundle_for_name("山"), Some("stage007_mountain"));
        assert_eq!(gen3_stage_bundle_for_name("洋館"), Some("stage006_gosic"));
        assert_eq!(gen3_stage_bundle_for_name("神社"), Some("stage012_temple"));
        assert_eq!(gen3_stage_bundle_for_name("教会"), Some("stage014_church"));
        assert_eq!(
            gen3_stage_bundle_for_name("教室"),
            Some("stage001_classroom")
        );
        assert_eq!(gen3_stage_bundle_for_name("花見"), Some("stage013_cherry"));
        assert_eq!(
            gen3_stage_bundle_for_name("Stage007_maunten.dds.phyre"),
            Some("stage007_mountain")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("stage005_sea_e_w.dds.phyre"),
            Some("stage005_sea_we")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("Stage15_cherry_l.dds.phyre"),
            Some("stage013_cherry_l")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("Stage14_temple.dds.phyre"),
            Some("stage012_temple")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("Stage16_church.dds.phyre"),
            Some("stage014_church")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("Stage17_Studio_q.dds.phyre"),
            Some("stage015_studio_q")
        );
        assert_eq!(
            gen3_stage_bundle_for_name("Stage17_Photostudio.dds.phyre"),
            Some("stage016_photostudio")
        );

        // Typo aliases verified in Wave 1A
        assert_eq!(gen3_motion_name_alias("KAN_A1_C_DAT"), "KAN_A1_C");
        assert_eq!(gen3_motion_name_alias("KIR_A1"), "KIR_A1");
        assert_eq!(gen3_face_expr_alias("ayase_unique"), "ayase_unipue");
        assert_eq!(gen3_face_expr_alias("kirino_anger"), "kirino_anger");

        // Center-anchored 2D Chat-ADV panel geometry (`1280×720` rects match Wave 1B Section 4.2)
        let bg_panel = Gen3ChatPanelState {
            slot: 99,
            visible: true,
            image_id: 10,
            center_x_1280: 300.0,
            center_y_1280: 535.0,
            native_w: 512.0,
            native_h: 272.0,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: None,
            texture: None,
        };
        assert_eq!(bg_panel.rect_1280(), [44.0, 399.0, 512.0, 272.0]);
        let sp_panel = Gen3ChatPanelState {
            slot: 0,
            visible: true,
            image_id: 127,
            center_x_1280: 980.0,
            center_y_1280: 520.0,
            native_w: 512.0,
            native_h: 388.0,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: None,
            texture: None,
        };
        assert_eq!(sp_panel.rect_1280(), [724.0, 326.0, 512.0, 388.0]);

        // Camera tween & shake delta helpers
        let mut g3 = Gen3SubsystemState::default();
        assert!((g3.camera.fov_y_deg - 7.5).abs() < 0.001);
        assert!((g3.camera.eye[2] - 8.0).abs() < 0.001);
        g3.camera_start_eye = [0.0, 1.22, 8.0];
        g3.camera_target_eye = [0.33, 1.28, 5.0];
        g3.camera_tween_elapsed = 0.0;
        g3.camera_tween_duration = 1.0;
        g3.camera_shake_start = [0.0; 3];
        g3.camera_shake_target = [-0.09, -0.09, -0.02];
        g3.camera_shake_elapsed = 0.0;
        g3.camera_shake_duration = 0.04;
        g3.update_camera(0.04);
        let eff = g3.effective_camera();
        assert!((eff.eye[0] - (g3.camera.eye[0] - 0.09)).abs() < 0.001);
        assert!((eff.eye[1] - (g3.camera.eye[1] - 0.09)).abs() < 0.001);
        assert!((eff.eye[2] - (g3.camera.eye[2] - 0.02)).abs() < 0.001);

        // `reset_transient_for_script` preserves unlocked scenes/route id while clearing stage/chat
        g3.stage_name = Some("山".into());
        g3.chat_mode = true;
        g3.unlocked_scenes.insert("SC001".into());
        g3.active_route_id = Some(1);
        g3.reset_transient_for_script();
        assert!(g3.stage_name.is_none());
        assert!(!g3.chat_mode);
        assert!(g3.unlocked_scenes.contains("SC001"));
        assert_eq!(g3.active_route_id, Some(1));

        // `blank_dialogue` suppression: closed window (RC4), active 3D stage (RC2), and chat BG
        let make_dialogue = || {
            let line = DialogueLine {
                raw: "Test line".into(),
                speaker_name: None,
                segments: vec![TextSegment::Text("Test line".into())],
            };
            DialoguePresentation::new(0, 1, None, false, -1, -1, None, line, None, false, None)
        };
        let stats = AssetResolutionStats::default();
        let mut diag = RuntimeDiagnostics::default();
        let mut st = SceneState {
            dialogue: Some(make_dialogue()),
            ..Default::default()
        };
        // Open window, no BG -> emits blank_dialogue
        diag.check_scene_anomalies(&st, &stats);
        assert_eq!(diag.counters.blank_dialogue_frames, 1);

        // Closed window (WIN_CLOSE) -> suppressed
        st.window_open = false;
        let mut diag_closed = RuntimeDiagnostics::default();
        diag_closed.check_scene_anomalies(&st, &stats);
        assert_eq!(diag_closed.counters.blank_dialogue_frames, 0);

        // Open window + active 3D stage (`OP 1009`) -> suppressed
        st.window_open = true;
        st.gen3.stage_name = Some("洋館".into());
        let mut diag_stage = RuntimeDiagnostics::default();
        diag_stage.check_scene_anomalies(&st, &stats);
        assert_eq!(diag_stage.counters.blank_dialogue_frames, 0);

        // Open window + chat-ADV BG panel -> suppressed
        st.gen3.stage_name = None;
        st.gen3.chat_mode = true;
        let mut chat_bg = bg_panel;
        let dummy = Arc::new(vec![DecodedGim {
            width: 1,
            height: 1,
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            rgba: vec![0, 0, 0, 255],
            file_info: None,
        }]);
        chat_bg.texture = Some(dummy);
        st.gen3.chat_bg_slot = Some(chat_bg);
        let mut diag_chat = RuntimeDiagnostics::default();
        diag_chat.check_scene_anomalies(&st, &stats);
        assert_eq!(diag_chat.counters.blank_dialogue_frames, 0);

        // `OP 721` var expr parser
        assert_eq!(
            SceneHost::parse_gen3_var_expr("?L41"),
            Some((VarScope::Local, 41))
        );
        assert_eq!(
            SceneHost::parse_gen3_var_expr("?G50"),
            Some((VarScope::Global, 50))
        );
    }

    #[test]
    fn camera_shake_short_duration_and_gen3_shake_decay_and_flash_clear() {
        // Short 100ms shake should start near full amplitude (not clamped to 0.3x by remaining * 3.0).
        let mut cam = CameraState::default();
        cam.start_shake(10.0, 8.0, 100);
        cam.update(0.015); // ~15% elapsed -> 85% decay remaining, near sine peak
        let d = cam.shake_delta();
        assert!(d[0].abs() > 5.0, "expected strong initial shake, got {d:?}");
        cam.update(0.10);
        assert_eq!(cam.shake_delta(), [0.0, 0.0]);

        // Smoothstep transition curve should ease slowly at endpoints and reach 1.0 cleanly.
        let mut tr = SceneTransitionState::default();
        tr.start(TransitionKind::IrisIn, 400, true, [0.0, 0.0, 0.0]);
        tr.update(0.04); // 10% elapsed -> smoothstep(0.1) = 0.028 < 0.1
        assert!(tr.progress < 0.05);
        tr.update(0.36);
        assert!((tr.progress - 1.0).abs() < 1e-5);
        assert!(!tr.is_active());

        // Flash flag clears cleanly on overlay fade completion.
        let mut ov = ScreenOverlayState::default();
        ov.apply(1, 255, 0, 200, 0, true);
        assert!(ov.is_flash);
        ov.update(0.25);
        assert!(!ov.is_flash);
        assert!(ov.alpha <= 1e-5);

        // Gen 3.0 camera uses 1280/720 aspect ratio and decays completed shake offsets to zero.
        let mut g3 = Gen3SubsystemState::default();
        assert!((g3.camera.aspect - 1280.0 / 720.0).abs() < 1e-4);
        g3.camera_shake_start = [0.0; 3];
        g3.camera_shake_target = [0.2, -0.1, 0.0];
        g3.camera_shake_elapsed = 0.0;
        g3.camera_shake_duration = 0.05;
        g3.update_camera(0.05);
        assert!((g3.camera_shake_offset[0] - 0.2).abs() < 1e-4);
        for _ in 0..30 {
            g3.update_camera(0.1);
        }
        assert_eq!(g3.camera_shake_offset, [0.0; 3]);
        assert_eq!(g3.camera_shake_target, [0.0; 3]);
    }

    #[test]
    fn reset_transient_overlays_restores_window_and_clears_banners() {
        let mut st = SceneState {
            banner_text: Some("Banner".into()),
            banner_remaining_secs: 2.0,
            ois_active: true,
            window_open: false,
            window_alpha: 0.0,
            map_overlay_active: true,
            ..Default::default()
        };
        st.map_event_labels.push("Pin".into());
        st.active_speaker_slots.push(3);
        st.reset_transient_overlays();
        assert!(st.banner_text.is_none());
        assert_eq!(st.banner_remaining_secs, 0.0);
        assert!(!st.ois_active);
        assert!(!st.map_overlay_active);
        assert!(st.map_event_labels.is_empty());
        assert!(st.active_speaker_slots.is_empty());
        assert!(st.window_open);
        assert!((st.window_alpha - 1.0).abs() < 1e-5);
    }
}
