use crate::assets::ResolvedGimAsset;
use crate::portrait::smoothstep01;
use crate::profile::{PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH};
use ogw_gfx::ColorFilterKind;
use ogw_gfx::DecodedGim;
use ogw_gfx::TransitionKind;
use ogw_script::LayerImageCmd;
use ogw_script::LayerSlot;
use ogw_vfs::EngineGeneration;
use std::sync::Arc;

/// Source UV rect for a full-screen image layer texture. Toradora/Ookami 512×272 GIMs
/// (and proportional padded multiples such as 1024×544 or 2048×1088) store left-aligned
/// 480×272 artwork followed by right-edge padding; sampling the left `480/512` of the
/// texture avoids squishing the art and showing an edge strip.
pub(crate) fn layer_source_uv(img: &DecodedGim) -> [f32; 4] {
    if img.width >= 512 && img.height >= 272 && (img.width as u64) * 17 == (img.height as u64) * 32
    {
        [0.0, 0.0, PSP_VIRTUAL_WIDTH as f32 / 512.0, 1.0]
    } else {
        [0.0, 0.0, 1.0, 1.0]
    }
}

/// Generation-aware source UV rect for background/CG layers.
/// Gen 1.0 (`data/bg/*.gim`) stores taller-than-16:9 scrollable canvases inside 512×512
/// textures (e.g. `512×399`, `512×352`, `512×318` after bottom-padding crop). When drawn
/// full-screen onto `480×272`, center-crop vertically to preserve texel aspect ratio.
pub(crate) fn layer_source_uv_for_generation(
    generation: EngineGeneration,
    img: &DecodedGim,
) -> [f32; 4] {
    if generation == EngineGeneration::Gen1_0
        && img.width >= 512
        && img.height > PSP_VIRTUAL_HEIGHT
        && (img.width as u64) * 17 < (img.height as u64) * 32
    {
        let visible_h = (img.width as f32) * (PSP_VIRTUAL_HEIGHT as f32 / PSP_VIRTUAL_WIDTH as f32);
        let v_span = (visible_h / img.height as f32).clamp(0.0, 1.0);
        let v0 = (1.0 - v_span) * 0.5;
        [0.0, v0, 1.0, v0 + v_span]
    } else {
        layer_source_uv(img)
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

    pub fn is_animating(&self) -> bool {
        self.alpha_duration > 0.0
    }

    /// Whether this layer is currently visible enough to draw or actively fading in.
    pub fn is_visible_or_fading_in(&self) -> bool {
        self.visible && (self.alpha > 0.001 || (self.alpha_duration > 0.0 && self.alpha_to > 0.001))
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

    pub fn is_fading(&self) -> bool {
        self.alpha_duration > 0.0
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

    pub fn is_fading(&self) -> bool {
        self.fade_speed > 0.0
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

    pub fn is_animating(&self) -> bool {
        self.pan_duration > 0.0 || self.shake_remaining > 0.0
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
