mod draw;
mod pipelines;
mod post_effects;
mod shaders;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

#[cfg(test)]
use draw::build_indexed_batches;
#[cfg(test)]
use draw::build_render_steps;
use draw::RenderStep;
pub use pipelines::calculate_mip_levels;
use pipelines::{create_gpu_texture, record_mipgen_passes};
use post_effects::ThumbnailReadbackCache;
use shaders::CompositorVertex;
pub use shaders::PostEffectUniforms;

/// Original PSP virtual viewport width (`480` logical pixels).
pub const VIRTUAL_WIDTH: f32 = 480.0;
/// Original PSP virtual viewport height (`272` logical pixels).
pub const VIRTUAL_HEIGHT: f32 = 272.0;

/// Aspect-preserving letterboxed/pillarboxed rectangle inside the native HiDPI target surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewportRect {
    /// Physical target surface width in pixels.
    pub surface_width: f32,
    /// Physical target surface height in pixels.
    pub surface_height: f32,
    /// Left offset of the 480×272 canvas inside the target surface (physical pixels).
    pub offset_x: f32,
    /// Top offset of the 480×272 canvas inside the target surface (physical pixels).
    pub offset_y: f32,
    /// Drawn canvas width in physical pixels.
    pub width: f32,
    /// Drawn canvas height in physical pixels.
    pub height: f32,
    /// Uniform physical-pixels-per-virtual-pixel scale factor (`width / 480.0`).
    pub scale: f32,
}

impl ViewportRect {
    /// Fits the virtual `480×272` PSP canvas inside `(surface_w, surface_h)` physical pixels
    /// with aspect-preserving letterboxing or pillarboxing.
    pub fn fit_aspect(surface_w: u32, surface_h: u32) -> Self {
        let sw = (surface_w.max(1)) as f32;
        let sh = (surface_h.max(1)) as f32;
        let scale = (sw / VIRTUAL_WIDTH).min(sh / VIRTUAL_HEIGHT).max(0.01);
        let width = VIRTUAL_WIDTH * scale;
        let height = VIRTUAL_HEIGHT * scale;
        let offset_x = (sw - width) * 0.5;
        let offset_y = (sh - height) * 0.5;
        Self {
            surface_width: sw,
            surface_height: sh,
            offset_x,
            offset_y,
            width,
            height,
            scale,
        }
    }

    /// Creates a full-bleed viewport mapping a custom logical canvas `(logical_w, logical_h)`
    /// cleanly with aspect preservation inside `(surface_w, surface_h)` physical pixels.
    pub fn fit_logical(surface_w: u32, surface_h: u32, logical_w: f32, logical_h: f32) -> Self {
        let sw = (surface_w.max(1)) as f32;
        let sh = (surface_h.max(1)) as f32;
        let lw = logical_w.max(1.0);
        let lh = logical_h.max(1.0);
        let scale = (sw / lw).min(sh / lh).max(0.01);
        let width = lw * scale;
        let height = lh * scale;
        let offset_x = (sw - width) * 0.5;
        let offset_y = (sh - height) * 0.5;
        Self {
            surface_width: sw,
            surface_height: sh,
            offset_x,
            offset_y,
            width,
            height,
            scale,
        }
    }

    /// Maps a virtual coordinate `(vx, vy)` to OpenGL/wgpu NDC `[-1, 1]`.
    pub fn virtual_to_ndc(&self, vx: f32, vy: f32) -> [f32; 2] {
        let px = self.offset_x + vx * self.scale;
        let py = self.offset_y + vy * self.scale;
        let ndc_x = (px / self.surface_width) * 2.0 - 1.0;
        let ndc_y = 1.0 - (py / self.surface_height) * 2.0;
        [ndc_x, ndc_y]
    }

    /// Maps a physical pixel coordinate `(px, py)` back to virtual `480×272` space,
    /// returning `None` if it lands inside the letterbox/pillarbox bars.
    pub fn physical_to_virtual(&self, px: f32, py: f32) -> Option<(f32, f32)> {
        let vx = (px - self.offset_x) / self.scale;
        let vy = (py - self.offset_y) / self.scale;
        if (0.0..=VIRTUAL_WIDTH).contains(&vx) && (0.0..=VIRTUAL_HEIGHT).contains(&vy) {
            Some((vx, vy))
        } else {
            None
        }
    }
}

/// Camera transform applied to world-space scene quads and meshes in virtual `480×272` coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CameraTransform {
    pub offset_x: f32,
    pub offset_y: f32,
    pub zoom: f32,
}

impl Default for CameraTransform {
    fn default() -> Self {
        Self {
            offset_x: 0.0,
            offset_y: 0.0,
            zoom: 1.0,
        }
    }
}

impl CameraTransform {
    /// Applies camera pan and center-anchored zoom to a virtual `480×272` point `[vx, vy]`.
    pub fn apply_point(&self, pt: [f32; 2]) -> [f32; 2] {
        let cx = VIRTUAL_WIDTH * 0.5;
        let cy = VIRTUAL_HEIGHT * 0.5;
        let z = self.zoom.max(0.1);
        [
            cx + (pt[0] - cx + self.offset_x) * z,
            cy + (pt[1] - cy + self.offset_y) * z,
        ]
    }

    /// Applies camera pan and center-anchored zoom to a virtual `480×272` rectangle `[x, y, w, h]`.
    pub fn apply_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let p = self.apply_point([rect[0], rect[1]]);
        let z = self.zoom.max(0.1);
        [p[0], p[1], rect[2] * z, rect[3] * z]
    }
}

/// GPU-accelerated scene transition kind driven by `SceneRuntime` opcodes (`OP 202`, `OP 204..220`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum TransitionKind {
    #[default]
    None = 0,
    Crossfade = 1,
    WipeLeft = 2,
    WipeRight = 3,
    WipeDown = 4,
    WipeUp = 5,
    IrisIn = 6,
    Curtain = 7,
}

impl TransitionKind {
    /// Maps Guyzware script `mode` operand (`0..=6`) to a GPU transition kind.
    pub fn from_script_mode(mode: i32) -> Self {
        match mode.rem_euclid(7) {
            0 => Self::Crossfade,
            1 => Self::WipeLeft,
            2 => Self::WipeRight,
            3 => Self::WipeDown,
            4 => Self::WipeUp,
            5 => Self::IrisIn,
            _ => Self::Curtain,
        }
    }
}

/// GPU color-grading post-filter kind for flashbacks, dream sequences, and mood lighting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u32)]
pub enum ColorFilterKind {
    #[default]
    None = 0,
    /// Warm sepia tone (flashbacks / memories).
    Sepia = 1,
    /// Rec.709 luminance grayscale (dramatic / dream sequences).
    Monochrome = 2,
    /// Configurable RGB mood tint (evening amber, twilight blue, crimson tension, dream violet).
    Tint = 3,
    /// Desaturated warm-grey flashback memory tone (Oreimo Tsuzuku `EVENT_CG` prologue/memory scenes).
    Flashback = 4,
}

/// Real-time GPU scene sharpening / upscaling post-filter applied during the post-effect pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SceneUpscaleFilter {
    #[default]
    Off,
    /// Contrast-Adaptive Sharpening (CAS) tuned for upscaled 2D/3D VN scenes.
    Cas,
    /// Edge-guided anime linework & color-boundary crispness enhancement.
    AnimeCrisp,
}

impl SceneUpscaleFilter {
    pub const ALL: [Self; 3] = [Self::Off, Self::Cas, Self::AnimeCrisp];

    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Cas => "CAS Sharpen",
            Self::AnimeCrisp => "Anime Crisp",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Cas => "CAS",
            Self::AnimeCrisp => "Crisp",
        }
    }

    pub fn cycle(self, dir: i32) -> Self {
        let idx = Self::ALL.iter().position(|&f| f == self).unwrap_or(0) as i32;
        let next = (idx + dir).rem_euclid(Self::ALL.len() as i32) as usize;
        Self::ALL[next]
    }

    pub fn as_uniform_id(self) -> f32 {
        match self {
            Self::Off => 0.0,
            Self::Cas => 1.0,
            Self::AnimeCrisp => 2.0,
        }
    }
}

/// Complete GPU transition & post-effect state passed to [`SceneCompositor`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PostEffectState {
    pub transition_kind: TransitionKind,
    /// Normalized progress `0.0` (start) .. `1.0` (completed).
    pub transition_progress: f32,
    /// Edge feathering width for wipe/iris/curtain masks (`0.01..=0.25`).
    pub transition_softness: f32,
    /// When `true`, masks against solid `transition_color` instead of the previous scene snapshot.
    pub transition_to_color: bool,
    pub transition_color: [f32; 3],
    pub flash_color: [f32; 3],
    pub flash_alpha: f32,
    pub filter_kind: ColorFilterKind,
    pub filter_strength: f32,
    pub filter_tint: [f32; 3],
    pub vignette_strength: f32,
    /// Screen-space camera shake offset in normalized viewport UV coordinates (`[-0.1, 0.1]`).
    pub shake_offset_uv: [f32; 2],
    /// Real-time GPU scene sharpening / upscaling mode.
    pub scene_upscale_filter: SceneUpscaleFilter,
    /// Sharpening strength (`0.0..=1.0`).
    pub scene_upscale_strength: f32,
}

impl Default for PostEffectState {
    fn default() -> Self {
        Self {
            transition_kind: TransitionKind::None,
            transition_progress: 1.0,
            transition_softness: 0.06,
            transition_to_color: false,
            transition_color: [0.0, 0.0, 0.0],
            flash_color: [1.0, 1.0, 1.0],
            flash_alpha: 0.0,
            filter_kind: ColorFilterKind::None,
            filter_strength: 0.0,
            filter_tint: [1.0, 1.0, 1.0],
            vignette_strength: 0.0,
            shake_offset_uv: [0.0, 0.0],
            scene_upscale_filter: SceneUpscaleFilter::Off,
            scene_upscale_strength: 0.5,
        }
    }
}

impl PostEffectState {
    /// Returns `true` when no transition, flash, shake, vignette, color filter, or upscaler is active.
    pub fn is_identity(&self) -> bool {
        let transition_idle =
            self.transition_kind == TransitionKind::None || self.transition_progress >= 0.999;
        let filter_idle =
            self.filter_kind == ColorFilterKind::None || self.filter_strength <= 0.001;
        let upscale_idle = self.scene_upscale_filter == SceneUpscaleFilter::Off
            || self.scene_upscale_strength <= 0.001;
        transition_idle
            && filter_idle
            && upscale_idle
            && self.flash_alpha <= 0.001
            && self.vignette_strength <= 0.001
            && self.shake_offset_uv[0].abs() <= 1e-5
            && self.shake_offset_uv[1].abs() <= 1e-5
    }

    /// Packs the high-level effect state into the 96-byte WGSL uniform struct.
    pub fn to_uniforms(&self) -> PostEffectUniforms {
        let trans_kind = if self.transition_progress >= 0.999 {
            0.0
        } else {
            (self.transition_kind as u32) as f32
        };
        let filter_kind = if self.filter_strength <= 0.001 {
            0.0
        } else {
            (self.filter_kind as u32) as f32
        };
        PostEffectUniforms {
            transition_params: [
                trans_kind,
                self.transition_progress.clamp(0.0, 1.0),
                self.transition_softness.clamp(0.005, 0.35),
                if self.transition_to_color { 1.0 } else { 0.0 },
            ],
            transition_color: [
                self.transition_color[0].clamp(0.0, 1.0),
                self.transition_color[1].clamp(0.0, 1.0),
                self.transition_color[2].clamp(0.0, 1.0),
                0.0,
            ],
            flash_rgba: [
                self.flash_color[0].clamp(0.0, 1.0),
                self.flash_color[1].clamp(0.0, 1.0),
                self.flash_color[2].clamp(0.0, 1.0),
                self.flash_alpha.clamp(0.0, 1.0),
            ],
            filter_params: [
                filter_kind,
                self.filter_strength.clamp(0.0, 1.0),
                self.vignette_strength.clamp(0.0, 1.0),
                VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
            ],
            tint_and_shake: [
                self.filter_tint[0].clamp(0.0, 2.0),
                self.filter_tint[1].clamp(0.0, 2.0),
                self.filter_tint[2].clamp(0.0, 2.0),
                self.shake_offset_uv[0].clamp(-0.15, 0.15),
            ],
            extra: [
                self.shake_offset_uv[1].clamp(-0.15, 0.15),
                self.scene_upscale_filter.as_uniform_id(),
                self.scene_upscale_strength.clamp(0.0, 1.0),
                0.0,
            ],
        }
    }
}

/// Blend mode supported by `SceneCompositor` pipelines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum BlendMode {
    /// Standard straight-alpha over compositing.
    #[default]
    Alpha,
    /// Additive glow (`src * src_alpha + dst`).
    Additive,
    /// Straight-alpha multiply (`dst * mix(1, src, src_alpha)`).
    Multiply,
}

/// Alpha handling mode for 3D [`Mesh3dCommand`] draws.
///
/// Sony PhyreEngine PS3 character DXT5 textures store a cel-shade / outline mask in Alpha
/// rather than opacity, so character draws should use [`AlphaMode::Opaque`] (ignoring texel
/// alpha) while stage overlays/foliage use [`AlphaMode::AlphaTest`] or [`AlphaMode::AlphaBlend`].
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum AlphaMode {
    /// Writes RGB directly, ignoring texel alpha (`alpha = 1.0` in target).
    Opaque,
    /// Discards fragments with `texel.a < threshold` and writes remaining fragments opaque.
    AlphaTest { threshold: f32 },
    /// Standard straight-alpha blending (`src.rgb * src.a + dst.rgb * (1 - src.a)`).
    #[default]
    AlphaBlend,
}

/// Per-model 2D affine placement transform mapping local mesh coordinates into virtual space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MeshTransform {
    pub pivot: [f32; 2],
    pub scale: [f32; 2],
    pub translate: [f32; 2],
}

impl Default for MeshTransform {
    fn default() -> Self {
        Self::IDENTITY
    }
}

impl MeshTransform {
    pub const IDENTITY: Self = Self {
        pivot: [0.0, 0.0],
        scale: [1.0, 1.0],
        translate: [0.0, 0.0],
    };

    pub fn apply_point(&self, pt: [f32; 2]) -> [f32; 2] {
        [
            self.translate[0] + (pt[0] - self.pivot[0]) * self.scale[0],
            self.translate[1] + (pt[1] - self.pivot[1]) * self.scale[1],
        ]
    }
}

/// Identifier of a GPU texture bound for a draw quad or mesh.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextureRef {
    /// Built-in 1×1 opaque white texture (for solid colored panels, borders, screen fades/flashes).
    SolidWhite,
    /// Dynamic HiDPI glyph atlas texture owned by `SceneCompositor`.
    GlyphAtlas,
    /// Cached GIM / sprite / Live2D atlas texture uploaded via `SceneCompositor::ensure_texture`.
    Cached(String),
}

/// Single 2D textured quad submitted in virtual `480×272` coordinates.
#[derive(Debug, Clone)]
pub struct QuadCommand {
    pub texture: TextureRef,
    /// Destination rectangle `[x, y, w, h]` in virtual `480×272` space.
    pub rect: [f32; 4],
    /// Normalized texture UV rectangle `[u0, v0, u1, v1]`.
    pub uv: [f32; 4],
    /// Straight-alpha RGBA tint multiplier (`0.0..=1.0+`).
    pub color: [f32; 4],
    /// When `true`, applies the frame's `CameraTransform` (world/background/portrait space).
    /// When `false`, renders in fixed screen/HUD space (`480×272`).
    pub apply_camera: bool,
}

impl QuadCommand {
    /// Creates a solid colored quad in HUD (fixed `480×272`) space.
    pub fn solid_hud(rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            texture: TextureRef::SolidWhite,
            rect,
            uv: [0.0, 0.0, 1.0, 1.0],
            color,
            apply_camera: false,
        }
    }

    /// Creates a textured world-space quad (subject to camera pan/zoom/shake).
    pub fn textured_world(key: impl Into<String>, rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            texture: TextureRef::Cached(key.into()),
            rect,
            uv: [0.0, 0.0, 1.0, 1.0],
            color,
            apply_camera: true,
        }
    }

    /// Creates a textured HUD quad (fixed `480×272` space).
    pub fn textured_hud(key: impl Into<String>, rect: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            texture: TextureRef::Cached(key.into()),
            rect,
            uv: [0.0, 0.0, 1.0, 1.0],
            color,
            apply_camera: false,
        }
    }

    /// Creates a HiDPI glyph quad sampled from the compositor's glyph atlas.
    pub fn glyph(rect: [f32; 4], uv: [f32; 4], color: [f32; 4]) -> Self {
        Self {
            texture: TextureRef::GlyphAtlas,
            rect,
            uv,
            color,
            apply_camera: false,
        }
    }
}

/// Arbitrary indexed 2D or projected-3D textured triangle mesh (Live2D `.moc` drawables,
/// MotionPortrait 2.5D depth-displaced grids, and 3D skinned `.fmdl` character rigs)
/// rasterized at native HiDPI display resolution inside the `480×272` virtual coordinate space.
#[derive(Debug, Clone)]
pub struct MeshCommand {
    pub texture: TextureRef,
    /// Per-vertex 2D positions (in model local space if `transform != IDENTITY`, or virtual `480×272` space).
    pub positions: Vec<[f32; 2]>,
    /// Optional per-vertex normalized NDC depth (`0.0` = near, `1.0` = far) matching `positions`.
    /// When `None`, every vertex uses `0.0`.
    pub depths: Option<Vec<f32>>,
    /// Per-vertex normalized top-down texture UV coordinates `[u, v]` matching `positions`.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle index list (`indices.len() % 3 == 0`).
    pub indices: Vec<u16>,
    /// Straight-alpha RGBA tint/opacity multiplier (`[r, g, b, a]`).
    pub color: [f32; 4],
    /// Blending mode (`Alpha`, `Additive`, `Multiply`).
    pub blend_mode: BlendMode,
    /// Per-model 2D transform (`pivot`, `scale`, `translate`) applied prior to `CameraTransform`.
    pub transform: MeshTransform,
    /// When `true`, applies the frame's `CameraTransform` (world/portrait space).
    pub apply_camera: bool,
    /// When `true`, enables `Depth32Float` depth testing (`LessEqual`) for 3D `.fmdl` meshes.
    pub depth_test: bool,
    /// When `true`, writes fragment depth into the `Depth32Float` buffer.
    pub depth_write: bool,
    /// When `true`, enables hardware backface culling (`Face::Back`).
    pub cull_backface: bool,
}

impl MeshCommand {
    /// Creates an indexed world-space 2D textured triangle mesh with identity model transform.
    pub fn textured_world(
        key: impl Into<String>,
        positions: Vec<[f32; 2]>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u16>,
        color: [f32; 4],
        blend_mode: BlendMode,
    ) -> Self {
        Self {
            texture: TextureRef::Cached(key.into()),
            positions,
            depths: None,
            uvs,
            indices,
            color,
            blend_mode,
            transform: MeshTransform::IDENTITY,
            apply_camera: true,
            depth_test: false,
            depth_write: false,
            cull_backface: false,
        }
    }

    /// Creates a perspective-projected 3D/2.5D textured triangle mesh with per-vertex depths
    /// and configurable GPU depth testing and backface culling.
    #[allow(clippy::too_many_arguments)]
    pub fn projected_3d(
        key: impl Into<String>,
        positions: Vec<[f32; 2]>,
        depths: Vec<f32>,
        uvs: Vec<[f32; 2]>,
        indices: Vec<u16>,
        color: [f32; 4],
        depth_test: bool,
        depth_write: bool,
        cull_backface: bool,
        apply_camera: bool,
    ) -> Self {
        Self {
            texture: TextureRef::Cached(key.into()),
            positions,
            depths: Some(depths),
            uvs,
            indices,
            color,
            blend_mode: BlendMode::Alpha,
            transform: MeshTransform::IDENTITY,
            apply_camera,
            depth_test,
            depth_write,
            cull_backface,
        }
    }
}

/// Extended 3D triangle mesh command supporting per-vertex lighting colors, opaque/alpha-test/
/// alpha-blend modes, hardware `Repeat` UV sampling, and independent `depth_test` / `depth_write`.
#[derive(Debug, Clone)]
pub struct Mesh3dCommand {
    pub texture: TextureRef,
    /// Per-vertex 2D positions in virtual `480×272` space (or local space prior to `transform`).
    pub positions: Vec<[f32; 2]>,
    /// Per-vertex normalized NDC depth (`0.0` = near, `1.0` = far) matching `positions`.
    pub depths: Vec<f32>,
    /// Per-vertex texture UV coordinates `[u, v]` matching `positions` (may exceed `[0, 1]` when `wrap_repeat = true`).
    pub uvs: Vec<[f32; 2]>,
    /// Optional per-vertex RGBA multiplier (e.g. half-Lambert shading); falls back to `color`.
    pub vertex_colors: Option<Vec<[f32; 4]>>,
    /// Triangle index list (`indices.len() % 3 == 0`).
    pub indices: Vec<u16>,
    /// Constant RGBA tint multiplier applied to every vertex (multiplied with `vertex_colors` if present).
    pub color: [f32; 4],
    /// Opaque (ignores texel alpha), cutout alpha-test, or straight alpha-blend.
    pub alpha_mode: AlphaMode,
    /// When `true`, samples the texture with `wgpu::AddressMode::Repeat` (required for PhyreEngine UVs > 1.0).
    pub wrap_repeat: bool,
    /// Per-model 2D transform (`pivot`, `scale`, `translate`) applied prior to `CameraTransform`.
    pub transform: MeshTransform,
    /// When `true`, applies the frame's `CameraTransform`.
    pub apply_camera: bool,
    /// When `true`, enables `Depth32Float` depth testing (`LessEqual`).
    pub depth_test: bool,
    /// When `true`, writes fragment depth into the `Depth32Float` buffer.
    pub depth_write: bool,
    /// When `true`, enables hardware backface culling (`Face::Back`).
    pub cull_backface: bool,
}

/// Ordered scene draw command interleaving 2D quads, indexed textured triangle meshes,
/// extended 3D meshes, and offscreen opacity groups (so multi-part actors fade uniformly
/// without internal overlapping parts double-blending against each other).
#[derive(Debug, Clone)]
pub enum DrawCommand {
    Quad(QuadCommand),
    Mesh(MeshCommand),
    Mesh3d(Mesh3dCommand),
    /// Renders `commands` at full opacity into a transparent offscreen buffer, then
    /// composites the flattened result onto the active target with unified opacity `alpha`.
    AlphaGroup {
        commands: Vec<DrawCommand>,
        alpha: f32,
    },
}

impl From<QuadCommand> for DrawCommand {
    fn from(q: QuadCommand) -> Self {
        Self::Quad(q)
    }
}

impl From<MeshCommand> for DrawCommand {
    fn from(m: MeshCommand) -> Self {
        Self::Mesh(m)
    }
}

impl From<Mesh3dCommand> for DrawCommand {
    fn from(m: Mesh3dCommand) -> Self {
        Self::Mesh3d(m)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PipelineKind {
    Alpha2d,
    Additive2d,
    Multiply2d,
    AlphaDepth3d,
    AlphaDepth3dCulled,
    AlphaDepth3dNoWrite,
    AlphaDepth3dNoWriteCulled,
    OpaqueDepth3d,
    OpaqueDepth3dCulled,
    AlphaTestDepth3d,
    AlphaTestDepth3dCulled,
}

struct DepthAttachment {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

struct GpuTextureEntry {
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    repeat_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
    mip_level_count: u32,
}

struct OffscreenSceneTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

/// HiDPI `wgpu` 2D & projected-3D scene compositor operating in virtual `480×272` PSP coordinates
/// with aspect-preserving letterboxing/pillarboxing, layered alpha/additive/multiply blending,
/// depth-buffered 3D `.fmdl` / MotionPortrait meshes, indexed 2D Live2D `.moc` triangle meshes,
/// GPU-accelerated transitions & color-grading post-effects, offscreen thumbnail capture,
/// sprite tint/scale, screen fades, and camera transforms.
pub struct SceneCompositor {
    surface_format: wgpu::TextureFormat,
    pipeline_alpha: wgpu::RenderPipeline,
    pipeline_premultiplied: wgpu::RenderPipeline,
    pipeline_additive: wgpu::RenderPipeline,
    pipeline_multiply: wgpu::RenderPipeline,
    pipeline_depth_3d: wgpu::RenderPipeline,
    pipeline_depth_3d_culled: wgpu::RenderPipeline,
    pipeline_depth_3d_nowrite: wgpu::RenderPipeline,
    pipeline_depth_3d_nowrite_culled: wgpu::RenderPipeline,
    pipeline_opaque_3d: wgpu::RenderPipeline,
    pipeline_opaque_3d_culled: wgpu::RenderPipeline,
    pipeline_alphatest_3d: wgpu::RenderPipeline,
    pipeline_alphatest_3d_culled: wgpu::RenderPipeline,
    pipeline_post: wgpu::RenderPipeline,
    mip_blit_pipeline: wgpu::RenderPipeline,
    post_bgl: wgpu::BindGroupLayout,
    post_uniform_buf: wgpu::Buffer,
    post_bind_group: Option<wgpu::BindGroup>,
    scene_copy_bind_group: Option<wgpu::BindGroup>,
    last_post_effect_uniforms: Option<PostEffectUniforms>,
    scene_rt: Option<OffscreenSceneTarget>,
    prev_scene_rt: Option<OffscreenSceneTarget>,
    group_rt: Option<OffscreenSceneTarget>,
    group_bind_group: Option<wgpu::BindGroup>,
    has_rendered_scene_rt: bool,
    depth_target: Option<DepthAttachment>,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler_linear: wgpu::Sampler,
    sampler_repeat: wgpu::Sampler,
    white_tex: GpuTextureEntry,
    glyph_tex: GpuTextureEntry,
    cached_textures: HashMap<String, GpuTextureEntry>,
    pending_mipgen: Vec<String>,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    index_buffer: wgpu::Buffer,
    index_capacity: usize,
    scratch_vertices: Vec<CompositorVertex>,
    scratch_indices: Vec<u32>,
    scratch_steps: Vec<RenderStep>,
    scratch_ui_steps: Vec<RenderStep>,
    thumb_cache: Mutex<ThumbnailReadbackCache>,
}

impl SceneCompositor {
    /// Returns `true` if a texture with `key` is currently cached on the GPU.
    pub fn has_texture(&self, key: &str) -> bool {
        self.cached_textures.contains_key(key)
    }

    /// Uploads a named RGBA8888 texture (e.g. a decoded GIM) into the GPU cache if not already present.
    /// Mipmap generation (for textures with `width >= 256 || height >= 256`) is queued and flushed
    /// in a single batched `CommandEncoder` submission before rendering.
    pub fn ensure_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        if self.cached_textures.contains_key(key) {
            return;
        }
        let entry = create_gpu_texture(
            device,
            queue,
            &self.bind_group_layout,
            &self.sampler_linear,
            &self.sampler_repeat,
            key,
            width,
            height,
            rgba,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            Some(&self.mip_blit_pipeline),
        );
        let needs_mipgen = entry.mip_level_count > 1;
        let owned_key = key.to_string();
        if needs_mipgen {
            self.pending_mipgen.push(owned_key.clone());
        }
        self.cached_textures.insert(owned_key, entry);
    }

    /// Flushes all queued GPU mipmap generation passes in a single `CommandEncoder` submission.
    pub fn flush_pending_mipmaps(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.pending_mipgen.is_empty() {
            return;
        }
        let keys = std::mem::take(&mut self.pending_mipgen);
        let mut encoder: Option<wgpu::CommandEncoder> = None;
        for key in keys {
            let Some(entry) = self.cached_textures.get(&key) else {
                continue;
            };
            if entry.mip_level_count <= 1 {
                continue;
            }
            let enc = encoder.get_or_insert_with(|| {
                device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("ogw-gfx-mipgen-batched-encoder"),
                })
            });
            record_mipgen_passes(
                device,
                enc,
                &self.bind_group_layout,
                &self.sampler_linear,
                &self.mip_blit_pipeline,
                &entry.texture,
                wgpu::TextureFormat::Rgba8UnormSrgb,
                entry.mip_level_count,
            );
        }
        if let Some(enc) = encoder {
            queue.submit(Some(enc.finish()));
        }
    }

    /// Uploads or updates a named RGBA8888 texture in-place (for dynamic video frames without reallocating).
    pub fn upsert_texture(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        key: &str,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        let w = width.max(1);
        let h = height.max(1);
        if let Some(existing) = self.cached_textures.get(key) {
            if existing.width == w && existing.height == h {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &existing.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    rgba,
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(4 * w),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
                if existing.texture.mip_level_count() > 1
                    && !self.pending_mipgen.iter().any(|k| k == key)
                {
                    self.pending_mipgen.push(key.to_string());
                }
                return;
            }
        }
        self.pending_mipgen.retain(|k| k != key);
        let entry = create_gpu_texture(
            device,
            queue,
            &self.bind_group_layout,
            &self.sampler_linear,
            &self.sampler_repeat,
            key,
            w,
            h,
            rgba,
            wgpu::TextureFormat::Rgba8UnormSrgb,
            None,
        );
        self.cached_textures.insert(key.to_string(), entry);
    }

    /// Evicts cached textures whose keys start with `prefix` without clearing unrelated scene
    /// textures or offscreen render targets.
    pub fn remove_textures_with_prefix(&mut self, prefix: &str) {
        self.cached_textures.retain(|k, _| !k.starts_with(prefix));
        self.pending_mipgen.retain(|k| !k.starts_with(prefix));
    }

    /// Drops all cached scene textures and transition render targets
    /// (e.g. when switching games, discs, or scripts).
    pub fn clear_texture_cache(&mut self) {
        self.cached_textures.clear();
        self.pending_mipgen.clear();
        self.post_bind_group = None;
        self.scene_copy_bind_group = None;
        self.last_post_effect_uniforms = None;
        self.scene_rt = None;
        self.prev_scene_rt = None;
        self.group_rt = None;
        self.group_bind_group = None;
        self.has_rendered_scene_rt = false;
        *self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner()) =
            ThumbnailReadbackCache::default();
    }

    /// Uploads or updates the dynamic HiDPI glyph atlas texture.
    pub fn update_glyph_atlas(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) {
        self.update_glyph_atlas_region(device, queue, width, height, rgba, Some((0, height)));
    }

    /// Uploads only the dirty vertical row range `(y_min, y_max)` (inclusive start, exclusive end)
    /// of the dynamic HiDPI glyph atlas texture when the atlas dimensions are unchanged.
    pub fn update_glyph_atlas_region(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        width: u32,
        height: u32,
        rgba: &[u8],
        dirty_y_range: Option<(u32, u32)>,
    ) {
        if self.glyph_tex.width == width && self.glyph_tex.height == height {
            let Some((y_min, y_max)) = dirty_y_range else {
                return;
            };
            let y0 = y_min.min(height);
            let y1 = y_max.min(height);
            if y1 <= y0 {
                return;
            }
            let row_bytes = 4 * width;
            let start = (y0 as usize).saturating_mul(row_bytes as usize);
            let end = (y1 as usize).saturating_mul(row_bytes as usize);
            if end > rgba.len() {
                return;
            }
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.glyph_tex.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: y0, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                &rgba[start..end],
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: Some(y1 - y0),
                },
                wgpu::Extent3d {
                    width,
                    height: y1 - y0,
                    depth_or_array_layers: 1,
                },
            );
        } else {
            self.glyph_tex = create_gpu_texture(
                device,
                queue,
                &self.bind_group_layout,
                &self.sampler_linear,
                &self.sampler_repeat,
                "ogw-gfx-glyph-atlas",
                width,
                height,
                rgba,
                wgpu::TextureFormat::Rgba8Unorm,
                None,
            );
        }
    }
}

/// Converts a single sRGB channel (`0.0..=1.0`) to linear light space.
pub fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Converts an sRGB RGBA color to linear RGB while preserving straight alpha unchanged.
pub fn srgb_to_linear_rgba(color: [f32; 4]) -> [f32; 4] {
    [
        srgb_to_linear(color[0]),
        srgb_to_linear(color[1]),
        srgb_to_linear(color[2]),
        color[3],
    ]
}
