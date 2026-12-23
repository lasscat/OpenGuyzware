use std::sync::Arc;

use ogw_gfx::DecodedGim;
use serde::{Deserialize, Serialize};

use crate::profile::{PortraitActor, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH};

/// Static-sprite `PortraitActor` implementation backed by `image_charactor/*.gim` GPDA bundles
/// (used in Milestone 3 ahead of Milestone 4 Live2D 1.x and Milestone 5 MotionPortrait).
#[derive(Debug, Clone)]
pub struct StaticSpritePortrait {
    pub slot: u16,
    pub asset_path: Option<String>,
    /// Decoded GIM layers from `image_charactor[slot]` (layer 0 = base body; layers 1.. = expressions/overlays).
    pub layers: Option<Arc<Vec<DecodedGim>>>,
    /// Virtual PSP X position (anchor center X in `480×272` space).
    pub x: f32,
    /// Virtual PSP Y position (top/anchor Y in `480×272` space).
    pub y: f32,
    /// Uniform scale multiplier (`1.0` = 100%).
    pub scale: f32,
    /// Current opacity (`0.0..=1.0`).
    pub alpha: f32,
    pub visible: bool,
    pub expression_id: u32,
    pub pose_id: u32,
    /// Current normalized mouth openness (`0.0..=1.0`) driven by `VoicePack` `.wav.vol` or PCM RMS.
    pub mouth_open: f32,
    pub active_motion: Option<String>,
    pub motion_looping: bool,

    // Smooth position tween (`OP 502`)
    move_from: (f32, f32),
    move_to: (f32, f32),
    move_elapsed: f32,
    move_duration: f32,

    // Smooth alpha fade (`OP 500` / `OP 507`)
    alpha_from: f32,
    alpha_to: f32,
    alpha_elapsed: f32,
    alpha_duration: f32,
    hide_on_fade_complete: bool,
}

/// Compact serializable portrait snapshot for save-game persistence.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedPortraitState {
    pub slot: u16,
    pub x: f32,
    pub y: f32,
    pub scale: f32,
    pub alpha: f32,
    pub visible: bool,
    pub expression_id: u32,
    pub pose_id: u32,
}

impl StaticSpritePortrait {
    pub fn new(slot: u16) -> Self {
        Self {
            slot,
            asset_path: None,
            layers: None,
            x: PSP_VIRTUAL_WIDTH as f32 * 0.5,
            y: 0.0,
            scale: 1.0,
            alpha: 0.0,
            visible: false,
            expression_id: 0,
            pose_id: 0,
            mouth_open: 0.0,
            active_motion: None,
            motion_looping: false,
            move_from: (PSP_VIRTUAL_WIDTH as f32 * 0.5, 0.0),
            move_to: (PSP_VIRTUAL_WIDTH as f32 * 0.5, 0.0),
            move_elapsed: 0.0,
            move_duration: 0.0,
            alpha_from: 0.0,
            alpha_to: 0.0,
            alpha_elapsed: 0.0,
            alpha_duration: 0.0,
            hide_on_fade_complete: false,
        }
    }

    /// Attaches decoded `image_charactor` GIM layer data to this portrait slot.
    pub fn set_asset(&mut self, path: String, layers: Arc<Vec<DecodedGim>>) {
        self.asset_path = Some(path);
        self.layers = Some(layers);
    }

    /// Starts a show/fade transition (`OP 500`).
    pub fn show(&mut self, alpha_from: u32, alpha_to: u32, duration_ms: u32) {
        let from = (alpha_from as f32 / 255.0).clamp(0.0, 1.0);
        let to = (alpha_to as f32 / 255.0).clamp(0.0, 1.0);
        self.visible = from > 0.0 || to > 0.0;
        self.hide_on_fade_complete = to <= 0.001;
        if duration_ms == 0 {
            self.alpha = to;
            self.alpha_from = to;
            self.alpha_to = to;
            self.alpha_elapsed = 0.0;
            self.alpha_duration = 0.0;
            if self.hide_on_fade_complete {
                self.visible = false;
            }
        } else {
            self.alpha = from;
            self.alpha_from = from;
            self.alpha_to = to;
            self.alpha_elapsed = 0.0;
            self.alpha_duration = duration_ms as f32 / 1000.0;
        }
    }

    /// Immediately positions the portrait in virtual `480×272` PSP space (`OP 501`).
    pub fn set_position(&mut self, x: f32, y: f32) {
        self.x = x;
        self.y = y;
        self.move_from = (x, y);
        self.move_to = (x, y);
        self.move_elapsed = 0.0;
        self.move_duration = 0.0;
    }

    /// Smoothly moves the portrait to `(x, y)` over `duration_ms` (`OP 502`).
    pub fn move_to(&mut self, x: f32, y: f32, duration_ms: u32) {
        if duration_ms == 0 {
            self.set_position(x, y);
        } else {
            self.move_from = (self.x, self.y);
            self.move_to = (x, y);
            self.move_elapsed = 0.0;
            self.move_duration = duration_ms as f32 / 1000.0;
        }
    }

    /// Sets portrait scale (`OP 503`). Note Gen 2.x emits `scale_pct == 0` for default 100% scale.
    pub fn set_scale_pct(&mut self, scale_pct: u16) {
        self.scale = if scale_pct == 0 {
            1.0
        } else {
            (f32::from(scale_pct) / 100.0).clamp(0.1, 4.0)
        };
    }

    /// Immediately hides the portrait (`OP 506`).
    pub fn hide(&mut self) {
        self.alpha = 0.0;
        self.alpha_duration = 0.0;
        self.visible = false;
        self.mouth_open = 0.0;
    }

    /// Fades out the portrait over `duration_ms` (`OP 507`).
    pub fn fade_out(&mut self, duration_ms: u32) {
        self.show((self.alpha * 255.0).round() as u32, 0, duration_ms);
    }

    /// Selects the active sub-layer indices inside the GPDA bundle for rendering:
    /// always draws layer 0 (base body), plus an optional expression/mouth overlay layer if present.
    pub fn active_layer_indices(&self) -> Vec<usize> {
        let Some(ref layers) = self.layers else {
            return Vec::new();
        };
        if layers.is_empty() {
            return Vec::new();
        }
        let mut out = vec![0usize];
        if layers.len() > 1 {
            // Pick expression overlay layer when available; alternate slightly on mouth open if a second mouth layer exists.
            let base_expr = (self.expression_id as usize).min(layers.len() - 1);
            let expr_layer = if base_expr == 0 { 1 } else { base_expr };
            let mouth_offset = usize::from(self.mouth_open > 0.45);
            let candidate = (expr_layer + mouth_offset).min(layers.len() - 1);
            if candidate != 0 {
                out.push(candidate);
            }
        }
        out
    }

    /// Computes the destination rectangle `[x, y, w, h]` in virtual `480×272` PSP coordinates
    /// for a sprite layer of `(img_w, img_h)` pixels.
    pub fn dest_rect_virtual(&self, img_w: u32, img_h: u32) -> [f32; 4] {
        // Fit portraits cleanly inside the 480x272 virtual canvas while respecting `x`, `y`, and `scale`.
        let w = img_w as f32 * self.scale;
        let h = img_h as f32 * self.scale;
        let left = self.x - w * 0.5;
        // Anchor near bottom/y offset so large character bust sprites align cleanly above the bottom edge.
        let top = if h > PSP_VIRTUAL_HEIGHT as f32 {
            (PSP_VIRTUAL_HEIGHT as f32 - h) + self.y
        } else {
            self.y
        };
        [left, top, w, h]
    }

    pub fn to_saved(&self) -> SavedPortraitState {
        SavedPortraitState {
            slot: self.slot,
            x: self.x,
            y: self.y,
            scale: self.scale,
            alpha: self.alpha,
            visible: self.visible,
            expression_id: self.expression_id,
            pose_id: self.pose_id,
        }
    }

    pub fn from_saved(saved: &SavedPortraitState) -> Self {
        let mut p = Self::new(saved.slot);
        p.x = saved.x;
        p.y = saved.y;
        p.scale = saved.scale;
        p.alpha = saved.alpha;
        p.visible = saved.visible;
        p.expression_id = saved.expression_id;
        p.pose_id = saved.pose_id;
        p
    }
}

impl PortraitActor for StaticSpritePortrait {
    fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);

        if self.move_duration > 0.0 {
            self.move_elapsed += dt;
            let t = (self.move_elapsed / self.move_duration).clamp(0.0, 1.0);
            self.x = self.move_from.0 + (self.move_to.0 - self.move_from.0) * t;
            self.y = self.move_from.1 + (self.move_to.1 - self.move_from.1) * t;
            if t >= 1.0 {
                self.move_duration = 0.0;
            }
        }

        if self.alpha_duration > 0.0 {
            self.alpha_elapsed += dt;
            let t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if t >= 1.0 {
                self.alpha_duration = 0.0;
                if self.hide_on_fade_complete {
                    self.visible = false;
                }
            }
        }
    }

    fn set_mouth_open(&mut self, value: f32) {
        self.mouth_open = value.clamp(0.0, 1.0);
    }

    fn set_expression(&mut self, expression_id: &str) {
        if let Ok(parsed) = expression_id.parse::<u32>() {
            self.expression_id = parsed;
        }
    }

    fn play_motion(&mut self, motion_name: &str, looping: bool) {
        self.active_motion = Some(motion_name.to_string());
        self.motion_looping = looping;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolates_portrait_fade_move_and_lip_sync() {
        let mut p = StaticSpritePortrait::new(28);
        p.set_position(120.0, 10.0);
        p.set_scale_pct(0);
        assert_eq!(p.scale, 1.0);
        p.set_scale_pct(75);
        assert!((p.scale - 0.75).abs() < 1e-5);

        p.show(0, 255, 500);
        p.move_to(240.0, 20.0, 500);
        p.update(0.25);
        assert!(p.visible);
        assert!((p.alpha - 0.5).abs() < 0.02);
        assert!((p.x - 180.0).abs() < 0.5);
        assert!((p.y - 15.0).abs() < 0.5);

        p.set_mouth_open(0.8);
        assert!((p.mouth_open - 0.8).abs() < 1e-5);
        p.set_expression("3");
        assert_eq!(p.expression_id, 3);
        p.play_motion("idle", true);
        assert_eq!(p.active_motion.as_deref(), Some("idle"));

        p.update(0.25);
        assert!((p.alpha - 1.0).abs() < 1e-5);
        assert!((p.x - 240.0).abs() < 1e-5);

        p.fade_out(200);
        p.update(0.25);
        assert!(!p.visible);
        assert_eq!(p.alpha, 0.0);
    }
}
