use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use ogw_gfx::DecodedGim;
use ogw_live2d::{
    DrawMesh, ExpressionPreset, Live2dModelInstance, MocModel, MotionClip, OisHintKind,
};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmotClip, MotionPortraitInstance, MpBundleAssets, RenderMesh,
};
use ogw_script::TopicMenuOption;
use serde::{Deserialize, Serialize};

use crate::profile::{PortraitActor, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH};

/// Smoothstep ease-in-out curve (`3t^2 - 2t^3`) clamped to `[0, 1]`.
#[inline]
pub(crate) fn smoothstep01(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Per-expression layer indices for the three eye/blink frames (open, half, closed)
/// and the three mouth lip-sync frames (closed, half, open).
#[derive(Debug, Clone, PartialEq)]
pub struct ExpressionFrameLayers {
    pub face: [usize; 3],
    pub mouth: [usize; 3],
}

/// Parsed placement metadata for a Gen 1.1 GPDA layered character sprite bundle
/// (`image_charactor/*.gim`, e.g. *Toradora! Portable!* `TA_A1`): base body GIM plus
/// expression-indexed pre-cropped face/blink + mouth frame layers.
#[derive(Debug, Clone, PartialEq)]
pub struct SpriteSheetLayout {
    /// Logical portrait canvas size in native sprite pixels (e.g. `[264.0, 512.0]`).
    pub canvas_size: [f32; 2],
    /// Base body destination rect inside the logical canvas `[x, y, w, h]`.
    pub base_rect: [f32; 4],
    /// Face/blink frame destination rect inside the logical canvas.
    pub face_rect: [f32; 4],
    /// Mouth frame destination rect inside the logical canvas.
    pub mouth_rect: [f32; 4],
    /// Optional anchor origin `[origin_x, origin_y]` inside the logical canvas (e.g. `.sup`
    /// stand-up sprites anchor bottom-center at `(x, y)` and cut-ins anchor at their center).
    /// When `None`, defaults to horizontal-center, top-aligned `[canvas_size[0] * 0.5, 0.0]`.
    pub origin: Option<[f32; 2]>,
    /// `OP 504` expression id -> pre-cropped frame layers.
    pub expression_layers: BTreeMap<u32, ExpressionFrameLayers>,
    /// Fallback expression id when the requested expression id is absent.
    pub default_expression: u32,
}

/// Single 2D sprite layer to draw for a `StaticSpritePortrait`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PortraitRenderPart {
    pub layer_index: usize,
    /// Normalized top-down source UV rect `[u0, v0, u1, v1]`.
    pub src_uv: [f32; 4],
    /// Destination rect `[x, y, w, h]` in virtual `480×272` space.
    pub dest_rect: [f32; 4],
}

/// Flattened single-texture draw descriptor for a multi-layer `StaticSpritePortrait`.
///
/// Layered character sprites (Toradora face/mouth expression sheets, BustUp bundles, etc.)
/// are composited at full opacity into one native-resolution RGBA image before portrait
/// opacity is applied, preventing overlapping patch borders from double-blending during fades.
#[derive(Debug, Clone)]
pub struct ComposedPortraitSprite {
    /// Stable cache key suffix identifying the exact active layer stack (e.g. `"c_0_19_22"`).
    pub key_suffix: String,
    pub image: Arc<DecodedGim>,
    /// Normalized top-down source UV rect `[u0, v0, u1, v1]`.
    pub src_uv: [f32; 4],
    /// Destination rect `[x, y, w, h]` in virtual `480×272` space.
    pub dest_rect: [f32; 4],
}

#[derive(Debug, Clone)]
struct ComposedSpriteCache {
    layer_indices: Vec<usize>,
    image: Arc<DecodedGim>,
}

type CompositePlan = (Vec<(usize, i32, i32, u32, u32)>, u32, u32, [f32; 4]);

/// Static-sprite `PortraitActor` implementation backed by `image_charactor/*.gim` GPDA bundles
/// (Toradora layered expression sheets, Gen 1.0 loose bust sprites, and fallback 2D sprites).
#[derive(Debug, Clone)]
pub struct StaticSpritePortrait {
    pub slot: u16,
    pub asset_path: Option<String>,
    /// Decoded GIM layers from `image_charactor[slot]` (layer 0 = base body; layers 1.. = expression sheets).
    pub layers: Option<Arc<Vec<DecodedGim>>>,
    /// Optional layered-sheet placement metadata (Toradora GPDA character bundles).
    pub layout: Option<Arc<SpriteSheetLayout>>,
    /// Original native PSP pixel size `[width, height]` when a standalone HD PNG overrides a portrait.
    pub logical_size: Option<[u32; 2]>,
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
    slid_offscreen: bool,

    // Smooth alpha fade (`OP 500` / `OP 507`)
    alpha_from: f32,
    alpha_to: f32,
    alpha_elapsed: f32,
    alpha_duration: f32,
    hide_on_fade_complete: bool,

    // Subtle automatic eye-blink cycle for layered expression sheets.
    elapsed_secs: f32,
    blink_next_secs: f32,
    blink_active: bool,
    blink_elapsed: f32,

    // Cached full-opacity composite of active multi-layer parts (invalidated on layer change).
    composed_cache: Option<ComposedSpriteCache>,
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_path: Option<String>,
}

impl StaticSpritePortrait {
    pub fn new(slot: u16) -> Self {
        Self {
            slot,
            asset_path: None,
            layers: None,
            layout: None,
            logical_size: None,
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
            slid_offscreen: false,
            alpha_from: 0.0,
            alpha_to: 0.0,
            alpha_elapsed: 0.0,
            alpha_duration: 0.0,
            hide_on_fade_complete: false,
            elapsed_secs: 0.0,
            blink_next_secs: 2.6,
            blink_active: false,
            blink_elapsed: 0.0,
            composed_cache: None,
        }
    }

    /// Attaches decoded `image_charactor` GIM layer data to this portrait slot.
    pub fn set_asset(&mut self, path: String, layers: Arc<Vec<DecodedGim>>) {
        self.asset_path = Some(path);
        self.layers = Some(layers);
        self.layout = None;
        self.logical_size = None;
        self.composed_cache = None;
    }

    /// Attaches decoded `image_charactor` GIM layer data plus optional layered-sheet metadata.
    pub fn set_asset_with_layout(
        &mut self,
        path: String,
        layers: Arc<Vec<DecodedGim>>,
        layout: Option<Arc<SpriteSheetLayout>>,
    ) {
        self.asset_path = Some(path);
        self.layers = Some(layers);
        self.layout = layout;
        self.logical_size = None;
        self.composed_cache = None;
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
        self.slid_offscreen = false;
    }

    /// Smoothly moves the portrait to `(x, y)` over `duration_ms` (`OP 502`).
    pub fn move_to(&mut self, x: f32, y: f32, duration_ms: u32) {
        if duration_ms == 0 {
            self.set_position(x, y);
        } else {
            let src_onscreen =
                (-240.0..=720.0).contains(&self.x) && (-240.0..=720.0).contains(&self.y);
            let dst_onscreen = (-240.0..=720.0).contains(&x) && (-240.0..=720.0).contains(&y);
            let dst_reasonable_wing =
                (-1000.0..=1500.0).contains(&x) && (-1000.0..=1500.0).contains(&y);
            self.slid_offscreen = src_onscreen && !dst_onscreen && dst_reasonable_wing;
            self.move_from = (self.x, self.y);
            self.move_to = (x, y);
            self.move_elapsed = 0.0;
            self.move_duration = duration_ms as f32 / 1000.0;
        }
    }

    /// Returns `true` while this portrait has an active move/fade tween, lip-sync, or blinking expression sheet.
    pub fn is_animating(&self) -> bool {
        self.move_duration > 0.0
            || self.alpha_duration > 0.0
            || (self.visible && self.mouth_open > 0.01)
            || (self.visible && self.layout.is_some())
    }

    /// Returns `true` when this portrait is legitimately offscreen as part of an active
    /// slide-in tween heading onscreen or an intentional slide-out exit tween.
    pub fn is_intentional_offscreen_tween(&self) -> bool {
        let dst_onscreen = (-240.0..=720.0).contains(&self.move_to.0)
            && (-240.0..=720.0).contains(&self.move_to.1);
        if self.move_duration > 0.0 && dst_onscreen {
            return true;
        }
        self.slid_offscreen
            && (-1000.0..=1500.0).contains(&self.x)
            && (-1000.0..=1500.0).contains(&self.y)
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
    /// for a sprite layer of `(img_w, img_h)` pixels, honoring [`Self::logical_size`] when a
    /// standalone HD PNG replaces a native-resolution portrait.
    pub fn dest_rect_virtual(&self, img_w: u32, img_h: u32) -> [f32; 4] {
        let (logical_w, logical_h) = self.logical_size.map_or((img_w, img_h), |[w, h]| (w, h));
        // Fit portraits cleanly inside the 480x272 virtual canvas while respecting `x`, `y`, and `scale`.
        let w = logical_w as f32 * self.scale;
        let h = logical_h as f32 * self.scale;
        let left = self.x - w * 0.5;
        // Anchor near bottom/y offset so large character bust sprites align cleanly above the bottom edge.
        let top = if h > PSP_VIRTUAL_HEIGHT as f32 {
            (PSP_VIRTUAL_HEIGHT as f32 - h) + self.y
        } else {
            self.y
        };
        [left, top, w, h]
    }

    /// Selects the face/blink row (0 = open, 1 = half-closed, 2 = closed) for layered sheets.
    fn current_face_row(&self) -> usize {
        if self.blink_active {
            let t = (self.blink_elapsed / 0.16).clamp(0.0, 1.0);
            if !(0.28..=0.72).contains(&t) {
                1
            } else {
                2
            }
        } else {
            0
        }
    }

    /// Resolves the active `(face_layer, mouth_layer)` indices for a `SpriteSheetLayout`.
    fn active_layout_overlay_layers(
        &self,
        layout: &SpriteSheetLayout,
        layer_count: usize,
    ) -> (Option<usize>, Option<usize>) {
        let expr_frames = layout
            .expression_layers
            .get(&self.expression_id)
            .or_else(|| layout.expression_layers.get(&layout.default_expression))
            .or_else(|| layout.expression_layers.values().next());
        let Some(frames) = expr_frames else {
            return (None, None);
        };
        let face_row = self.current_face_row();
        let mouth_row = if self.mouth_open >= 0.60 {
            2
        } else if self.mouth_open >= 0.20 {
            1
        } else {
            0
        };
        let face_layer = frames
            .face
            .get(face_row)
            .copied()
            .filter(|&idx| idx < layer_count);
        let mouth_layer = frames
            .mouth
            .get(mouth_row)
            .copied()
            .filter(|&idx| idx < layer_count);
        (face_layer, mouth_layer)
    }

    /// Builds the ordered list of sub-rect sprite draws for this portrait.
    ///
    /// Gen 1.1 layered `image_charactor` bundles (Toradora) compose the cropped base body,
    /// the selected expression sheet's eye/blink frame aligned onto `face_rect`, and its
    /// lip-sync mouth frame aligned onto `mouth_rect`. Legacy single-image layers keep the
    /// previous full-image stacking behavior.
    pub fn render_parts(&self) -> Vec<PortraitRenderPart> {
        let Some(ref layers) = self.layers else {
            return Vec::new();
        };
        if layers.is_empty() {
            return Vec::new();
        }
        let Some(ref layout) = self.layout else {
            return self
                .active_layer_indices()
                .into_iter()
                .filter_map(|layer_index| {
                    let img = layers.get(layer_index)?;
                    Some(PortraitRenderPart {
                        layer_index,
                        src_uv: [0.0, 0.0, 1.0, 1.0],
                        dest_rect: self.dest_rect_virtual(img.width, img.height),
                    })
                })
                .collect();
        };

        let [cw, ch] = layout.canvas_size;
        if !(cw > 1.0 && ch > 1.0 && self.scale > 0.0) {
            return Vec::new();
        }
        let scale = self.scale;
        let [origin_x, origin_y] = match layout.origin {
            Some([ox, oy]) => [self.x - ox * scale, self.y - oy * scale],
            None => [self.x - cw * scale * 0.5, self.y],
        };
        let map_rect = |r: [f32; 4]| -> [f32; 4] {
            [
                origin_x + r[0] * scale,
                origin_y + r[1] * scale,
                r[2] * scale,
                r[3] * scale,
            ]
        };

        let mut parts = Vec::with_capacity(3);
        // Layer 0 is the base body pre-cropped to `base_rect`; every face/mouth frame is
        // pre-cropped to its own uniquely sized texture as well. Sampling full `0..1` UVs
        // with ClampToEdge avoids bilinear bleed from neighboring atlas frames/transparency,
        // which otherwise shows up as seam lines/cutouts at the patch boundaries.
        if !layers.is_empty() {
            parts.push(PortraitRenderPart {
                layer_index: 0,
                src_uv: [0.0, 0.0, 1.0, 1.0],
                dest_rect: map_rect(layout.base_rect),
            });
        }

        let (face_layer, mouth_layer) = self.active_layout_overlay_layers(layout, layers.len());
        if let Some(face_layer) = face_layer {
            parts.push(PortraitRenderPart {
                layer_index: face_layer,
                src_uv: [0.0, 0.0, 1.0, 1.0],
                dest_rect: map_rect(layout.face_rect),
            });
        }
        if let Some(mouth_layer) = mouth_layer {
            parts.push(PortraitRenderPart {
                layer_index: mouth_layer,
                src_uv: [0.0, 0.0, 1.0, 1.0],
                dest_rect: map_rect(layout.mouth_rect),
            });
        }

        parts
    }

    /// Computes native-pixel layer placements when this portrait has 2+ overlapping layers
    /// that should be flattened at full opacity before applying `self.alpha`.
    fn active_composite_plan(&self) -> Option<CompositePlan> {
        let layers = self.layers.as_ref()?;
        if layers.len() < 2 {
            return None;
        }
        if let Some(ref layout) = self.layout {
            let [cw, ch] = layout.canvas_size;
            if !(cw > 1.0 && ch > 1.0 && self.scale > 0.0) {
                return None;
            }
            let mut raw_placements = Vec::with_capacity(3);
            raw_placements.push((0, layout.base_rect));
            let (face_layer, mouth_layer) = self.active_layout_overlay_layers(layout, layers.len());
            if let Some(face_layer) = face_layer {
                raw_placements.push((face_layer, layout.face_rect));
            }
            if let Some(mouth_layer) = mouth_layer {
                raw_placements.push((mouth_layer, layout.mouth_rect));
            }
            if raw_placements.len() < 2 {
                return None;
            }
            let mut max_ratio = 1.0f32;
            for &(idx, rect) in &raw_placements {
                if let Some(layer) = layers.get(idx) {
                    if rect[2] > 0.0 {
                        max_ratio = max_ratio.max(layer.width as f32 / rect[2]);
                    }
                    if rect[3] > 0.0 {
                        max_ratio = max_ratio.max(layer.height as f32 / rect[3]);
                    }
                }
            }
            let max_dim = cw.max(ch).max(1.0);
            let scale_factor = max_ratio.min((4096.0 / max_dim).max(1.0));
            let canvas_w = (cw * scale_factor).round().clamp(1.0, 4096.0) as u32;
            let canvas_h = (ch * scale_factor).round().clamp(1.0, 4096.0) as u32;
            let placements = raw_placements
                .into_iter()
                .map(|(idx, r)| {
                    (
                        idx,
                        (r[0] * scale_factor).round() as i32,
                        (r[1] * scale_factor).round() as i32,
                        (r[2] * scale_factor).round().max(1.0) as u32,
                        (r[3] * scale_factor).round().max(1.0) as u32,
                    )
                })
                .collect();
            let w = cw * self.scale;
            let h = ch * self.scale;
            let [origin_x, origin_y] = match layout.origin {
                Some([ox, oy]) => [self.x - ox * self.scale, self.y - oy * self.scale],
                None => [self.x - w * 0.5, self.y],
            };
            let dest_rect = [origin_x, origin_y, w, h];
            return Some((placements, canvas_w, canvas_h, dest_rect));
        }

        let active = self.active_layer_indices();
        if active.len() < 2 {
            return None;
        }
        let base = layers.get(active[0])?;
        if base.width == 0 || base.height == 0 {
            return None;
        }
        if !active.iter().all(|&idx| {
            layers
                .get(idx)
                .is_some_and(|l| l.width == base.width && l.height == base.height)
        }) {
            return None;
        }
        let placements = active
            .into_iter()
            .map(|idx| (idx, 0, 0, base.width, base.height))
            .collect();
        let dest_rect = self.dest_rect_virtual(base.width, base.height);
        Some((placements, base.width, base.height, dest_rect))
    }

    /// Returns a cached (or freshly composited) single-texture sprite flattening all active
    /// layers at full opacity, or `None` when this portrait has only a single active layer.
    pub fn composed_sprite_mut(&mut self) -> Option<ComposedPortraitSprite> {
        let (placements, canvas_w, canvas_h, dest_rect) = self.active_composite_plan()?;
        let layer_indices: Vec<usize> = placements.iter().map(|&(idx, _, _, _, _)| idx).collect();
        let image = if let Some(ref cached) = self.composed_cache {
            if cached.layer_indices == layer_indices {
                Arc::clone(&cached.image)
            } else {
                let layers = self.layers.as_ref()?;
                let composed = Arc::new(compose_portrait_layers(
                    layers,
                    &placements,
                    canvas_w,
                    canvas_h,
                ));
                self.composed_cache = Some(ComposedSpriteCache {
                    layer_indices: layer_indices.clone(),
                    image: Arc::clone(&composed),
                });
                composed
            }
        } else {
            let layers = self.layers.as_ref()?;
            let composed = Arc::new(compose_portrait_layers(
                layers,
                &placements,
                canvas_w,
                canvas_h,
            ));
            self.composed_cache = Some(ComposedSpriteCache {
                layer_indices: layer_indices.clone(),
                image: Arc::clone(&composed),
            });
            composed
        };
        Some(ComposedPortraitSprite {
            key_suffix: format_composite_key_suffix(&layer_indices),
            image,
            src_uv: [0.0, 0.0, 1.0, 1.0],
            dest_rect,
        })
    }

    /// Immutable counterpart to [`Self::composed_sprite_mut`]: reuses the cached composite
    /// when fresh, or flattens on demand (used by software thumbnail capture).
    pub fn composed_sprite(&self) -> Option<ComposedPortraitSprite> {
        let (placements, canvas_w, canvas_h, dest_rect) = self.active_composite_plan()?;
        let layer_indices: Vec<usize> = placements.iter().map(|&(idx, _, _, _, _)| idx).collect();
        let image = if let Some(ref cached) = self.composed_cache {
            if cached.layer_indices == layer_indices {
                Arc::clone(&cached.image)
            } else {
                let layers = self.layers.as_ref()?;
                Arc::new(compose_portrait_layers(
                    layers,
                    &placements,
                    canvas_w,
                    canvas_h,
                ))
            }
        } else {
            let layers = self.layers.as_ref()?;
            Arc::new(compose_portrait_layers(
                layers,
                &placements,
                canvas_w,
                canvas_h,
            ))
        };
        Some(ComposedPortraitSprite {
            key_suffix: format_composite_key_suffix(&layer_indices),
            image,
            src_uv: [0.0, 0.0, 1.0, 1.0],
            dest_rect,
        })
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
            asset_path: self.asset_path.clone(),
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
        p.asset_path = saved.asset_path.clone();
        p
    }
}

fn format_composite_key_suffix(indices: &[usize]) -> String {
    let mut out = String::from("c");
    for &idx in indices {
        use std::fmt::Write;
        let _ = write!(out, "_{idx}");
    }
    out
}

fn compose_portrait_layers(
    layers: &[DecodedGim],
    placements: &[(usize, i32, i32, u32, u32)],
    canvas_w: u32,
    canvas_h: u32,
) -> DecodedGim {
    let cw = canvas_w.max(1);
    let ch = canvas_h.max(1);
    let base_meta = placements
        .first()
        .and_then(|&(idx, _, _, _, _)| layers.get(idx))
        .unwrap_or(&layers[0]);

    let (mut rgba, start_idx) = match placements.first() {
        Some(&(idx, 0, 0, dst_w, dst_h))
            if dst_w == cw
                && dst_h == ch
                && layers.get(idx).is_some_and(|l| {
                    l.width == cw
                        && l.height == ch
                        && l.rgba.len() == (cw as usize) * (ch as usize) * 4
                }) =>
        {
            (layers[idx].rgba.clone(), 1)
        }
        _ => (vec![0u8; (cw as usize) * (ch as usize) * 4], 0),
    };

    for &(idx, off_x, off_y, dst_w, dst_h) in &placements[start_idx..] {
        if let Some(src) = layers.get(idx) {
            if src.width == dst_w && src.height == dst_h {
                alpha_blend_over(&mut rgba, cw, ch, src, off_x, off_y);
            } else {
                let scaled = resize_gim_bilinear(src, dst_w, dst_h);
                alpha_blend_over(&mut rgba, cw, ch, &scaled, off_x, off_y);
            }
        }
    }

    DecodedGim {
        width: cw,
        height: ch,
        rgba,
        pixel_format: base_meta.pixel_format,
        swizzled: false,
        file_info: base_meta.file_info.clone(),
    }
}

fn resize_gim_bilinear(src: &DecodedGim, dst_w: u32, dst_h: u32) -> DecodedGim {
    let sw = src.width.max(1);
    let sh = src.height.max(1);
    let dw = dst_w.max(1);
    let dh = dst_h.max(1);
    if sw == dw && sh == dh {
        return src.clone();
    }
    let mut out = vec![0u8; (dw as usize) * (dh as usize) * 4];
    let sample = |x: u32, y: u32| -> [f32; 4] {
        let cx = x.min(sw - 1) as usize;
        let cy = y.min(sh - 1) as usize;
        let i = (cy * (sw as usize) + cx) * 4;
        if i + 3 >= src.rgba.len() {
            return [0.0; 4];
        }
        let a = f32::from(src.rgba[i + 3]) / 255.0;
        [
            f32::from(src.rgba[i]) / 255.0 * a,
            f32::from(src.rgba[i + 1]) / 255.0 * a,
            f32::from(src.rgba[i + 2]) / 255.0 * a,
            a,
        ]
    };
    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;
    for dy in 0..dh {
        let sy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = sy.floor() as u32;
        let y1 = (y0 + 1).min(sh - 1);
        let fy = sy - y0 as f32;
        for dx in 0..dw {
            let sx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = sx.floor() as u32;
            let x1 = (x0 + 1).min(sw - 1);
            let fx = sx - x0 as f32;
            let p00 = sample(x0, y0);
            let p10 = sample(x1, y0);
            let p01 = sample(x0, y1);
            let p11 = sample(x1, y1);
            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;
            let a = p00[3] * w00 + p10[3] * w10 + p01[3] * w01 + p11[3] * w11;
            let di = ((dy as usize) * (dw as usize) + (dx as usize)) * 4;
            if a > f32::EPSILON {
                for c in 0..3 {
                    let pm = p00[c] * w00 + p10[c] * w10 + p01[c] * w01 + p11[c] * w11;
                    out[di + c] = ((pm / a) * 255.0).round().clamp(0.0, 255.0) as u8;
                }
                out[di + 3] = (a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    DecodedGim {
        width: dw,
        height: dh,
        rgba: out,
        pixel_format: src.pixel_format,
        swizzled: false,
        file_info: src.file_info.clone(),
    }
}

fn alpha_blend_over(
    dst: &mut [u8],
    dst_w: u32,
    dst_h: u32,
    src: &DecodedGim,
    off_x: i32,
    off_y: i32,
) {
    let dw = dst_w as i32;
    let dh = dst_h as i32;
    let sw = src.width as i32;
    let sh = src.height as i32;
    let src_rgba = &src.rgba;

    for sy in 0..sh {
        let dy = sy + off_y;
        if dy < 0 || dy >= dh {
            continue;
        }
        for sx in 0..sw {
            let dx = sx + off_x;
            if dx < 0 || dx >= dw {
                continue;
            }
            let si = ((sy as usize) * (src.width as usize) + (sx as usize)) * 4;
            if si + 3 >= src_rgba.len() {
                continue;
            }
            let sa = src_rgba[si + 3];
            if sa == 0 {
                continue;
            }
            let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            if sa == 255 {
                dst[di..di + 4].copy_from_slice(&src_rgba[si..si + 4]);
                continue;
            }
            let sa_f = f32::from(sa) / 255.0;
            let da_f = f32::from(dst[di + 3]) / 255.0;
            let inv_sa = 1.0 - sa_f;
            let out_a = sa_f + da_f * inv_sa;
            if out_a <= f32::EPSILON {
                dst[di..di + 4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            for c in 0..3 {
                let sc = f32::from(src_rgba[si + c]) / 255.0;
                let dc = f32::from(dst[di + c]) / 255.0;
                let out_c = (sc * sa_f + dc * da_f * inv_sa) / out_a;
                dst[di + c] = (out_c * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            dst[di + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

impl PortraitActor for StaticSpritePortrait {
    fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        self.elapsed_secs += dt;
        if self.blink_active {
            self.blink_elapsed += dt;
            if self.blink_elapsed >= 0.16 {
                self.blink_active = false;
                self.blink_elapsed = 0.0;
                let h = ((self.elapsed_secs * 13.73).sin() * 43758.547)
                    .fract()
                    .abs();
                self.blink_next_secs = self.elapsed_secs + 2.4 + h * 2.8;
            }
        } else if self.elapsed_secs >= self.blink_next_secs {
            self.blink_active = true;
            self.blink_elapsed = 0.0;
        }

        if self.move_duration > 0.0 {
            self.move_elapsed += dt;
            let raw_t = (self.move_elapsed / self.move_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.x = self.move_from.0 + (self.move_to.0 - self.move_from.0) * t;
            self.y = self.move_from.1 + (self.move_to.1 - self.move_from.1) * t;
            if raw_t >= 1.0 {
                self.move_duration = 0.0;
            }
        }

        if self.alpha_duration > 0.0 {
            self.alpha_elapsed += dt;
            let raw_t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if raw_t >= 1.0 {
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

/// Serializable Live2D portrait snapshot for save-game persistence (`OP 1500`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedLive2dPortraitState {
    pub slot: u32,
    pub model_id: usize,
    pub texture_ids: Vec<usize>,
    pub visible: bool,
    pub character_id: u32,
    pub x: f32,
    pub y: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub pivot_x: f32,
    pub pivot_y: f32,
    pub tint: [f32; 4],
    pub mirror: bool,
    pub expression_id: u32,
    pub expression_weight: f32,
    pub pose_id: u32,
    pub pose_weight: f32,
    pub direction_id: u32,
    pub direction_weight: f32,
    pub hint_id: u32,
    pub blush: bool,
    pub yandere: bool,
    pub idle_motion_id: Option<usize>,
    pub active_motion_id: Option<usize>,
    /// Gen 2.0c `OP 1500 sub=19` special state flag.
    #[serde(default)]
    pub special_state: bool,
    /// Gen 2.0c `OP 1500 sub=22` layer/fade flag.
    #[serde(default)]
    pub layer_flag: u32,
    /// Gen 2.0c `OP 1500 sub=24` RGB tint multiplier.
    #[serde(default = "default_tint_rgb")]
    pub instance_tint_rgb: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_motion_name: Option<String>,
    #[serde(default)]
    pub motion_looping: bool,
}

fn default_tint_rgb() -> [f32; 3] {
    [1.0, 1.0, 1.0]
}

/// Live2D 1.x `PortraitActor` backed by `ogw-live2d::Live2dModelInstance` and `.gim` texture atlases
/// (`OP 1500` in *Oreimo Portable* Gen 2.0 and *Oreimo Tsuzuku* Gen 2.1).
pub struct Live2dPortraitActor {
    pub slot: u32,
    pub model_id: usize,
    pub model_path: String,
    pub texture_ids: Vec<usize>,
    pub texture_paths: Vec<String>,
    pub textures: Vec<Arc<DecodedGim>>,
    pub instance: Live2dModelInstance,
    pub visible: bool,
    pub character_id: u32,
    /// Anchor position `(x, y)` in virtual `480×272` PSP space (`OP 1500 subcmd 12`).
    pub x: f32,
    pub y: f32,
    /// Non-uniform scale `(scale_x, scale_y)` from `.moc` canvas to `480×272` (`OP 1500 subcmd 13`).
    pub scale_x: f32,
    pub scale_y: f32,
    /// Pivot point `(pivot_x, pivot_y)` in `.moc` canvas coordinates (`OP 1500 subcmd 14`).
    pub pivot_x: f32,
    pub pivot_y: f32,
    /// Per-model straight-alpha RGBA tint multiplier (`OP 1500 subcmd 21`).
    pub tint: [f32; 4],
    pub mirror: bool,
    pub two_shot_mode: bool,
    pub expression_id: u32,
    pub expression_weight: f32,
    pub pose_id: u32,
    pub pose_weight: f32,
    pub direction_id: u32,
    pub direction_weight: f32,
    pub hint_id: u32,
    pub blush: bool,
    pub yandere: bool,
    pub idle_motion_id: Option<usize>,
    pub active_motion_id: Option<usize>,
    pub active_motion_name: Option<String>,
    pub motion_looping: bool,
    /// Optional embedded `.lbd` named motion cache (`lowercase_name -> (idx, clip, looping)`).
    pub lbd_motions: HashMap<String, (usize, Arc<MotionClip>, bool)>,

    // Smooth position tween (`OP 1500 subcmd 12` when duration_ms > 0)
    pos_from: (f32, f32),
    pos_to: (f32, f32),
    pos_elapsed: f32,
    pos_duration: f32,
    slid_offscreen: bool,

    // Smooth scale tween (`OP 1500 subcmd 13` when duration_ms > 0)
    scale_from: (f32, f32),
    scale_to: (f32, f32),
    scale_elapsed: f32,
    scale_duration: f32,
}

impl Live2dPortraitActor {
    pub fn new(
        slot: u32,
        model_id: usize,
        model_path: String,
        model: Arc<MocModel>,
        texture_ids: Vec<usize>,
        texture_paths: Vec<String>,
        textures: Vec<Arc<DecodedGim>>,
    ) -> Self {
        let default_pivot_x = model.canvas_width as f32 * 0.5;
        let default_pivot_y = model.canvas_height as f32 * 0.30;
        let instance = Live2dModelInstance::new(model);
        let default_x = PSP_VIRTUAL_WIDTH as f32 * 0.5;
        let default_y = PSP_VIRTUAL_HEIGHT as f32 * 0.32;
        Self {
            slot,
            model_id,
            model_path,
            texture_ids,
            texture_paths,
            textures,
            instance,
            visible: false,
            character_id: 0,
            x: default_x,
            y: default_y,
            scale_x: 0.32,
            scale_y: 0.32,
            pivot_x: default_pivot_x,
            pivot_y: default_pivot_y,
            tint: [1.0, 1.0, 1.0, 1.0],
            mirror: false,
            two_shot_mode: false,
            expression_id: 0,
            expression_weight: 0.0,
            pose_id: 0,
            pose_weight: 0.0,
            direction_id: 0,
            direction_weight: 0.0,
            hint_id: 0,
            blush: false,
            yandere: false,
            idle_motion_id: None,
            active_motion_id: None,
            active_motion_name: None,
            motion_looping: false,
            lbd_motions: HashMap::new(),
            pos_from: (default_x, default_y),
            pos_to: (default_x, default_y),
            pos_elapsed: 0.0,
            pos_duration: 0.0,
            slid_offscreen: false,
            scale_from: (0.32, 0.32),
            scale_to: (0.32, 0.32),
            scale_elapsed: 0.0,
            scale_duration: 0.0,
        }
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    /// Sets or smoothly tweens virtual `480×272` position (`OP 1500 subcmd 12`).
    pub fn set_position(&mut self, x: f32, y: f32, duration_ms: u32) {
        if !x.is_finite() || !y.is_finite() {
            return;
        }
        if duration_ms == 0 {
            self.x = x;
            self.y = y;
            self.pos_from = (x, y);
            self.pos_to = (x, y);
            self.pos_elapsed = 0.0;
            self.pos_duration = 0.0;
            self.slid_offscreen = false;
        } else {
            let src_onscreen =
                (-240.0..=720.0).contains(&self.x) && (-240.0..=720.0).contains(&self.y);
            let dst_onscreen = (-240.0..=720.0).contains(&x) && (-240.0..=720.0).contains(&y);
            let dst_reasonable_wing =
                (-1000.0..=1500.0).contains(&x) && (-1000.0..=1500.0).contains(&y);
            self.slid_offscreen = src_onscreen && !dst_onscreen && dst_reasonable_wing;
            self.pos_from = (self.x, self.y);
            self.pos_to = (x, y);
            self.pos_elapsed = 0.0;
            self.pos_duration = duration_ms as f32 / 1000.0;
        }
    }

    /// Remaining duration of an active position tween in seconds (`0.0` when settled).
    pub fn remaining_pos_duration_secs(&self) -> f32 {
        (self.pos_duration - self.pos_elapsed).max(0.0)
    }

    /// Immediately completes any active position tween, landing at `pos_to`.
    pub fn finish_position_tween(&mut self) {
        if self.pos_duration > 0.0 {
            self.x = self.pos_to.0;
            self.y = self.pos_to.1;
            self.pos_from = self.pos_to;
            self.pos_elapsed = 0.0;
            self.pos_duration = 0.0;
        }
    }

    /// Returns `true` when this actor is legitimately offscreen during a slide-in tween heading
    /// onscreen or after an intentional slide-out exit tween.
    pub fn is_intentional_offscreen_tween(&self) -> bool {
        let dst_onscreen =
            (-240.0..=720.0).contains(&self.pos_to.0) && (-240.0..=720.0).contains(&self.pos_to.1);
        if self.pos_duration > 0.0 && dst_onscreen {
            return true;
        }
        self.slid_offscreen
            && (-1000.0..=1500.0).contains(&self.x)
            && (-1000.0..=1500.0).contains(&self.y)
    }

    /// Sets or smoothly tweens model scale (`OP 1500 subcmd 13`).
    pub fn set_scale(&mut self, sx: f32, sy: f32, duration_ms: u32) {
        if !sx.is_finite() || !sy.is_finite() || sx <= 0.0 || sy <= 0.0 {
            return;
        }
        let sx = sx.clamp(0.05, 4.0);
        let sy = sy.clamp(0.05, 4.0);
        if duration_ms == 0 {
            self.scale_x = sx;
            self.scale_y = sy;
            self.scale_from = (sx, sy);
            self.scale_to = (sx, sy);
            self.scale_elapsed = 0.0;
            self.scale_duration = 0.0;
        } else {
            self.scale_from = (self.scale_x, self.scale_y);
            self.scale_to = (sx, sy);
            self.scale_elapsed = 0.0;
            self.scale_duration = duration_ms as f32 / 1000.0;
        }
    }

    /// Sets the anchor pivot in `.moc` canvas coordinates (`OP 1500 subcmd 14`).
    pub fn set_pivot(&mut self, px: f32, py: f32) {
        if px.is_finite() && py.is_finite() {
            self.pivot_x = px;
            self.pivot_y = py;
        }
    }

    /// Sets per-model RGBA tint from 0..=255 channel values (`OP 1500 subcmd 21`).
    pub fn set_tint_rgba8(&mut self, r: u32, g: u32, b: u32, a: u32) {
        self.tint = [
            (r.min(255) as f32) / 255.0,
            (g.min(255) as f32) / 255.0,
            (b.min(255) as f32) / 255.0,
            (a.min(255) as f32) / 255.0,
        ];
    }

    pub fn set_expression_id(&mut self, expr_id: u32, weight: f32) {
        self.expression_id = expr_id;
        self.expression_weight = weight.clamp(0.0, 1.0);
        self.instance
            .set_expression(ExpressionPreset::from_id(expr_id), self.expression_weight);
    }

    pub fn set_pose_id(&mut self, pose_id: u32, weight: f32) {
        self.pose_id = pose_id;
        self.pose_weight = weight.clamp(0.0, 1.0);
        self.instance.set_pose(pose_id, self.pose_weight);
    }

    pub fn set_direction_id(&mut self, dir_id: u32, weight: f32) {
        self.direction_id = dir_id;
        self.direction_weight = weight.clamp(0.0, 1.0);
        self.instance.set_direction(dir_id, self.direction_weight);
    }

    pub fn set_hint_id(&mut self, hint_id: u32) {
        self.hint_id = hint_id;
        self.instance.set_hint(OisHintKind::from_id(hint_id));
    }

    pub fn set_blush(&mut self, enabled: bool) {
        self.blush = enabled;
        self.instance.set_blush(enabled);
    }

    pub fn set_yandere(&mut self, enabled: bool) {
        self.yandere = enabled;
        self.instance.set_yandere(enabled);
    }

    /// Resets transient expression, pose, direction, hint, blush, yandere, special state,
    /// layer flag, tint, and motion playback (`OP 1500 subcmd 15`).
    pub fn reset_state(&mut self) {
        self.expression_id = 0;
        self.expression_weight = 0.0;
        self.pose_id = 0;
        self.pose_weight = 0.0;
        self.direction_id = 0;
        self.direction_weight = 0.0;
        self.hint_id = 0;
        self.blush = false;
        self.yandere = false;
        self.active_motion_id = None;
        self.active_motion_name = None;
        self.motion_looping = false;
        self.tint = [1.0, 1.0, 1.0, 1.0];
        self.instance.reset_state();
    }

    /// Sets the Gen 2.0c special slot state flag (`OP 1500 subcmd 19`).
    pub fn set_special_state(&mut self, enabled: bool) {
        self.instance.set_special_state(enabled);
    }

    pub fn special_state(&self) -> bool {
        self.instance.special_state()
    }

    /// Sets the Gen 2.0c layer/fade flag (`OP 1500 subcmd 22`).
    pub fn set_layer_flag(&mut self, flag: u32) {
        self.instance.set_layer_flag(flag);
    }

    pub fn layer_flag(&self) -> u32 {
        self.instance.layer_flag()
    }

    /// Sets 8-bit RGB tint with optional transition duration in ms (`OP 1500 subcmd 24`).
    pub fn set_tint_u8(&mut self, r: u8, g: u8, b: u8, duration_ms: u32) {
        self.instance.set_tint_u8(r, g, b, duration_ms);
    }

    /// Returns the combined straight-alpha RGBA tint multiplying `self.tint` (`sub=21`)
    /// with `self.instance.tint_rgb()` (`sub=24`).
    pub fn effective_tint(&self) -> [f32; 4] {
        let ir = self.instance.tint_rgb();
        [
            (self.tint[0] * ir[0]).clamp(0.0, 2.0),
            (self.tint[1] * ir[1]).clamp(0.0, 2.0),
            (self.tint[2] * ir[2]).clamp(0.0, 2.0),
            self.tint[3].clamp(0.0, 1.0),
        ]
    }

    pub fn set_idle_motion_clip(&mut self, motion_id: usize, clip: Arc<MotionClip>) {
        self.idle_motion_id = Some(motion_id);
        self.instance.set_idle_motion(clip);
    }

    pub fn play_motion_clip(
        &mut self,
        motion_id: usize,
        name: String,
        clip: Arc<MotionClip>,
        looping: bool,
    ) {
        self.active_motion_id = Some(motion_id);
        self.active_motion_name = Some(name);
        self.motion_looping = looping;
        self.instance.play_motion(clip, looping);
    }

    /// Maps a `.moc` canvas coordinate `(cx, cy)` to virtual `480×272` PSP logical space.
    pub fn canvas_to_virtual(&self, cx: f32, cy: f32) -> [f32; 2] {
        let sx = if self.mirror {
            -self.scale_x
        } else {
            self.scale_x
        };
        [
            self.x + (cx - self.pivot_x) * sx,
            self.y + (cy - self.pivot_y) * self.scale_y,
        ]
    }

    /// Maps a virtual `480×272` PSP pointer/touch coordinate `(vx, vy)` back to `.moc` canvas
    /// coordinates `(cx, cy)`, returning `None` if scale is degenerate.
    pub fn virtual_to_canvas(&self, vx: f32, vy: f32) -> Option<[f32; 2]> {
        let sx = if self.mirror {
            -self.scale_x
        } else {
            self.scale_x
        };
        let sy = self.scale_y;
        if sx.abs() < 1e-5 || sy.abs() < 1e-5 {
            return None;
        }
        let cx = self.pivot_x + (vx - self.x) / sx;
        let cy = self.pivot_y + (vy - self.y) / sy;
        Some([cx, cy])
    }

    /// Maps a virtual `480×272` coordinate `(vx, vy)` into normalized `[u, v]` in `0.0..=1.0`
    /// over this `.moc` model's canvas dimensions for `hit*.txt` interaction mask hit-testing.
    pub fn virtual_to_normalized_uv(&self, vx: f32, vy: f32) -> Option<[f32; 2]> {
        let [cx, cy] = self.virtual_to_canvas(vx, vy)?;
        let cw = self.instance.model().canvas_width as f32;
        let ch = self.instance.model().canvas_height as f32;
        if cw <= 0.0 || ch <= 0.0 {
            return None;
        }
        let u = cx / cw;
        let v = cy / ch;
        if (0.0..=1.0).contains(&u) && (0.0..=1.0).contains(&v) {
            Some([u, v])
        } else {
            None
        }
    }

    /// Evaluates the deformed Live2D triangle meshes and transforms their vertices into
    /// virtual `480×272` PSP space ready for HiDPI `wgpu` rasterization.
    pub fn evaluate_meshes_virtual(&mut self) -> Vec<DrawMesh> {
        let mut meshes = self.instance.evaluate_meshes();
        for mesh in &mut meshes {
            for pos in &mut mesh.positions {
                *pos = self.canvas_to_virtual(pos[0], pos[1]);
            }
        }
        meshes
    }

    pub fn to_saved(&self) -> SavedLive2dPortraitState {
        SavedLive2dPortraitState {
            slot: self.slot,
            model_id: self.model_id,
            texture_ids: self.texture_ids.clone(),
            visible: self.visible,
            character_id: self.character_id,
            x: self.x,
            y: self.y,
            scale_x: self.scale_x,
            scale_y: self.scale_y,
            pivot_x: self.pivot_x,
            pivot_y: self.pivot_y,
            tint: self.tint,
            mirror: self.mirror,
            expression_id: self.expression_id,
            expression_weight: self.expression_weight,
            pose_id: self.pose_id,
            pose_weight: self.pose_weight,
            direction_id: self.direction_id,
            direction_weight: self.direction_weight,
            hint_id: self.hint_id,
            blush: self.blush,
            yandere: self.yandere,
            idle_motion_id: self.idle_motion_id,
            active_motion_id: self.active_motion_id,
            special_state: self.instance.special_state(),
            layer_flag: self.instance.layer_flag(),
            instance_tint_rgb: self.instance.tint_rgb(),
            active_motion_name: self.active_motion_name.clone(),
            motion_looping: self.motion_looping,
        }
    }

    pub fn apply_saved_state(&mut self, saved: &SavedLive2dPortraitState) {
        self.visible = saved.visible;
        self.character_id = saved.character_id;
        self.set_position(saved.x, saved.y, 0);
        self.set_scale(saved.scale_x, saved.scale_y, 0);
        self.set_pivot(saved.pivot_x, saved.pivot_y);
        self.tint = saved.tint;
        self.mirror = saved.mirror;
        self.set_expression_id(saved.expression_id, saved.expression_weight);
        self.set_pose_id(saved.pose_id, saved.pose_weight);
        self.set_direction_id(saved.direction_id, saved.direction_weight);
        self.set_hint_id(saved.hint_id);
        self.set_blush(saved.blush);
        self.set_yandere(saved.yandere);
        self.idle_motion_id = saved.idle_motion_id;
        self.active_motion_id = saved.active_motion_id;
        self.active_motion_name = saved.active_motion_name.clone();
        self.motion_looping = saved.motion_looping;
        self.instance.set_special_state(saved.special_state);
        self.instance.set_layer_flag(saved.layer_flag);
        self.instance.set_tint_rgb(
            saved.instance_tint_rgb[0],
            saved.instance_tint_rgb[1],
            saved.instance_tint_rgb[2],
            0.0,
        );
    }
}

impl PortraitActor for Live2dPortraitActor {
    fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);

        if self.pos_duration > 0.0 {
            self.pos_elapsed += dt;
            let raw_t = (self.pos_elapsed / self.pos_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.x = self.pos_from.0 + (self.pos_to.0 - self.pos_from.0) * t;
            self.y = self.pos_from.1 + (self.pos_to.1 - self.pos_from.1) * t;
            if raw_t >= 1.0 {
                self.pos_duration = 0.0;
            }
        }

        if self.scale_duration > 0.0 {
            self.scale_elapsed += dt;
            let raw_t = (self.scale_elapsed / self.scale_duration).clamp(0.0, 1.0);
            let t = smoothstep01(raw_t);
            self.scale_x = self.scale_from.0 + (self.scale_to.0 - self.scale_from.0) * t;
            self.scale_y = self.scale_from.1 + (self.scale_to.1 - self.scale_from.1) * t;
            if raw_t >= 1.0 {
                self.scale_duration = 0.0;
            }
        }

        self.instance.update(dt);
    }

    fn set_mouth_open(&mut self, value: f32) {
        self.instance.set_mouth_open(value);
    }

    fn set_expression(&mut self, expression_id: &str) {
        let preset = ExpressionPreset::from_name_or_id(expression_id);
        self.set_expression_id(preset as u32, 1.0);
    }

    fn play_motion(&mut self, motion_name: &str, looping: bool) {
        self.active_motion_name = Some(motion_name.to_string());
        self.motion_looping = looping;
    }
}

/// Registered Toradora `OP 803` MotionPortrait eye-contact conversation topic slot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MpTopicSlot {
    pub slot_id: u32,
    pub title: String,
    pub options: Vec<TopicMenuOption>,
}

/// Serializable MotionPortrait snapshot for save-game persistence (`OP 800..823`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedMotionPortraitState {
    pub model_id: i16,
    pub script_stem: Option<String>,
    pub bundle_name: String,
    pub viewport: [f32; 4],
    pub visible: bool,
    pub alpha: f32,
    pub preset_id: usize,
    pub head_pose: [f32; 3],
    pub gaze: [f32; 4],
    pub camera_mp: [f32; 3],
    pub blink_min_ms: u32,
    pub blink_max_ms: u32,
    pub blink_rate: u32,
    pub sway_scale: [f32; 2],
    pub in_interactive_block: bool,
    pub active_topic_slots: Vec<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_motion_name: Option<String>,
    #[serde(default)]
    pub motion_looping: bool,
    #[serde(default)]
    pub prefer_3d_rig: bool,
}

/// Gen 1.1 MotionPortrait & 3D Rig `PortraitActor` backed by `ogw-motionportrait::MotionPortraitInstance`
/// (`OP 800`, `803`–`807`, `811`–`816`, `818`, `820`–`823` in *Toradora! Portable!*).
pub struct MotionPortraitActor {
    pub model_id: i16,
    pub script_stem: Option<String>,
    pub bundle_name: String,
    pub instance: MotionPortraitInstance,
    /// Decoded GIM textures keyed by the texture key referenced in `RenderMesh::texture_key`.
    pub textures: HashMap<String, Arc<DecodedGim>>,
    /// Optional `.fgeo2` 2D/perspective stage prop geometry rendered behind the character rig.
    pub stage_prop: Option<(String, Arc<Fgeo2Geometry>)>,
    /// Optional companion animated 3D `.fmdl`+`.fskl`+`.fmot` rig paired with this MotionPortrait scene.
    pub companion_rig_3d: Option<(MotionPortraitInstance, HashMap<String, Arc<DecodedGim>>)>,
    /// When `true` and `companion_rig_3d` is loaded, renders the animated 3D rig alongside/instead of 2.5D.
    pub prefer_3d_rig: bool,
    pub active_motion_name: Option<String>,
    pub motion_looping: bool,
    pub in_interactive_block: bool,
    pub active_topic_slots: Vec<u32>,
    pub topics: BTreeMap<u32, MpTopicSlot>,
}

impl MotionPortraitActor {
    /// Creates a `MotionPortraitActor` from a loaded 2.5D `MP_*.dat` bundle.
    pub fn from_mp_bundle(
        model_id: i16,
        script_stem: Option<String>,
        bundle: MpBundleAssets,
        textures: HashMap<String, Arc<DecodedGim>>,
    ) -> Self {
        let bundle_name = bundle.bundle_name.clone();
        let instance = MotionPortraitInstance::from_mp_bundle(bundle);
        Self {
            model_id,
            script_stem,
            bundle_name,
            instance,
            textures,
            stage_prop: None,
            companion_rig_3d: None,
            prefer_3d_rig: false,
            active_motion_name: None,
            motion_looping: false,
            in_interactive_block: false,
            active_topic_slots: Vec::new(),
            topics: BTreeMap::new(),
        }
    }

    /// Creates a `MotionPortraitActor` from an assembled 3D `.fskl` / `.fmdl` character rig.
    pub fn from_3d_rig(
        model_id: i16,
        rig_name: String,
        instance: MotionPortraitInstance,
        textures: HashMap<String, Arc<DecodedGim>>,
    ) -> Self {
        Self {
            model_id,
            script_stem: None,
            bundle_name: rig_name,
            instance,
            textures,
            stage_prop: None,
            companion_rig_3d: None,
            prefer_3d_rig: false,
            active_motion_name: None,
            motion_looping: false,
            in_interactive_block: false,
            active_topic_slots: Vec::new(),
            topics: BTreeMap::new(),
        }
    }

    pub fn set_stage_prop(&mut self, name: String, geo: Arc<Fgeo2Geometry>) {
        self.stage_prop = Some((name, geo));
    }

    pub fn attach_companion_3d_rig(
        &mut self,
        inst: MotionPortraitInstance,
        textures: HashMap<String, Arc<DecodedGim>>,
    ) {
        self.companion_rig_3d = Some((inst, textures));
    }

    pub fn play_fmot_clip(&mut self, name: String, clip: Arc<FmotClip>, looping: bool) {
        self.active_motion_name = Some(name);
        self.motion_looping = looping;
        self.instance.play_fmot(Arc::clone(&clip), looping);
        if let Some((ref mut rig, _)) = self.companion_rig_3d {
            rig.play_fmot(clip, looping);
        }
    }

    pub fn apply_aim_scene(&mut self, scene: Arc<AimScene>) {
        self.instance.apply_aim_scene(Arc::clone(&scene));
        if let Some((ref mut rig, _)) = self.companion_rig_3d {
            rig.apply_aim_scene(scene);
        }
    }

    /// Evaluates projected 3D/2.5D character meshes plus any attached `.fgeo2` stage prop mesh
    /// in virtual `480×272` PSP space.
    pub fn evaluate_meshes_virtual(&self) -> Vec<RenderMesh> {
        let mut meshes = if self.prefer_3d_rig {
            if let Some((ref rig, _)) = self.companion_rig_3d {
                rig.evaluate_meshes()
            } else {
                self.instance.evaluate_meshes()
            }
        } else {
            self.instance.evaluate_meshes()
        };

        let rendering_3d_rig = (self.prefer_3d_rig && self.companion_rig_3d.is_some())
            || matches!(
                self.instance.source(),
                ogw_motionportrait::MotionPortraitSource::SkinnedRig3d { .. }
            );
        if rendering_3d_rig {
            if let Some((ref prop_name, ref geo)) = self.stage_prop {
                if self.instance.visible && self.instance.alpha > 0.001 {
                    let active_rig = if self.prefer_3d_rig {
                        self.companion_rig_3d
                            .as_ref()
                            .map(|(rig, _)| rig)
                            .unwrap_or(&self.instance)
                    } else {
                        &self.instance
                    };
                    let prop_mesh = geo.build_stage_prop_mesh(
                        prop_name,
                        active_rig.viewport,
                        active_rig.camera.orbit_yaw_deg,
                        active_rig.camera.distance,
                    );
                    if !prop_mesh.indices.is_empty() {
                        meshes.push(prop_mesh);
                    }
                }
            }
        }
        meshes
    }

    /// Returns all active texture maps (primary + optional 3D rig companion textures).
    pub fn all_textures(&self) -> impl Iterator<Item = (&String, &Arc<DecodedGim>)> {
        self.textures.iter().chain(
            self.companion_rig_3d
                .iter()
                .flat_map(|(_, texs)| texs.iter()),
        )
    }

    pub fn to_saved(&self) -> SavedMotionPortraitState {
        SavedMotionPortraitState {
            model_id: self.model_id,
            script_stem: self.script_stem.clone(),
            bundle_name: self.bundle_name.clone(),
            viewport: self.instance.viewport,
            visible: self.instance.visible,
            alpha: self.instance.alpha,
            preset_id: self.instance.preset_id,
            head_pose: self.instance.head_pose,
            gaze: self.instance.gaze,
            camera_mp: self.instance.camera.mp_raw,
            blink_min_ms: self.instance.blink_min_ms,
            blink_max_ms: self.instance.blink_max_ms,
            blink_rate: self.instance.blink_rate,
            sway_scale: self.instance.sway_scale,
            in_interactive_block: self.in_interactive_block,
            active_topic_slots: self.active_topic_slots.clone(),
            active_motion_name: self.active_motion_name.clone(),
            motion_looping: self.motion_looping,
            prefer_3d_rig: self.prefer_3d_rig,
        }
    }

    pub fn apply_saved_state(&mut self, saved: &SavedMotionPortraitState) {
        self.model_id = saved.model_id;
        self.script_stem = saved.script_stem.clone();
        self.instance.viewport = saved.viewport;
        self.instance.visible = saved.visible;
        self.instance.set_alpha(saved.alpha);
        self.instance.set_preset(saved.preset_id);
        self.instance.set_head_pose(
            saved.head_pose[0],
            saved.head_pose[1],
            saved.head_pose[2],
            0,
        );
        self.instance.set_gaze_target(
            saved.gaze[0],
            saved.gaze[1],
            saved.gaze[2],
            saved.gaze[3],
            0,
        );
        self.instance
            .set_camera_mp(saved.camera_mp[0], saved.camera_mp[1], saved.camera_mp[2]);
        self.instance
            .set_blink_params(saved.blink_min_ms, saved.blink_max_ms, saved.blink_rate);
        self.instance
            .set_sway_scale(saved.sway_scale[0], saved.sway_scale[1]);
        self.in_interactive_block = saved.in_interactive_block;
        self.active_topic_slots = saved.active_topic_slots.clone();
        self.active_motion_name = saved.active_motion_name.clone();
        self.motion_looping = saved.motion_looping;
        self.prefer_3d_rig = saved.prefer_3d_rig;
    }
}

impl PortraitActor for MotionPortraitActor {
    fn update(&mut self, dt_seconds: f32) {
        self.instance.update(dt_seconds);
        if let Some((ref mut rig, _)) = self.companion_rig_3d {
            rig.visible = self.instance.visible;
            rig.set_alpha(self.instance.alpha);
            rig.head_pose = self.instance.head_pose;
            rig.update(dt_seconds);
        }
    }

    fn set_mouth_open(&mut self, value: f32) {
        self.instance.set_mouth_open(value);
        if let Some((ref mut rig, _)) = self.companion_rig_3d {
            rig.set_mouth_open(value);
        }
    }

    fn set_expression(&mut self, expression_id: &str) {
        if let Ok(preset) = expression_id.trim().parse::<usize>() {
            self.instance.set_preset(preset);
        }
    }

    fn play_motion(&mut self, motion_name: &str, looping: bool) {
        self.active_motion_name = Some(motion_name.to_string());
        self.motion_looping = looping;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composes_layered_character_sheets_into_aligned_base_face_and_mouth_parts() {
        let mut p = StaticSpritePortrait::new(99);
        let dummy = |w: u32, h: u32| DecodedGim {
            width: w,
            height: h,
            rgba: vec![0; (w * h * 4) as usize],
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        // Base cropped to 264x512; expression 4 has pre-cropped face/mouth frame layers.
        let layers = Arc::new(vec![dummy(264, 512), dummy(88, 56), dummy(28, 24)]);
        let mut expression_layers = BTreeMap::new();
        expression_layers.insert(
            0,
            ExpressionFrameLayers {
                face: [0; 3],
                mouth: [0; 3],
            },
        );
        expression_layers.insert(
            4,
            ExpressionFrameLayers {
                face: [1; 3],
                mouth: [2; 3],
            },
        );
        let layout = Arc::new(SpriteSheetLayout {
            canvas_size: [264.0, 512.0],
            base_rect: [0.0, 0.0, 264.0, 512.0],
            face_rect: [87.0, 155.0, 88.0, 56.0],
            mouth_rect: [117.0, 197.0, 28.0, 24.0],
            origin: None,
            expression_layers,
            default_expression: 0,
        });
        p.set_asset_with_layout("TA_A1".into(), layers, Some(layout));
        p.set_position(240.0, -7.0);
        p.set_scale_pct(75);
        p.set_expression("4");
        p.set_mouth_open(0.8);

        let parts = p.render_parts();
        assert_eq!(parts.len(), 3);
        // Base cropped to 264x512 and centered at x=240 with top at y=-7.
        assert_eq!(parts[0].layer_index, 0);
        assert_eq!(parts[0].src_uv, [0.0, 0.0, 1.0, 1.0]);
        assert!((parts[0].dest_rect[0] - 141.0).abs() < 1e-4);
        assert!((parts[0].dest_rect[1] + 7.0).abs() < 1e-4);
        assert!((parts[0].dest_rect[2] - 198.0).abs() < 1e-4);
        assert!((parts[0].dest_rect[3] - 384.0).abs() < 1e-4);
        // Expression 4 face frame aligned onto face_rect with full 0..1 UVs.
        assert_eq!(parts[1].layer_index, 1);
        assert_eq!(parts[1].src_uv, [0.0, 0.0, 1.0, 1.0]);
        assert!((parts[1].dest_rect[0] - 206.25).abs() < 1e-4);
        assert!((parts[1].dest_rect[1] - 109.25).abs() < 1e-4);
        assert!((parts[1].dest_rect[2] - 66.0).abs() < 1e-4);
        assert!((parts[1].dest_rect[3] - 42.0).abs() < 1e-4);
        // Open mouth selects row 2's pre-cropped mouth frame layer.
        assert_eq!(parts[2].layer_index, 2);
        assert_eq!(parts[2].src_uv, [0.0, 0.0, 1.0, 1.0]);
        assert!((parts[2].dest_rect[0] - 228.75).abs() < 1e-4);
        assert!((parts[2].dest_rect[1] - 140.75).abs() < 1e-4);
        assert!((parts[2].dest_rect[2] - 21.0).abs() < 1e-4);
        assert!((parts[2].dest_rect[3] - 18.0).abs() < 1e-4);
    }

    #[test]
    fn flattens_overlapping_layered_portrait_parts_for_uniform_fade() {
        let solid = |w: u32, h: u32, px: [u8; 4]| DecodedGim {
            width: w,
            height: h,
            rgba: px
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        // 8x8 base (blue), overlapping 4x4 face (green) at (2,2), overlapping 2x2 mouth_closed (red)
        // and mouth_open (yellow) at (3,4) — overlapping both base and face.
        let mut base = solid(8, 8, [0, 0, 200, 255]);
        // Cut a transparent hole at (3,3) inside base like Toradora's head layers
        base.rgba[(3 * 8 + 3) * 4 + 3] = 0;

        let face = solid(4, 4, [0, 200, 0, 255]);
        let mouth_closed = solid(2, 2, [200, 0, 0, 255]);
        let mouth_open = solid(2, 2, [240, 240, 0, 255]);

        let layers = Arc::new(vec![base, face, mouth_closed, mouth_open]);
        let mut expression_layers = BTreeMap::new();
        expression_layers.insert(
            0,
            ExpressionFrameLayers {
                face: [1, 1, 1],
                mouth: [2, 2, 3],
            },
        );
        let layout = Arc::new(SpriteSheetLayout {
            canvas_size: [8.0, 8.0],
            base_rect: [0.0, 0.0, 8.0, 8.0],
            face_rect: [2.0, 2.0, 4.0, 4.0],
            mouth_rect: [3.0, 4.0, 2.0, 2.0],
            origin: None,
            expression_layers,
            default_expression: 0,
        });

        let mut p = StaticSpritePortrait::new(99);
        p.set_asset_with_layout("TA_A1".into(), layers, Some(layout));
        p.set_position(240.0, 0.0);
        p.set_scale_pct(100);
        p.show(0, 255, 500);
        p.update(0.25); // mid-fade alpha ~ 0.5

        let c1 = p.composed_sprite_mut().expect("layered portrait composes");
        assert_eq!(c1.key_suffix, "c_0_1_2");
        assert_eq!(c1.image.width, 8);
        assert_eq!(c1.image.height, 8);
        let px = |img: &DecodedGim, x: usize, y: usize| -> [u8; 4] {
            let i = (y * img.width as usize + x) * 4;
            [
                img.rgba[i],
                img.rgba[i + 1],
                img.rgba[i + 2],
                img.rgba[i + 3],
            ]
        };
        // Body outside face/mouth -> base blue
        assert_eq!(px(&c1.image, 0, 0), [0, 0, 200, 255]);
        // Face overlapping base border -> single opaque green (no double alpha)
        assert_eq!(px(&c1.image, 2, 2), [0, 200, 0, 255]);
        // Face over transparent base hole -> opaque green
        assert_eq!(px(&c1.image, 3, 3), [0, 200, 0, 255]);
        // Mouth overlapping both face and base -> single opaque red
        assert_eq!(px(&c1.image, 3, 4), [200, 0, 0, 255]);
        assert_eq!(px(&c1.image, 3, 5), [200, 0, 0, 255]);

        // Unchanged active layers hit the cache without reallocating
        let c2 = p.composed_sprite_mut().unwrap();
        assert!(Arc::ptr_eq(&c1.image, &c2.image));

        // Opening mouth updates key suffix and re-composites with open mouth frame
        p.set_mouth_open(0.9);
        let c3 = p.composed_sprite_mut().unwrap();
        assert_eq!(c3.key_suffix, "c_0_1_3");
        assert!(!Arc::ptr_eq(&c1.image, &c3.image));
        assert_eq!(px(&c3.image, 3, 4), [240, 240, 0, 255]);
    }

    #[test]
    fn scales_hd_layered_portrait_canvas_and_honors_logical_size() {
        let solid = |w: u32, h: u32, px: [u8; 4]| DecodedGim {
            width: w,
            height: h,
            rgba: px
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        // 2x HD base (16x16) + 2x HD face (8x8) + 1x SD mouth (2x2) against logical 8x8 layout.
        let base_2x = solid(16, 16, [0, 0, 200, 255]);
        let face_2x = solid(8, 8, [0, 200, 0, 255]);
        let mouth_1x = solid(2, 2, [220, 40, 40, 255]);
        let layers = Arc::new(vec![base_2x, face_2x, mouth_1x]);
        let mut expression_layers = BTreeMap::new();
        expression_layers.insert(
            0,
            ExpressionFrameLayers {
                face: [1, 1, 1],
                mouth: [2, 2, 2],
            },
        );
        let layout = Arc::new(SpriteSheetLayout {
            canvas_size: [8.0, 8.0],
            base_rect: [0.0, 0.0, 8.0, 8.0],
            face_rect: [2.0, 2.0, 4.0, 4.0],
            mouth_rect: [3.0, 4.0, 2.0, 2.0],
            origin: None,
            expression_layers,
            default_expression: 0,
        });
        let mut p = StaticSpritePortrait::new(1);
        p.set_asset_with_layout("CH01".into(), layers, Some(layout));
        p.set_position(240.0, 10.0);
        p.set_scale_pct(100);
        let composed = p.composed_sprite_mut().expect("HD layered compositing");
        assert_eq!((composed.image.width, composed.image.height), (16, 16));
        // Logical dest rect stays 8x8 in virtual coordinates despite 16x16 composite texture.
        assert_eq!(composed.dest_rect, [236.0, 10.0, 8.0, 8.0]);
        let px = |x: usize, y: usize| -> [u8; 4] {
            let i = (y * 16 + x) * 4;
            [
                composed.image.rgba[i],
                composed.image.rgba[i + 1],
                composed.image.rgba[i + 2],
                composed.image.rgba[i + 3],
            ]
        };
        assert_eq!(px(0, 0), [0, 0, 200, 255]);
        assert_eq!(px(4, 4), [0, 200, 0, 255]);
        // 1x SD mouth scaled to 4x4 at (6,8)..(10,12).
        assert_eq!(px(6, 8), [220, 40, 40, 255]);
        assert_eq!(px(9, 11), [220, 40, 40, 255]);

        // Standalone HD portrait preserves logical_size in dest_rect_virtual.
        let mut solo = StaticSpritePortrait::new(2);
        solo.set_asset("CH00".into(), Arc::new(vec![solid(400, 600, [255; 4])]));
        solo.logical_size = Some([200, 300]);
        solo.set_position(240.0, 12.0);
        solo.set_scale_pct(100);
        assert_eq!(
            solo.dest_rect_virtual(400, 600),
            [140.0, -16.0, 200.0, 300.0]
        );
    }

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

    #[test]
    fn live2d_portrait_actor_transforms_tweens_and_evaluates_meshes() {
        let moc_bytes = ogw_live2d::build_synthetic_moc(1280, 1380, ogw_live2d::BlendMode::Alpha);
        let moc = Arc::new(MocModel::parse(&moc_bytes).unwrap());
        let mut actor = Live2dPortraitActor::new(
            0,
            4,
            "live2d/live2d_model/test.moc".into(),
            moc,
            vec![0],
            vec!["live2d/live2d_texture/tex0.gim".into()],
            Vec::new(),
        );
        actor.set_visible(true);
        actor.set_pivot(640.0, 690.0);
        actor.set_position(240.0, 100.0, 0);
        actor.set_scale(0.32, 0.32, 0);
        actor.set_scale(0.36, 0.36, 500);
        actor.set_tint_rgba8(255, 178, 229, 255);
        actor.set_mouth_open(0.75);
        actor.set_expression("HOHOEMI");
        actor.update(0.25);

        assert!((actor.scale_x - 0.34).abs() < 0.005);
        assert!((actor.tint[1] - 178.0 / 255.0).abs() < 1e-3);

        let meshes = actor.evaluate_meshes_virtual();
        assert_eq!(meshes.len(), 2);
        // Pivot (640, 690) maps to (240, 100); D_FACE spans [-50,+50] around center -> ~[223,257]
        let p0 = meshes[0].positions[0];
        assert!(p0[0] > 200.0 && p0[0] < 240.0);
        assert!(p0[1] > 70.0 && p0[1] < 100.0);
    }

    #[test]
    fn motionportrait_actor_implements_trait_and_roundtrips_saved_state() {
        let face = Arc::new(
            ogw_motionportrait::ItomFaceData::parse(&ogw_motionportrait::build_synthetic_itom())
                .unwrap(),
        );
        let zmap = Arc::new(
            ogw_motionportrait::ZmapDepthGrid::parse(&ogw_motionportrait::build_synthetic_zmap())
                .unwrap(),
        );
        let cl = Arc::new(
            ogw_motionportrait::MpChangeList::parse(
                b"backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\nmayu01s.gim,,,,\r\n,,,,\r\nmayu01.gim,,,,\r\nkuti011.gim,kuti012.gim,kuti013.gim,,\r\nhoho.gim,,,,\r\n",
            )
            .unwrap(),
        );
        let mut tex_keys = HashMap::new();
        tex_keys.insert("face.gim".into(), "mp/face.gim".into());
        tex_keys.insert("kuti013.gim".into(), "mp/kuti013.gim".into());
        let bundle = MpBundleAssets {
            bundle_name: "MP_TEST".into(),
            face,
            zmap,
            change_list: cl,
            texture_keys: tex_keys,
            eyes_behind_face: false,
        };
        let mut actor = MotionPortraitActor::from_mp_bundle(
            16,
            Some("_MP_TIG1".into()),
            bundle.clone(),
            HashMap::new(),
        );
        actor.instance.set_viewport(40.0, -88.0, 400.0, 400.0);
        actor.instance.set_head_pose(-1.0, 1.5, 2.0, 0);
        actor.instance.set_gaze_target(0.02, -0.01, 0.02, -0.01, 0);
        actor.set_expression("0");
        actor.set_mouth_open(0.9);
        actor.play_motion("idle", true);
        actor.update(0.1);

        let meshes = actor.evaluate_meshes_virtual();
        assert!(meshes.iter().any(|m| m.name == "face_zmap"));
        assert!(meshes
            .iter()
            .any(|m| m.name == "mouth" && m.texture_key == "mp/kuti013.gim"));

        let saved = actor.to_saved();
        let mut restored = MotionPortraitActor::from_mp_bundle(0, None, bundle, HashMap::new());
        restored.apply_saved_state(&saved);
        assert_eq!(restored.to_saved(), saved);
    }

    #[test]
    fn stage_prop_renders_only_for_3d_rig_not_25d_portrait() {
        let segs = [
            ogw_motionportrait::Fgeo2Segment {
                x0: 0,
                y0: 10,
                x1: 200,
                y1: 10,
            },
            ogw_motionportrait::Fgeo2Segment {
                x0: 200,
                y0: 10,
                x1: 480,
                y1: 64,
            },
        ];
        let geo = Arc::new(
            Fgeo2Geometry::parse(&ogw_motionportrait::build_synthetic_fgeo2(&segs)).unwrap(),
        );

        let face = Arc::new(
            ogw_motionportrait::ItomFaceData::parse(&ogw_motionportrait::build_synthetic_itom())
                .unwrap(),
        );
        let zmap = Arc::new(
            ogw_motionportrait::ZmapDepthGrid::parse(&ogw_motionportrait::build_synthetic_zmap())
                .unwrap(),
        );
        let bundle = MpBundleAssets {
            bundle_name: "MP_TEST".into(),
            face,
            zmap,
            change_list: Arc::new(ogw_motionportrait::MpChangeList::default()),
            texture_keys: [("face.gim".into(), "mp/face.gim".into())]
                .into_iter()
                .collect(),
            eyes_behind_face: true,
        };
        let mut actor_25d = MotionPortraitActor::from_mp_bundle(0, None, bundle, HashMap::new());
        actor_25d.set_stage_prop("stage".into(), Arc::clone(&geo));
        let meshes_25d = actor_25d.evaluate_meshes_virtual();
        assert!(
            !meshes_25d
                .iter()
                .any(|m| m.texture_key == ogw_motionportrait::FGEO2_SOLID_TEXTURE_KEY),
            "2.5D portraits must not emit .fgeo2 stage prop geometry"
        );

        let skl = Arc::new(
            ogw_motionportrait::FsklSkeleton::parse(&ogw_motionportrait::build_synthetic_fskl())
                .unwrap(),
        );
        let mdl = Arc::new(
            ogw_motionportrait::FmdlModel::parse(&ogw_motionportrait::build_synthetic_fmdl(
                "tex", "Face",
            ))
            .unwrap(),
        );
        let part = ogw_motionportrait::RigPart::new("face".into(), mdl, "tex".into(), 0);
        let rig_inst = MotionPortraitInstance::from_rig(skl, vec![part]);
        let mut actor_3d =
            MotionPortraitActor::from_3d_rig(0, "RIG_TEST".into(), rig_inst, HashMap::new());
        actor_3d.set_stage_prop("stage".into(), geo);
        let meshes_3d = actor_3d.evaluate_meshes_virtual();
        assert!(
            meshes_3d
                .iter()
                .any(|m| m.texture_key == ogw_motionportrait::FGEO2_SOLID_TEXTURE_KEY),
            "3D rigs should keep emitting .fgeo2 stage prop geometry"
        );
    }

    #[test]
    fn anchors_sprite_sheet_layout_at_origin_when_present() {
        let solid = |w: u32, h: u32, px: [u8; 4]| DecodedGim {
            width: w,
            height: h,
            rgba: px
                .iter()
                .copied()
                .cycle()
                .take((w * h * 4) as usize)
                .collect(),
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };

        // 1. Multi-layer stand-up .SUP anchored at bottom-center origin (108, 301)
        let mut expression_layers = BTreeMap::new();
        expression_layers.insert(
            0,
            ExpressionFrameLayers {
                face: [1, 1, 1],
                mouth: [usize::MAX; 3],
            },
        );
        let layout = Arc::new(SpriteSheetLayout {
            canvas_size: [205.0, 301.0],
            base_rect: [0.0, 0.0, 205.0, 301.0],
            face_rect: [103.0, 52.0, 51.0, 34.0],
            mouth_rect: [0.0; 4],
            origin: Some([108.0, 301.0]),
            expression_layers,
            default_expression: 0,
        });
        let mut bust = StaticSpritePortrait::new(0);
        bust.set_asset_with_layout(
            "DATA.cpk/C_TOU.SUP".into(),
            Arc::new(vec![
                solid(205, 301, [10, 20, 30, 255]),
                solid(51, 34, [40, 200, 40, 255]),
            ]),
            Some(layout),
        );
        bust.set_position(240.0, 322.0);
        bust.set_scale_pct(100);
        let parts = bust.render_parts();
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[0].dest_rect, [132.0, 21.0, 205.0, 301.0]);
        assert_eq!(parts[1].dest_rect, [235.0, 73.0, 51.0, 34.0]);
        let composed = bust.composed_sprite_mut().expect("bust composes");
        assert_eq!(composed.dest_rect, [132.0, 21.0, 205.0, 301.0]);

        // 2. Single-layer centered cut-in anchored at (75, 75)
        let mut cutin = StaticSpritePortrait::new(4);
        cutin.set_asset_with_layout(
            "DATA.cpk/CI003.SUP".into(),
            Arc::new(vec![solid(150, 150, [200, 200, 0, 255])]),
            Some(Arc::new(SpriteSheetLayout {
                canvas_size: [150.0, 150.0],
                base_rect: [0.0, 0.0, 150.0, 150.0],
                face_rect: [0.0; 4],
                mouth_rect: [0.0; 4],
                origin: Some([75.0, 75.0]),
                expression_layers: BTreeMap::new(),
                default_expression: 0,
            })),
        );
        cutin.set_position(240.0, 85.0);
        let ci_parts = cutin.render_parts();
        assert_eq!(ci_parts.len(), 1);
        assert_eq!(ci_parts[0].dest_rect, [165.0, 10.0, 150.0, 150.0]);
    }
}
