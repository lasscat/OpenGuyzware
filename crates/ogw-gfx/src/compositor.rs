use std::collections::HashMap;

use bytemuck::{Pod, Zeroable};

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
        }
    }
}

impl PostEffectState {
    /// Returns `true` when no transition, flash, shake, vignette, or color filter is active.
    pub fn is_identity(&self) -> bool {
        let transition_idle =
            self.transition_kind == TransitionKind::None || self.transition_progress >= 0.999;
        let filter_idle =
            self.filter_kind == ColorFilterKind::None || self.filter_strength <= 0.001;
        transition_idle
            && filter_idle
            && self.flash_alpha <= 0.001
            && self.vignette_strength <= 0.001
            && self.shake_offset_uv[0].abs() <= 1e-5
            && self.shake_offset_uv[1].abs() <= 1e-5
    }

    /// Packs the high-level effect state into the 80-byte WGSL uniform struct.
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
            extra: [self.shake_offset_uv[1].clamp(-0.15, 0.15), 0.0, 0.0, 0.0],
        }
    }
}

/// 16-byte aligned uniform block uploaded to the WGSL post-effect & transition shader.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable, PartialEq)]
pub struct PostEffectUniforms {
    /// `[kind, progress, softness, to_color_flag]`
    pub transition_params: [f32; 4],
    /// `[r, g, b, _]`
    pub transition_color: [f32; 4],
    /// `[r, g, b, alpha]`
    pub flash_rgba: [f32; 4],
    /// `[filter_kind, filter_strength, vignette_strength, aspect_ratio]`
    pub filter_params: [f32; 4],
    /// `[tint_r, tint_g, tint_b, shake_u]`
    pub tint_and_shake: [f32; 4],
    /// `[shake_v, 0, 0, 0]`
    pub extra: [f32; 4],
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CompositorVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
    alpha_threshold: f32,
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
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    repeat_bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DrawBatch {
    texture: TextureRef,
    wrap_repeat: bool,
    pipeline: PipelineKind,
    index_start: u32,
    index_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum RenderStep {
    Batches(Vec<DrawBatch>),
    AlphaGroup {
        child_batches: Vec<DrawBatch>,
        blit_index_start: u32,
        blit_index_count: u32,
    },
}

struct OffscreenSceneTarget {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
}

const POST_EFFECT_SHADER_WGSL: &str = r#"
struct PostUniforms {
    transition_params: vec4<f32>, // [kind, progress, softness, to_color]
    transition_color: vec4<f32>,  // [r, g, b, _]
    flash_rgba: vec4<f32>,        // [r, g, b, alpha]
    filter_params: vec4<f32>,     // [filter_kind, strength, vignette, aspect]
    tint_and_shake: vec4<f32>,    // [tint_r, tint_g, tint_b, shake_u]
    extra: vec4<f32>,             // [shake_v, 0, 0, 0]
};

struct PostVertexOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_post(@builtin(vertex_index) vid: u32) -> PostVertexOut {
    var positions = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    var uvs = array<vec2<f32>, 3>(
        vec2<f32>(0.0, 1.0),
        vec2<f32>(2.0, 1.0),
        vec2<f32>(0.0, -1.0),
    );
    var out: PostVertexOut;
    out.pos = vec4<f32>(positions[vid], 0.0, 1.0);
    out.uv = uvs[vid];
    return out;
}

@group(0) @binding(0)
var t_curr: texture_2d<f32>;

@group(0) @binding(1)
var t_prev: texture_2d<f32>;

@group(0) @binding(2)
var s_post: sampler;

@group(0) @binding(3)
var<uniform> u_post: PostUniforms;

@fragment
fn fs_post(in: PostVertexOut) -> @location(0) vec4<f32> {
    let shake = vec2<f32>(u_post.tint_and_shake.w, u_post.extra.x);
    let suv = clamp(in.uv + shake, vec2<f32>(0.0005, 0.0005), vec2<f32>(0.9995, 0.9995));

    let curr = textureSample(t_curr, s_post, suv);
    let prev_tex = textureSample(t_prev, s_post, suv);
    let prev = select(prev_tex, vec4<f32>(u_post.transition_color.rgb, 1.0), u_post.transition_params.w > 0.5);

    let kind = u32(u_post.transition_params.x + 0.5);
    let p = clamp(u_post.transition_params.y, 0.0, 1.0);
    let soft = max(u_post.transition_params.z, 0.005);

    var mask = 1.0;
    if (kind == 1u) {
        // Smooth crossfade
        mask = p;
    } else if (kind == 2u) {
        // Horizontal wipe left-to-right
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, in.uv.x);
    } else if (kind == 3u) {
        // Horizontal wipe right-to-left
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, 1.0 - in.uv.x);
    } else if (kind == 4u) {
        // Vertical wipe top-to-bottom
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, in.uv.y);
    } else if (kind == 5u) {
        // Vertical wipe bottom-to-top
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, 1.0 - in.uv.y);
    } else if (kind == 6u) {
        // Circular iris mask (aspect-corrected around center)
        let aspect = max(u_post.filter_params.w, 0.5);
        let d = vec2<f32>((in.uv.x - 0.5) * aspect, in.uv.y - 0.5);
        let max_r = length(vec2<f32>(0.5 * aspect, 0.5)) + soft;
        let radius = p * max_r;
        mask = 1.0 - smoothstep(radius - soft, radius + soft, length(d));
    } else if (kind == 7u) {
        // Theatrical curtain mask opening symmetrically from center
        let dist = abs(in.uv.x - 0.5) * 2.0;
        let edge = p * (1.0 + soft * 2.0) - soft;
        mask = 1.0 - smoothstep(edge - soft, edge + soft, dist);
    }

    var rgb = mix(prev.rgb, curr.rgb, clamp(mask, 0.0, 1.0));

    // GPU color-grading filters (Sepia, Monochrome, Mood Tint, Flashback)
    let fkind = u32(u_post.filter_params.x + 0.5);
    let fstr = clamp(u_post.filter_params.y, 0.0, 1.0);
    if (fkind == 1u && fstr > 0.001) {
        let sepia = vec3<f32>(
            dot(rgb, vec3<f32>(0.393, 0.769, 0.189)),
            dot(rgb, vec3<f32>(0.349, 0.686, 0.168)),
            dot(rgb, vec3<f32>(0.272, 0.534, 0.131)),
        );
        rgb = mix(rgb, clamp(sepia, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    } else if (fkind == 2u && fstr > 0.001) {
        let lum = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        rgb = mix(rgb, vec3<f32>(lum, lum, lum), fstr);
    } else if (fkind == 3u && fstr > 0.001) {
        let tinted = rgb * u_post.tint_and_shake.rgb;
        rgb = mix(rgb, clamp(tinted, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    } else if (fkind == 4u && fstr > 0.001) {
        let lum = dot(rgb, vec3<f32>(0.2126, 0.7152, 0.0722));
        let flashback = vec3<f32>(lum, lum * 0.90, lum * 0.75);
        rgb = mix(rgb, clamp(flashback, vec3<f32>(0.0), vec3<f32>(1.0)), fstr);
    }

    // Optional vignette (for blur / flashback atmosphere)
    let vig = clamp(u_post.filter_params.z, 0.0, 1.0);
    if (vig > 0.001) {
        let cdist = length((in.uv - vec2<f32>(0.5, 0.5)) * vec2<f32>(1.35, 1.15));
        let factor = 1.0 - smoothstep(0.35, 0.95, cdist) * vig * 0.65;
        rgb = rgb * factor;
    }

    // Full-screen flash blend (`OP 203`) with smooth S-curve easing and soft non-clipping lift
    let flash_a = clamp(u_post.flash_rgba.a, 0.0, 1.0);
    if (flash_a > 0.001) {
        let eased = flash_a * flash_a * (3.0 - 2.0 * flash_a);
        let flash_rgb = clamp(u_post.flash_rgba.rgb, vec3<f32>(0.0), vec3<f32>(1.0));
        let blended = mix(rgb, flash_rgb, eased);
        let soft_lift = (1.0 - blended) * flash_rgb * (eased * (1.0 - eased) * 0.6);
        rgb = clamp(blended + soft_lift, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    return vec4<f32>(rgb, 1.0);
}
"#;

const COMPOSITOR_SHADER_WGSL: &str = r#"
struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
    @location(3) alpha_threshold: f32,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
    @location(2) alpha_threshold: f32,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    out.alpha_threshold = in.alpha_threshold;
    return out;
}

@group(0) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(0) @binding(1)
var s_diffuse: sampler;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        clamp(texel.a * in.color.a, 0.0, 1.0),
    );
}

@fragment
fn fs_opaque(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        1.0,
    );
}

@fragment
fn fs_alpha_test(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    if (texel.a < in.alpha_threshold) {
        discard;
    }
    return vec4<f32>(
        clamp(texel.rgb * in.color.rgb, vec3<f32>(0.0), vec3<f32>(1.0)),
        clamp(in.color.a, 0.0, 1.0),
    );
}

@fragment
fn fs_multiply(in: VertexOutput) -> @location(0) vec4<f32> {
    let c = textureSample(t_diffuse, s_diffuse, in.uv) * in.color;
    let rgb = mix(vec3<f32>(1.0, 1.0, 1.0), c.rgb, c.a);
    return vec4<f32>(rgb, c.a);
}
"#;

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
    post_bgl: wgpu::BindGroupLayout,
    post_uniform_buf: wgpu::Buffer,
    post_bind_group: Option<wgpu::BindGroup>,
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
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
    index_buffer: wgpu::Buffer,
    index_capacity: usize,
}

impl SceneCompositor {
    /// Creates a new `wgpu` 2D compositor targeting `surface_format`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ogw-gfx-compositor-shader"),
            source: wgpu::ShaderSource::Wgsl(COMPOSITOR_SHADER_WGSL.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ogw-gfx-texture-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ogw-gfx-compositor-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline_alpha = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-alpha",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            false,
            false,
            None,
        );
        let pipeline_premultiplied = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-premultiplied",
            "fs_main",
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
            false,
            false,
            None,
        );
        let pipeline_additive = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-additive",
            "fs_main",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::SrcAlpha,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            false,
            false,
            None,
        );
        let pipeline_multiply = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-multiply",
            "fs_multiply",
            Some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Dst,
                    dst_factor: wgpu::BlendFactor::Zero,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::Zero,
                    dst_factor: wgpu::BlendFactor::One,
                    operation: wgpu::BlendOperation::Add,
                },
            }),
            false,
            false,
            None,
        );
        let pipeline_depth_3d = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-depth-3d",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            true,
            true,
            None,
        );
        let pipeline_depth_3d_culled = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-depth-3d-culled",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            true,
            true,
            Some(wgpu::Face::Back),
        );
        let pipeline_depth_3d_nowrite = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-depth-3d-nowrite",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            true,
            false,
            None,
        );
        let pipeline_depth_3d_nowrite_culled = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-depth-3d-nowrite-culled",
            "fs_main",
            Some(wgpu::BlendState::ALPHA_BLENDING),
            true,
            false,
            Some(wgpu::Face::Back),
        );
        let pipeline_opaque_3d = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-opaque-3d",
            "fs_opaque",
            None,
            true,
            true,
            None,
        );
        let pipeline_opaque_3d_culled = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-opaque-3d-culled",
            "fs_opaque",
            None,
            true,
            true,
            Some(wgpu::Face::Back),
        );
        let pipeline_alphatest_3d = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-alphatest-3d",
            "fs_alpha_test",
            None,
            true,
            true,
            None,
        );
        let pipeline_alphatest_3d_culled = create_blend_pipeline(
            device,
            &pipeline_layout,
            &shader,
            surface_format,
            "ogw-gfx-pipeline-alphatest-3d-culled",
            "fs_alpha_test",
            None,
            true,
            true,
            Some(wgpu::Face::Back),
        );

        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ogw-gfx-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let sampler_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ogw-gfx-repeat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        let white_tex = create_gpu_texture(
            device,
            queue,
            &bind_group_layout,
            &sampler_linear,
            &sampler_repeat,
            "ogw-gfx-white-1x1",
            1,
            1,
            &[255, 255, 255, 255],
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        let glyph_tex = create_gpu_texture(
            device,
            queue,
            &bind_group_layout,
            &sampler_linear,
            &sampler_repeat,
            "ogw-gfx-glyph-atlas-init",
            1,
            1,
            &[0, 0, 0, 0],
            wgpu::TextureFormat::Rgba8Unorm,
        );

        let initial_vcap = 4096usize;
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-vbo"),
            size: (initial_vcap * std::mem::size_of::<CompositorVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let initial_icap = 12288usize;
        let index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-ibo"),
            size: (initial_icap * std::mem::size_of::<u32>()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // GPU transition & post-effect fullscreen pipeline
        let post_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ogw-gfx-post-effect-shader"),
            source: wgpu::ShaderSource::Wgsl(POST_EFFECT_SHADER_WGSL.into()),
        });
        let post_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("ogw-gfx-post-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let post_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("ogw-gfx-post-layout"),
            bind_group_layouts: &[&post_bgl],
            push_constant_ranges: &[],
        });
        let pipeline_post = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ogw-gfx-pipeline-post"),
            layout: Some(&post_layout),
            vertex: wgpu::VertexState {
                module: &post_shader,
                entry_point: Some("vs_post"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &post_shader,
                entry_point: Some("fs_post"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });
        let post_uniform_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-post-uniforms"),
            size: std::mem::size_of::<PostEffectUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            surface_format,
            pipeline_alpha,
            pipeline_premultiplied,
            pipeline_additive,
            pipeline_multiply,
            pipeline_depth_3d,
            pipeline_depth_3d_culled,
            pipeline_depth_3d_nowrite,
            pipeline_depth_3d_nowrite_culled,
            pipeline_opaque_3d,
            pipeline_opaque_3d_culled,
            pipeline_alphatest_3d,
            pipeline_alphatest_3d_culled,
            pipeline_post,
            post_bgl,
            post_uniform_buf,
            post_bind_group: None,
            scene_rt: None,
            prev_scene_rt: None,
            group_rt: None,
            group_bind_group: None,
            has_rendered_scene_rt: false,
            depth_target: None,
            bind_group_layout,
            sampler_linear,
            sampler_repeat,
            white_tex,
            glyph_tex,
            cached_textures: HashMap::new(),
            vertex_buffer,
            vertex_capacity: initial_vcap,
            index_buffer,
            index_capacity: initial_icap,
        }
    }

    fn ensure_scene_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let needs_recreate = self
            .scene_rt
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if needs_recreate {
            let extent = wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            };
            let curr_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-gfx-scene-rt"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.surface_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            });
            let curr_view = curr_tex.create_view(&wgpu::TextureViewDescriptor::default());

            let prev_tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-gfx-prev-scene-rt"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.surface_format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            let prev_view = prev_tex.create_view(&wgpu::TextureViewDescriptor::default());

            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ogw-gfx-post-bg"),
                layout: &self.post_bgl,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&curr_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&prev_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: wgpu::BindingResource::Sampler(&self.sampler_linear),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: self.post_uniform_buf.as_entire_binding(),
                    },
                ],
            });
            self.scene_rt = Some(OffscreenSceneTarget {
                texture: curr_tex,
                view: curr_view,
                width: w,
                height: h,
            });
            self.prev_scene_rt = Some(OffscreenSceneTarget {
                texture: prev_tex,
                view: prev_view,
                width: w,
                height: h,
            });
            self.post_bind_group = Some(bg);
            self.has_rendered_scene_rt = false;
        }
    }

    fn ensure_group_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let needs_recreate = self
            .group_rt
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if needs_recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-gfx-alpha-group-rt"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.surface_format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ogw-gfx-alpha-group-bg"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler_linear),
                    },
                ],
            });
            self.group_rt = Some(OffscreenSceneTarget {
                texture,
                view,
                width: w,
                height: h,
            });
            self.group_bind_group = Some(bg);
        }
    }

    fn ensure_depth_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        let needs_recreate = self
            .depth_target
            .as_ref()
            .is_none_or(|d| d.width != w || d.height != h);
        if needs_recreate {
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-gfx-depth32f"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Depth32Float,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            self.depth_target = Some(DepthAttachment {
                _texture: texture,
                view,
                width: w,
                height: h,
            });
        }
    }

    /// Uploads a named RGBA8888 texture (e.g. a decoded GIM) into the GPU cache if not already present.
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
        );
        self.cached_textures.insert(key.to_string(), entry);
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
                        texture: &existing._texture,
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
                return;
            }
        }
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
        );
        self.cached_textures.insert(key.to_string(), entry);
    }

    /// Drops all cached scene textures and transition render targets
    /// (e.g. when switching games, discs, or scripts).
    pub fn clear_texture_cache(&mut self) {
        self.cached_textures.clear();
        self.post_bind_group = None;
        self.scene_rt = None;
        self.prev_scene_rt = None;
        self.group_rt = None;
        self.group_bind_group = None;
        self.has_rendered_scene_rt = false;
    }

    /// Invalidates the cached previous-scene transition snapshot so jumps, save loads,
    /// or returns to the title screen never wipe or crossfade from a stale prior scene.
    pub fn invalidate_transition_snapshot(&mut self) {
        self.has_rendered_scene_rt = false;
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
        if self.glyph_tex.width == width && self.glyph_tex.height == height {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.glyph_tex._texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(4 * width),
                    rows_per_image: Some(height),
                },
                wgpu::Extent3d {
                    width,
                    height,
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
            );
        }
    }

    /// Renders an ordered list of `QuadCommand`s into `target_view`.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        viewport: ViewportRect,
        camera: CameraTransform,
        quads: &[QuadCommand],
        clear_color: wgpu::Color,
    ) {
        let commands: Vec<DrawCommand> = quads.iter().cloned().map(DrawCommand::Quad).collect();
        self.render_commands(
            device,
            queue,
            encoder,
            target_view,
            viewport,
            camera,
            &commands,
            clear_color,
        );
    }

    /// Renders an ordered list of interleaved `QuadCommand` and indexed `MeshCommand` primitives
    /// (with per-mesh blend modes, transforms, tints, and native HiDPI rasterization).
    #[allow(clippy::too_many_arguments)]
    pub fn render_commands(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        viewport: ViewportRect,
        camera: CameraTransform,
        commands: &[DrawCommand],
        clear_color: wgpu::Color,
    ) {
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let srgb_ui = self.surface_format.is_srgb();
        let steps = build_render_steps(
            viewport,
            camera,
            commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
        );
        self.upload_geometry(device, queue, &vertices, &indices);

        let surf_w = viewport.surface_width.round().max(1.0) as u32;
        let surf_h = viewport.surface_height.round().max(1.0) as u32;
        self.ensure_depth_target(device, surf_w, surf_h);
        if steps
            .iter()
            .any(|s| matches!(s, RenderStep::AlphaGroup { .. }))
        {
            self.ensure_group_target(device, surf_w, surf_h);
        }

        let scissor = compute_scissor_rect(viewport, surf_w, surf_h);
        self.execute_render_steps(
            encoder,
            target_view,
            scissor,
            &steps,
            clear_color,
            "ogw-gfx-scene-pass",
        );
    }

    /// Two-pass GPU scene compositor applying hardware transitions (crossfade, horizontal/vertical
    /// wipes, iris, curtain), full-screen flash, camera shake, and color-grading filters (sepia,
    /// monochrome, mood tint) to `scene_commands` while keeping `ui_commands` razor-sharp on top.
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene_and_ui_with_effects(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        viewport: ViewportRect,
        camera: CameraTransform,
        scene_commands: &[DrawCommand],
        ui_commands: &[DrawCommand],
        post_effect: PostEffectState,
        capture_prev_snapshot: bool,
        clear_color: wgpu::Color,
    ) {
        let surf_w = viewport.surface_width.round().max(1.0) as u32;
        let surf_h = viewport.surface_height.round().max(1.0) as u32;
        self.ensure_scene_targets(device, surf_w, surf_h);

        // Snapshot previous frame into `prev_scene_rt` right before rendering the incoming scene
        if capture_prev_snapshot && self.has_rendered_scene_rt {
            if let (Some(ref src), Some(ref dst)) = (&self.scene_rt, &self.prev_scene_rt) {
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &src.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &dst.texture,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: src.width,
                        height: src.height,
                        depth_or_array_layers: 1,
                    },
                );
            }
        }

        // Upload both scene + UI geometry into one shared VBO/IBO so buffer writes never alias
        let mut vertices = Vec::new();
        let mut indices = Vec::new();
        let srgb_ui = self.surface_format.is_srgb();
        let scene_steps = build_render_steps(
            viewport,
            camera,
            scene_commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
        );
        let ui_steps = build_render_steps(
            viewport,
            CameraTransform::default(),
            ui_commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
        );
        self.upload_geometry(device, queue, &vertices, &indices);

        let mut uniforms = post_effect.to_uniforms();
        if srgb_ui {
            uniforms.transition_color[0] = srgb_to_linear(uniforms.transition_color[0]);
            uniforms.transition_color[1] = srgb_to_linear(uniforms.transition_color[1]);
            uniforms.transition_color[2] = srgb_to_linear(uniforms.transition_color[2]);
            uniforms.flash_rgba[0] = srgb_to_linear(uniforms.flash_rgba[0]);
            uniforms.flash_rgba[1] = srgb_to_linear(uniforms.flash_rgba[1]);
            uniforms.flash_rgba[2] = srgb_to_linear(uniforms.flash_rgba[2]);
        }
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&uniforms));

        self.ensure_depth_target(device, surf_w, surf_h);
        if scene_steps
            .iter()
            .chain(ui_steps.iter())
            .any(|s| matches!(s, RenderStep::AlphaGroup { .. }))
        {
            self.ensure_group_target(device, surf_w, surf_h);
        }
        let scissor = compute_scissor_rect(viewport, surf_w, surf_h);

        // Pass 1: Render world/portrait scene into offscreen `scene_rt`
        self.execute_render_steps_to_scene_rt(encoder, scissor, &scene_steps, clear_color);
        self.has_rendered_scene_rt = true;

        // Pass 2: Fullscreen GPU post-effect & transition composite onto `target_view`
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-gfx-post-effect-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
            rpass.set_pipeline(&self.pipeline_post);
            rpass.set_bind_group(0, self.post_bind_group.as_ref().unwrap(), &[]);
            rpass.draw(0..3, 0..1);
        }

        // Pass 3: Crisp HiDPI UI overlays directly onto `target_view` (LoadOp::Load)
        if !ui_steps.is_empty() {
            self.execute_render_steps_onto_loaded(
                encoder,
                target_view,
                scissor,
                &ui_steps,
                "ogw-gfx-ui-overlay-pass",
            );
        }
    }

    fn upload_geometry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        vertices: &[CompositorVertex],
        indices: &[u32],
    ) {
        if vertices.len() > self.vertex_capacity {
            let new_cap = vertices.len().next_power_of_two();
            self.vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ogw-gfx-vbo"),
                size: (new_cap * std::mem::size_of::<CompositorVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.vertex_capacity = new_cap;
        }
        if indices.len() > self.index_capacity {
            let new_cap = indices.len().next_power_of_two();
            self.index_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ogw-gfx-ibo"),
                size: (new_cap * std::mem::size_of::<u32>()) as u64,
                usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.index_capacity = new_cap;
        }
        if !vertices.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(vertices));
        }
        if !indices.is_empty() {
            queue.write_buffer(&self.index_buffer, 0, bytemuck::cast_slice(indices));
        }
    }

    fn execute_render_steps_to_scene_rt(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        scissor: [u32; 4],
        steps: &[RenderStep],
        clear_color: wgpu::Color,
    ) {
        let scene_view = &self.scene_rt.as_ref().unwrap().view;
        self.execute_render_steps(
            encoder,
            scene_view,
            scissor,
            steps,
            clear_color,
            "ogw-gfx-scene-offscreen-pass",
        );
    }

    fn execute_render_steps(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        scissor: [u32; 4],
        steps: &[RenderStep],
        clear_color: wgpu::Color,
        pass_label: &str,
    ) {
        if steps.is_empty() {
            let depth_view = &self.depth_target.as_ref().unwrap().view;
            let _rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(pass_label),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: target_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(1.0),
                        store: wgpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            return;
        }
        let mut color_load = wgpu::LoadOp::Clear(clear_color);
        self.run_steps_with_load(
            encoder,
            target_view,
            scissor,
            steps,
            &mut color_load,
            pass_label,
        );
    }

    fn execute_render_steps_onto_loaded(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        scissor: [u32; 4],
        steps: &[RenderStep],
        pass_label: &str,
    ) {
        let mut color_load = wgpu::LoadOp::Load;
        self.run_steps_with_load(
            encoder,
            target_view,
            scissor,
            steps,
            &mut color_load,
            pass_label,
        );
    }

    fn run_steps_with_load(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        scissor: [u32; 4],
        steps: &[RenderStep],
        color_load: &mut wgpu::LoadOp<wgpu::Color>,
        pass_label: &str,
    ) {
        let depth_view = &self.depth_target.as_ref().unwrap().view;
        for step in steps {
            match step {
                RenderStep::Batches(batches) => {
                    let load = *color_load;
                    *color_load = wgpu::LoadOp::Load;
                    let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some(pass_label),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: target_view,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load,
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                            view: depth_view,
                            depth_ops: Some(wgpu::Operations {
                                load: wgpu::LoadOp::Clear(1.0),
                                store: wgpu::StoreOp::Discard,
                            }),
                            stencil_ops: None,
                        }),
                        occlusion_query_set: None,
                        timestamp_writes: None,
                    });
                    rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                    self.draw_batches_in_pass(&mut rpass, batches);
                }
                RenderStep::AlphaGroup {
                    child_batches,
                    blit_index_start,
                    blit_index_count,
                } => {
                    // 1. Render child draws into transparent `group_rt` at full opacity.
                    {
                        let group_view = &self.group_rt.as_ref().unwrap().view;
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ogw-gfx-alpha-group-pass"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: group_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(1.0),
                                        store: wgpu::StoreOp::Discard,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            occlusion_query_set: None,
                            timestamp_writes: None,
                        });
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        self.draw_batches_in_pass(&mut rpass, child_batches);
                    }
                    // 2. Composite premultiplied `group_rt` onto `target_view` with unified group alpha.
                    {
                        let load = *color_load;
                        *color_load = wgpu::LoadOp::Load;
                        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                            label: Some("ogw-gfx-alpha-group-blit"),
                            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                                view: target_view,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load,
                                    store: wgpu::StoreOp::Store,
                                },
                            })],
                            depth_stencil_attachment: Some(
                                wgpu::RenderPassDepthStencilAttachment {
                                    view: depth_view,
                                    depth_ops: Some(wgpu::Operations {
                                        load: wgpu::LoadOp::Clear(1.0),
                                        store: wgpu::StoreOp::Discard,
                                    }),
                                    stencil_ops: None,
                                },
                            ),
                            occlusion_query_set: None,
                            timestamp_writes: None,
                        });
                        rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                        rpass.set_index_buffer(
                            self.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        rpass.set_pipeline(&self.pipeline_premultiplied);
                        rpass.set_bind_group(0, self.group_bind_group.as_ref().unwrap(), &[]);
                        rpass.draw_indexed(
                            *blit_index_start..(*blit_index_start + *blit_index_count),
                            0,
                            0..1,
                        );
                    }
                }
            }
        }
    }

    fn draw_batches_in_pass(&self, rpass: &mut wgpu::RenderPass<'_>, batches: &[DrawBatch]) {
        if batches.is_empty() {
            return;
        }
        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
        let mut active_pipeline: Option<PipelineKind> = None;
        for batch in batches {
            if active_pipeline != Some(batch.pipeline) {
                let pipeline = match batch.pipeline {
                    PipelineKind::Alpha2d => &self.pipeline_alpha,
                    PipelineKind::Additive2d => &self.pipeline_additive,
                    PipelineKind::Multiply2d => &self.pipeline_multiply,
                    PipelineKind::AlphaDepth3d => &self.pipeline_depth_3d,
                    PipelineKind::AlphaDepth3dCulled => &self.pipeline_depth_3d_culled,
                    PipelineKind::AlphaDepth3dNoWrite => &self.pipeline_depth_3d_nowrite,
                    PipelineKind::AlphaDepth3dNoWriteCulled => {
                        &self.pipeline_depth_3d_nowrite_culled
                    }
                    PipelineKind::OpaqueDepth3d => &self.pipeline_opaque_3d,
                    PipelineKind::OpaqueDepth3dCulled => &self.pipeline_opaque_3d_culled,
                    PipelineKind::AlphaTestDepth3d => &self.pipeline_alphatest_3d,
                    PipelineKind::AlphaTestDepth3dCulled => &self.pipeline_alphatest_3d_culled,
                };
                rpass.set_pipeline(pipeline);
                active_pipeline = Some(batch.pipeline);
            }
            let tex_entry = match &batch.texture {
                TextureRef::SolidWhite => &self.white_tex,
                TextureRef::GlyphAtlas => &self.glyph_tex,
                TextureRef::Cached(key) => self.cached_textures.get(key).unwrap_or(&self.white_tex),
            };
            let bind_group = if batch.wrap_repeat {
                &tex_entry.repeat_bind_group
            } else {
                &tex_entry.bind_group
            };
            rpass.set_bind_group(0, bind_group, &[]);
            rpass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }

    /// Reads back the last rendered GPU scene (from `scene_rt`) and downscales it to a `160×90`
    /// `RGBA8888` thumbnail (handling both RGBA and BGRA surface formats cleanly).
    pub fn capture_last_scene_thumbnail_rgba(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        viewport: ViewportRect,
        dst_w: u32,
        dst_h: u32,
    ) -> Option<Vec<u8>> {
        if !self.has_rendered_scene_rt {
            return None;
        }
        let rt = self.scene_rt.as_ref()?;
        let is_bgra = matches!(
            self.surface_format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let is_rgba = matches!(
            self.surface_format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb
        );
        if !is_bgra && !is_rgba {
            return None;
        }

        let crop_x = viewport.offset_x.floor().max(0.0) as u32;
        let crop_y = viewport.offset_y.floor().max(0.0) as u32;
        let crop_w = (viewport.width.floor() as u32)
            .min(rt.width.saturating_sub(crop_x))
            .max(1);
        let crop_h = (viewport.height.floor() as u32)
            .min(rt.height.saturating_sub(crop_y))
            .max(1);

        let unpadded_bpr = crop_w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let buf_size = u64::from(padded_bpr) * u64::from(crop_h);

        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-thumb-readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ogw-gfx-thumb-copy"),
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &rt.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: crop_x,
                    y: crop_y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(crop_h),
                },
            },
            wgpu::Extent3d {
                width: crop_w,
                height: crop_h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        if rx.recv().ok()?.is_err() {
            return None;
        }

        let mapped = slice.get_mapped_range();
        let mut rgba = vec![0u8; (crop_w as usize) * (crop_h as usize) * 4];
        for y in 0..crop_h as usize {
            let src_row =
                &mapped[y * padded_bpr as usize..y * padded_bpr as usize + unpadded_bpr as usize];
            let dst_row = &mut rgba[y * unpadded_bpr as usize..(y + 1) * unpadded_bpr as usize];
            if is_bgra {
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            } else {
                dst_row.copy_from_slice(src_row);
            }
        }
        drop(mapped);
        staging.unmap();

        Some(crate::image_io::downscale_rgba_bilinear(
            crop_w, crop_h, &rgba, dst_w, dst_h,
        ))
    }

    /// Captures a post-effect, pre-UI scene thumbnail by running the fullscreen post-effect
    /// pass into a temporary offscreen target without mutating compositor render targets or
    /// pass state. Returns `RGBA8888` bytes of size `dst_w * dst_h * 4`.
    pub fn capture_post_effect_thumbnail_rgba(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        dst_w: u32,
        dst_h: u32,
    ) -> Option<Vec<u8>> {
        if !self.has_rendered_scene_rt || dst_w == 0 || dst_h == 0 {
            return None;
        }
        let rt = self.scene_rt.as_ref()?;
        let post_bg = self.post_bind_group.as_ref()?;
        let is_bgra = matches!(
            self.surface_format,
            wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb
        );
        let is_rgba = matches!(
            self.surface_format,
            wgpu::TextureFormat::Rgba8Unorm | wgpu::TextureFormat::Rgba8UnormSrgb
        );
        if !is_bgra && !is_rgba {
            return None;
        }

        // Render up to 2× target resolution (capped by scene_rt) for crisp bilinear downscaling.
        let render_w = dst_w.saturating_mul(2).clamp(1, rt.width.max(1));
        let render_h = dst_h.saturating_mul(2).clamp(1, rt.height.max(1));
        let temp_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ogw-gfx-post-thumb-rt"),
            size: wgpu::Extent3d {
                width: render_w,
                height: render_h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.surface_format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let temp_view = temp_tex.create_view(&wgpu::TextureViewDescriptor::default());

        let unpadded_bpr = render_w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let buf_size = u64::from(padded_bpr) * u64::from(render_h);
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-post-thumb-readback"),
            size: buf_size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ogw-gfx-post-thumb-encoder"),
        });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-gfx-post-thumb-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &temp_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            rpass.set_pipeline(&self.pipeline_post);
            rpass.set_bind_group(0, post_bg, &[]);
            rpass.draw(0..3, 0..1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &temp_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded_bpr),
                    rows_per_image: Some(render_h),
                },
            },
            wgpu::Extent3d {
                width: render_w,
                height: render_h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));

        let slice = staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        if rx.recv().ok()?.is_err() {
            return None;
        }

        let mapped = slice.get_mapped_range();
        let mut rgba = vec![0u8; (render_w as usize) * (render_h as usize) * 4];
        for y in 0..render_h as usize {
            let src_row =
                &mapped[y * padded_bpr as usize..y * padded_bpr as usize + unpadded_bpr as usize];
            let dst_row = &mut rgba[y * unpadded_bpr as usize..(y + 1) * unpadded_bpr as usize];
            if is_bgra {
                for (s, d) in src_row
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_row.as_chunks_mut::<4>().0.iter_mut())
                {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = s[3];
                }
            } else {
                dst_row.copy_from_slice(src_row);
            }
        }
        drop(mapped);
        staging.unmap();

        if render_w == dst_w && render_h == dst_h {
            Some(rgba)
        } else {
            Some(crate::image_io::downscale_rgba_bilinear(
                render_w, render_h, &rgba, dst_w, dst_h,
            ))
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

fn compute_scissor_rect(viewport: ViewportRect, surf_w: u32, surf_h: u32) -> [u32; 4] {
    let scissor_x = viewport.offset_x.floor().max(0.0) as u32;
    let scissor_y = viewport.offset_y.floor().max(0.0) as u32;
    let scissor_w = (viewport.width.ceil() as u32)
        .min(surf_w.saturating_sub(scissor_x))
        .max(1);
    let scissor_h = (viewport.height.ceil() as u32)
        .min(surf_h.saturating_sub(scissor_y))
        .max(1);
    [scissor_x, scissor_y, scissor_w, scissor_h]
}

fn build_render_steps(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
    srgb_ui_colors: bool,
    vertices: &mut Vec<CompositorVertex>,
    indices: &mut Vec<u32>,
) -> Vec<RenderStep> {
    let mut steps: Vec<RenderStep> = Vec::new();
    let mut current_batches: Vec<DrawBatch> = Vec::new();

    for cmd in commands {
        match cmd {
            DrawCommand::AlphaGroup {
                commands: inner,
                alpha,
            } => {
                let a = alpha.clamp(0.0, 1.0);
                if a <= 0.0005 || inner.is_empty() {
                    continue;
                }
                if a >= 0.999 {
                    append_indexed_commands(
                        viewport,
                        camera,
                        inner,
                        srgb_ui_colors,
                        vertices,
                        indices,
                        &mut current_batches,
                    );
                    continue;
                }
                let mut child_batches = Vec::new();
                append_indexed_commands(
                    viewport,
                    camera,
                    inner,
                    srgb_ui_colors,
                    vertices,
                    indices,
                    &mut child_batches,
                );
                if child_batches.is_empty() {
                    continue;
                }
                if !current_batches.is_empty() {
                    steps.push(RenderStep::Batches(std::mem::take(&mut current_batches)));
                }
                let base_v = vertices.len() as u32;
                let blit_index_start = indices.len() as u32;
                let c = [a, a, a, a];
                vertices.extend_from_slice(&[
                    CompositorVertex {
                        pos: [-1.0, 1.0, 0.0],
                        uv: [0.0, 0.0],
                        color: c,
                        alpha_threshold: 0.0,
                    },
                    CompositorVertex {
                        pos: [1.0, 1.0, 0.0],
                        uv: [1.0, 0.0],
                        color: c,
                        alpha_threshold: 0.0,
                    },
                    CompositorVertex {
                        pos: [1.0, -1.0, 0.0],
                        uv: [1.0, 1.0],
                        color: c,
                        alpha_threshold: 0.0,
                    },
                    CompositorVertex {
                        pos: [-1.0, -1.0, 0.0],
                        uv: [0.0, 1.0],
                        color: c,
                        alpha_threshold: 0.0,
                    },
                ]);
                indices.extend_from_slice(&[
                    base_v,
                    base_v + 1,
                    base_v + 2,
                    base_v,
                    base_v + 2,
                    base_v + 3,
                ]);
                steps.push(RenderStep::AlphaGroup {
                    child_batches,
                    blit_index_start,
                    blit_index_count: 6,
                });
            }
            other => {
                append_single_command(
                    viewport,
                    camera,
                    other,
                    srgb_ui_colors,
                    vertices,
                    indices,
                    &mut current_batches,
                );
            }
        }
    }

    if !current_batches.is_empty() {
        steps.push(RenderStep::Batches(current_batches));
    }
    steps
}

#[cfg(test)]
fn build_indexed_batches(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
) -> (Vec<CompositorVertex>, Vec<u32>, Vec<DrawBatch>) {
    let mut vertices: Vec<CompositorVertex> = Vec::with_capacity(commands.len() * 8);
    let mut indices: Vec<u32> = Vec::with_capacity(commands.len() * 12);
    let mut batches: Vec<DrawBatch> = Vec::new();
    append_indexed_commands(
        viewport,
        camera,
        commands,
        false,
        &mut vertices,
        &mut indices,
        &mut batches,
    );
    (vertices, indices, batches)
}

fn append_indexed_commands(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
    srgb_ui_colors: bool,
    vertices: &mut Vec<CompositorVertex>,
    indices: &mut Vec<u32>,
    batches: &mut Vec<DrawBatch>,
) {
    for cmd in commands {
        append_single_command(
            viewport,
            camera,
            cmd,
            srgb_ui_colors,
            vertices,
            indices,
            batches,
        );
    }
}

fn append_single_command(
    viewport: ViewportRect,
    camera: CameraTransform,
    cmd: &DrawCommand,
    srgb_ui_colors: bool,
    vertices: &mut Vec<CompositorVertex>,
    indices: &mut Vec<u32>,
    batches: &mut Vec<DrawBatch>,
) {
    match cmd {
        DrawCommand::Quad(q) => {
            if q.color[3] <= 0.0005 || q.rect[2] <= 0.0 || q.rect[3] <= 0.0 {
                return;
            }
            let r = if q.apply_camera {
                camera.apply_rect(q.rect)
            } else {
                q.rect
            };
            let p0 = viewport.virtual_to_ndc(r[0], r[1]);
            let p1 = viewport.virtual_to_ndc(r[0] + r[2], r[1]);
            let p2 = viewport.virtual_to_ndc(r[0] + r[2], r[1] + r[3]);
            let p3 = viewport.virtual_to_ndc(r[0], r[1] + r[3]);

            let [u0, v0, u1, v1] = q.uv;
            // Convert sRGB-authored solid/text UI quad colors to linear when targeting an
            // sRGB surface so hardware linear→sRGB encoding reproduces exact authored colors
            // without shifting game artwork textures (`TextureRef::Cached`).
            let c = if srgb_ui_colors
                && matches!(q.texture, TextureRef::SolidWhite | TextureRef::GlyphAtlas)
            {
                srgb_to_linear_rgba(q.color)
            } else {
                q.color
            };
            let base_v = vertices.len() as u32;
            let idx_start = indices.len() as u32;
            vertices.extend_from_slice(&[
                CompositorVertex {
                    pos: [p0[0], p0[1], 0.0],
                    uv: [u0, v0],
                    color: c,
                    alpha_threshold: 0.0,
                },
                CompositorVertex {
                    pos: [p1[0], p1[1], 0.0],
                    uv: [u1, v0],
                    color: c,
                    alpha_threshold: 0.0,
                },
                CompositorVertex {
                    pos: [p2[0], p2[1], 0.0],
                    uv: [u1, v1],
                    color: c,
                    alpha_threshold: 0.0,
                },
                CompositorVertex {
                    pos: [p3[0], p3[1], 0.0],
                    uv: [u0, v1],
                    color: c,
                    alpha_threshold: 0.0,
                },
            ]);
            indices.extend_from_slice(&[
                base_v,
                base_v + 1,
                base_v + 2,
                base_v,
                base_v + 2,
                base_v + 3,
            ]);
            push_batch(
                batches,
                &q.texture,
                false,
                PipelineKind::Alpha2d,
                idx_start,
                6,
            );
        }
        DrawCommand::Mesh(m) => {
            if m.color[3] <= 0.0005
                || m.positions.is_empty()
                || m.positions.len() != m.uvs.len()
                || m.indices.len() < 3
            {
                return;
            }
            let base_v = vertices.len() as u32;
            let idx_start = indices.len() as u32;
            let n_verts = m.positions.len();
            let c = m.color;
            let depths_ref = m.depths.as_deref();

            for i in 0..n_verts {
                let mut vpt = m.transform.apply_point(m.positions[i]);
                if m.apply_camera {
                    vpt = camera.apply_point(vpt);
                }
                let ndc = viewport.virtual_to_ndc(vpt[0], vpt[1]);
                let z = depths_ref
                    .and_then(|ds| ds.get(i).copied())
                    .unwrap_or(0.0)
                    .clamp(0.0, 1.0);
                vertices.push(CompositorVertex {
                    pos: [ndc[0], ndc[1], z],
                    uv: m.uvs[i],
                    color: c,
                    alpha_threshold: 0.0,
                });
            }

            let mut pushed_indices = 0u32;
            for tri in m.indices.as_chunks::<3>().0 {
                let i0 = usize::from(tri[0]);
                let i1 = usize::from(tri[1]);
                let i2 = usize::from(tri[2]);
                if i0 < n_verts && i1 < n_verts && i2 < n_verts {
                    indices.push(base_v + i0 as u32);
                    indices.push(base_v + i1 as u32);
                    indices.push(base_v + i2 as u32);
                    pushed_indices += 3;
                }
            }
            if pushed_indices > 0 {
                let pipeline = if m.depth_test || m.depth_write {
                    if m.depth_test && !m.depth_write {
                        if m.cull_backface {
                            PipelineKind::AlphaDepth3dNoWriteCulled
                        } else {
                            PipelineKind::AlphaDepth3dNoWrite
                        }
                    } else if m.cull_backface {
                        PipelineKind::AlphaDepth3dCulled
                    } else {
                        PipelineKind::AlphaDepth3d
                    }
                } else {
                    match m.blend_mode {
                        BlendMode::Alpha => PipelineKind::Alpha2d,
                        BlendMode::Additive => PipelineKind::Additive2d,
                        BlendMode::Multiply => PipelineKind::Multiply2d,
                    }
                };
                push_batch(
                    batches,
                    &m.texture,
                    false,
                    pipeline,
                    idx_start,
                    pushed_indices,
                );
            }
        }
        DrawCommand::Mesh3d(m) => {
            if !m.color[3].is_finite()
                || m.color[3] <= 0.0005
                || m.positions.is_empty()
                || m.positions.len() != m.uvs.len()
                || m.positions.len() != m.depths.len()
                || m.indices.len() < 3
            {
                return;
            }
            let base_v = vertices.len() as u32;
            let idx_start = indices.len() as u32;
            let n_verts = m.positions.len();
            let vcols = m.vertex_colors.as_deref();
            let alpha_threshold = match m.alpha_mode {
                AlphaMode::AlphaTest { threshold } => threshold.clamp(0.0, 1.0),
                AlphaMode::Opaque | AlphaMode::AlphaBlend => 0.0,
            };

            for i in 0..n_verts {
                let mut vpt = m.transform.apply_point(m.positions[i]);
                if m.apply_camera {
                    vpt = camera.apply_point(vpt);
                }
                let ndc = viewport.virtual_to_ndc(vpt[0], vpt[1]);
                let z = m.depths[i].clamp(0.0, 1.0);
                let vc = vcols.and_then(|cs| cs.get(i).copied()).unwrap_or([1.0; 4]);
                let color = [
                    sanitize_mesh3d_channel(vc[0] * m.color[0], 1.25, 1.0),
                    sanitize_mesh3d_channel(vc[1] * m.color[1], 1.25, 1.0),
                    sanitize_mesh3d_channel(vc[2] * m.color[2], 1.25, 1.0),
                    sanitize_mesh3d_channel(vc[3] * m.color[3], 1.0, 0.0),
                ];
                vertices.push(CompositorVertex {
                    pos: [ndc[0], ndc[1], z],
                    uv: m.uvs[i],
                    color,
                    alpha_threshold,
                });
            }

            let mut pushed_indices = 0u32;
            for tri in m.indices.as_chunks::<3>().0 {
                let i0 = usize::from(tri[0]);
                let i1 = usize::from(tri[1]);
                let i2 = usize::from(tri[2]);
                if i0 < n_verts && i1 < n_verts && i2 < n_verts {
                    indices.push(base_v + i0 as u32);
                    indices.push(base_v + i1 as u32);
                    indices.push(base_v + i2 as u32);
                    pushed_indices += 3;
                }
            }
            if pushed_indices > 0 {
                let pipeline = match m.alpha_mode {
                    AlphaMode::Opaque => {
                        if m.cull_backface {
                            PipelineKind::OpaqueDepth3dCulled
                        } else {
                            PipelineKind::OpaqueDepth3d
                        }
                    }
                    AlphaMode::AlphaTest { .. } => {
                        if m.cull_backface {
                            PipelineKind::AlphaTestDepth3dCulled
                        } else {
                            PipelineKind::AlphaTestDepth3d
                        }
                    }
                    AlphaMode::AlphaBlend => {
                        if m.depth_test && !m.depth_write {
                            if m.cull_backface {
                                PipelineKind::AlphaDepth3dNoWriteCulled
                            } else {
                                PipelineKind::AlphaDepth3dNoWrite
                            }
                        } else if m.depth_test || m.depth_write {
                            if m.cull_backface {
                                PipelineKind::AlphaDepth3dCulled
                            } else {
                                PipelineKind::AlphaDepth3d
                            }
                        } else {
                            PipelineKind::Alpha2d
                        }
                    }
                };
                push_batch(
                    batches,
                    &m.texture,
                    m.wrap_repeat,
                    pipeline,
                    idx_start,
                    pushed_indices,
                );
            }
        }
        DrawCommand::AlphaGroup { commands, alpha } => {
            if *alpha > 0.0005 {
                append_indexed_commands(
                    viewport,
                    camera,
                    commands,
                    srgb_ui_colors,
                    vertices,
                    indices,
                    batches,
                );
            }
        }
    }
}

#[inline]
fn sanitize_mesh3d_channel(v: f32, max_val: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, max_val)
    } else {
        fallback
    }
}

fn push_batch(
    batches: &mut Vec<DrawBatch>,
    texture: &TextureRef,
    wrap_repeat: bool,
    pipeline: PipelineKind,
    index_start: u32,
    index_count: u32,
) {
    if let Some(last) = batches.last_mut() {
        if last.texture == *texture && last.wrap_repeat == wrap_repeat && last.pipeline == pipeline
        {
            last.index_count += index_count;
            return;
        }
    }
    batches.push(DrawBatch {
        texture: texture.clone(),
        wrap_repeat,
        pipeline,
        index_start,
        index_count,
    });
}

#[allow(clippy::too_many_arguments)]
fn create_blend_pipeline(
    device: &wgpu::Device,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    surface_format: wgpu::TextureFormat,
    label: &str,
    frag_entry: &str,
    blend: Option<wgpu::BlendState>,
    depth_test: bool,
    depth_write: bool,
    cull_mode: Option<wgpu::Face>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            buffers: &[wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<CompositorVertex>() as wgpu::BufferAddress,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &[
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x3,
                        offset: 0,
                        shader_location: 0,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x2,
                        offset: 12,
                        shader_location: 1,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32x4,
                        offset: 20,
                        shader_location: 2,
                    },
                    wgpu::VertexAttribute {
                        format: wgpu::VertexFormat::Float32,
                        offset: 36,
                        shader_location: 3,
                    },
                ],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(frag_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: wgpu::TextureFormat::Depth32Float,
            depth_write_enabled: depth_write,
            depth_compare: if depth_test {
                wgpu::CompareFunction::LessEqual
            } else {
                wgpu::CompareFunction::Always
            },
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}

#[allow(clippy::too_many_arguments)]
fn create_gpu_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    layout: &wgpu::BindGroupLayout,
    sampler_clamp: &wgpu::Sampler,
    sampler_repeat: &wgpu::Sampler,
    label: &str,
    width: u32,
    height: u32,
    rgba: &[u8],
    format: wgpu::TextureFormat,
) -> GpuTextureEntry {
    let w = width.max(1);
    let h = height.max(1);
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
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
        extent,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler_clamp),
            },
        ],
    });
    let repeat_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler_repeat),
            },
        ],
    });
    GpuTextureEntry {
        _texture: texture,
        bind_group,
        repeat_bind_group,
        width: w,
        height: h,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewport_preserves_psp_aspect_ratio_and_inverts_coordinates() {
        let vp = ViewportRect::fit_aspect(1920, 1080);
        assert!((vp.height - 1080.0).abs() < 0.01);
        assert!(vp.offset_x > 0.0);
        assert_eq!(vp.offset_y, 0.0);

        let center_ndc = vp.virtual_to_ndc(240.0, 136.0);
        assert!(center_ndc[0].abs() < 1e-4);
        assert!(center_ndc[1].abs() < 1e-4);

        let back = vp.physical_to_virtual(vp.offset_x + vp.width * 0.5, vp.height * 0.5);
        let (vx, vy) = back.unwrap();
        assert!((vx - 240.0).abs() < 0.01);
        assert!((vy - 136.0).abs() < 0.01);

        let tall = ViewportRect::fit_aspect(800, 600);
        assert_eq!(tall.offset_x, 0.0);
        assert!(tall.offset_y > 0.0);
        assert!(tall.physical_to_virtual(400.0, 1.0).is_none());
    }

    #[test]
    fn camera_transform_pans_and_zooms_around_center() {
        let cam = CameraTransform {
            offset_x: 10.0,
            offset_y: -5.0,
            zoom: 2.0,
        };
        let r = cam.apply_rect([0.0, 0.0, 480.0, 272.0]);
        assert!((r[2] - 960.0).abs() < 1e-4);
        assert!((r[3] - 544.0).abs() < 1e-4);
        assert!((r[0] - (-220.0)).abs() < 1e-4);
        assert!((r[1] - (-146.0)).abs() < 1e-4);
    }

    #[test]
    fn batches_interleaved_quads_and_indexed_meshes_by_texture_and_blend_mode() {
        let vp = ViewportRect::fit_aspect(960, 544);
        let cam = CameraTransform::default();

        let mesh_a = MeshCommand {
            texture: TextureRef::Cached("tex0".into()),
            positions: vec![[0.0, 0.0], [100.0, 0.0], [50.0, 100.0]],
            depths: None,
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            indices: vec![0, 1, 2],
            color: [1.0, 1.0, 1.0, 1.0],
            blend_mode: BlendMode::Alpha,
            transform: MeshTransform {
                pivot: [50.0, 50.0],
                scale: [2.0, 2.0],
                translate: [240.0, 136.0],
            },
            apply_camera: true,
            depth_test: false,
            depth_write: false,
            cull_backface: false,
        };
        let mut mesh_b = mesh_a.clone();
        mesh_b.blend_mode = BlendMode::Alpha; // merges with mesh_a!
        let mut mesh_c = mesh_a.clone();
        mesh_c.blend_mode = BlendMode::Additive; // starts new batch!
        let mesh_3d = MeshCommand::projected_3d(
            "tex0",
            vec![[100.0, 50.0], [200.0, 50.0], [150.0, 150.0]],
            vec![0.2, 0.4, 0.6],
            vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            vec![0, 1, 2],
            [1.0, 1.0, 1.0, 1.0],
            true,
            true,
            true,
            false,
        );

        let commands = vec![
            DrawCommand::Quad(QuadCommand::solid_hud(
                [0.0, 0.0, 480.0, 272.0],
                [0.1, 0.1, 0.1, 1.0],
            )),
            DrawCommand::Mesh(mesh_a),
            DrawCommand::Mesh(mesh_b),
            DrawCommand::Mesh(mesh_c),
            DrawCommand::Mesh(mesh_3d),
        ];

        let (verts, idxs, batches) = build_indexed_batches(vp, cam, &commands);
        assert_eq!(verts.len(), 4 + 3 + 3 + 3 + 3);
        assert_eq!(idxs.len(), 6 + 3 + 3 + 3 + 3);
        assert_eq!(batches.len(), 4);
        assert_eq!(batches[0].index_count, 6);
        assert_eq!(batches[1].pipeline, PipelineKind::Alpha2d);
        assert_eq!(batches[1].index_count, 6);
        assert_eq!(batches[2].pipeline, PipelineKind::Additive2d);
        assert_eq!(batches[2].index_count, 3);
        assert_eq!(batches[3].pipeline, PipelineKind::AlphaDepth3dCulled);
        assert!((verts[13].pos[2] - 0.2).abs() < 1e-5);
        assert!((verts[15].pos[2] - 0.6).abs() < 1e-5);
    }

    #[test]
    fn packs_gpu_transition_and_post_filter_uniforms_cleanly() {
        let idle = PostEffectState::default();
        assert!(idle.is_identity());
        let u_idle = idle.to_uniforms();
        assert_eq!(u_idle.transition_params[0], 0.0);
        assert_eq!(u_idle.filter_params[0], 0.0);

        assert_eq!(
            TransitionKind::from_script_mode(0),
            TransitionKind::Crossfade
        );
        assert_eq!(
            TransitionKind::from_script_mode(1),
            TransitionKind::WipeLeft
        );
        assert_eq!(TransitionKind::from_script_mode(5), TransitionKind::IrisIn);
        assert_eq!(TransitionKind::from_script_mode(6), TransitionKind::Curtain);

        let active = PostEffectState {
            transition_kind: TransitionKind::IrisIn,
            transition_progress: 0.45,
            transition_softness: 0.08,
            transition_to_color: true,
            transition_color: [0.0, 0.0, 0.0],
            flash_color: [1.0, 0.9, 0.8],
            flash_alpha: 0.35,
            filter_kind: ColorFilterKind::Sepia,
            filter_strength: 0.85,
            filter_tint: [1.1, 0.9, 0.75],
            vignette_strength: 0.4,
            shake_offset_uv: [0.015, -0.01],
        };
        assert!(!active.is_identity());
        let u = active.to_uniforms();
        assert_eq!(u.transition_params[0], 6.0);
        assert!((u.transition_params[1] - 0.45).abs() < 1e-5);
        assert_eq!(u.transition_params[3], 1.0);
        assert_eq!(u.filter_params[0], 1.0);
        assert!((u.filter_params[1] - 0.85).abs() < 1e-5);
        assert!((u.flash_rgba[3] - 0.35).abs() < 1e-5);
        assert!((u.tint_and_shake[3] - 0.015).abs() < 1e-5);
        assert!((u.extra[0] - (-0.01)).abs() < 1e-5);
        assert_eq!(std::mem::size_of::<PostEffectUniforms>(), 96);
    }

    #[test]
    fn splits_fading_alpha_group_into_isolated_render_step_and_inlines_opaque_groups() {
        let vp = ViewportRect::fit_aspect(960, 544);
        let cam = CameraTransform::default();
        let bg = DrawCommand::Quad(QuadCommand::textured_world(
            "bg",
            [0.0, 0.0, 480.0, 272.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
        let head_a = DrawCommand::Quad(QuadCommand::textured_world(
            "face",
            [100.0, 50.0, 80.0, 80.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
        let head_b = DrawCommand::Quad(QuadCommand::textured_world(
            "hair",
            [100.0, 50.0, 80.0, 80.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
        let fg = DrawCommand::Quad(QuadCommand::solid_hud(
            [0.0, 200.0, 480.0, 72.0],
            [0.0, 0.0, 0.0, 0.8],
        ));

        // Fading group (alpha = 0.5) isolates child batches into an offscreen AlphaGroup step
        let fading_cmds = vec![
            bg.clone(),
            DrawCommand::AlphaGroup {
                commands: vec![head_a.clone(), head_b.clone()],
                alpha: 0.5,
            },
            fg.clone(),
        ];
        let mut verts = Vec::new();
        let mut idxs = Vec::new();
        let steps = build_render_steps(vp, cam, &fading_cmds, false, &mut verts, &mut idxs);
        assert_eq!(steps.len(), 3);
        assert!(matches!(steps[0], RenderStep::Batches(_)));
        match &steps[1] {
            RenderStep::AlphaGroup {
                child_batches,
                blit_index_start,
                blit_index_count,
            } => {
                assert_eq!(child_batches.len(), 2);
                assert_eq!(*blit_index_count, 6);
                let blit_v = verts[idxs[*blit_index_start as usize] as usize];
                assert_eq!(blit_v.color, [0.5, 0.5, 0.5, 0.5]);
            }
            other => panic!("expected AlphaGroup step, got {other:?}"),
        }
        assert!(matches!(steps[2], RenderStep::Batches(_)));

        // Opaque group (alpha = 1.0) flattens inline into a single Batches step with zero extra passes
        let opaque_cmds = vec![
            bg,
            DrawCommand::AlphaGroup {
                commands: vec![head_a, head_b],
                alpha: 1.0,
            },
            fg,
        ];
        let mut o_verts = Vec::new();
        let mut o_idxs = Vec::new();
        let o_steps = build_render_steps(vp, cam, &opaque_cmds, false, &mut o_verts, &mut o_idxs);
        assert_eq!(o_steps.len(), 1);
        assert!(matches!(o_steps[0], RenderStep::Batches(ref bs) if bs.len() == 4));
    }

    #[test]
    fn batches_mesh3d_opaque_alphatest_alphablend_and_repeat_sampler() {
        let vp = ViewportRect::fit_aspect(960, 544);
        let cam = CameraTransform::default();
        let make = |alpha_mode: AlphaMode, wrap_repeat: bool, depth_write: bool| {
            DrawCommand::Mesh3d(Mesh3dCommand {
                texture: TextureRef::Cached("char".into()),
                positions: vec![[10.0, 10.0], [50.0, 10.0], [30.0, 60.0]],
                depths: vec![0.2, 0.3, 0.4],
                uvs: vec![[0.0, 0.0], [2.5, 0.0], [1.2, 1.8]],
                vertex_colors: Some(vec![
                    [0.8, 0.8, 0.8, 1.0],
                    [0.9, 0.9, 0.9, 1.0],
                    [1.0, 1.0, 1.0, 1.0],
                ]),
                indices: vec![0, 1, 2],
                color: [1.0, 1.0, 1.0, 1.0],
                alpha_mode,
                wrap_repeat,
                transform: MeshTransform::IDENTITY,
                apply_camera: false,
                depth_test: true,
                depth_write,
                cull_backface: false,
            })
        };

        let cmds = vec![
            make(AlphaMode::Opaque, true, true),
            make(AlphaMode::Opaque, true, true),  // merges
            make(AlphaMode::Opaque, false, true), // splits on wrap_repeat
            make(AlphaMode::AlphaTest { threshold: 0.2 }, true, true),
            make(AlphaMode::AlphaBlend, true, false),
        ];

        let (verts, _idxs, batches) = build_indexed_batches(vp, cam, &cmds);
        assert_eq!(batches.len(), 4);
        assert_eq!(batches[0].pipeline, PipelineKind::OpaqueDepth3d);
        assert!(batches[0].wrap_repeat);
        assert_eq!(batches[0].index_count, 6);
        assert_eq!(batches[1].pipeline, PipelineKind::OpaqueDepth3d);
        assert!(!batches[1].wrap_repeat);
        assert_eq!(batches[2].pipeline, PipelineKind::AlphaTestDepth3d);
        assert_eq!(batches[3].pipeline, PipelineKind::AlphaDepth3dNoWrite);
        assert!((verts[9].alpha_threshold - 0.2).abs() < 1e-5);
        assert!((verts[0].color[0] - 0.8).abs() < 1e-5);
        assert!((verts[2].color[0] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn sanitizes_mesh3d_vertex_colors_without_nans_and_preserves_headroom() {
        let vp = ViewportRect::fit_aspect(960, 544);
        let cam = CameraTransform::default();
        let cmds = vec![DrawCommand::Mesh3d(Mesh3dCommand {
            texture: TextureRef::Cached("char".into()),
            positions: vec![[10.0, 10.0], [50.0, 10.0], [30.0, 60.0]],
            depths: vec![0.2, 0.3, 0.4],
            uvs: vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]],
            vertex_colors: Some(vec![
                [1.18, 2.5, -0.4, 1.5],
                [f32::NAN, f32::INFINITY, f32::NEG_INFINITY, f32::NAN],
                [0.6, 0.7, 0.8, 1.0],
            ]),
            indices: vec![0, 1, 2],
            color: [1.0, 1.0, 1.0, 1.0],
            alpha_mode: AlphaMode::Opaque,
            wrap_repeat: true,
            transform: MeshTransform::IDENTITY,
            apply_camera: false,
            depth_test: true,
            depth_write: true,
            cull_backface: false,
        })];

        let (verts, _idxs, batches) = build_indexed_batches(vp, cam, &cmds);
        assert_eq!(batches.len(), 1);
        assert_eq!(verts[0].color, [1.18, 1.25, 0.0, 1.0]);
        assert_eq!(verts[1].color, [1.0, 1.0, 1.0, 0.0]);
        assert_eq!(verts[2].color, [0.6, 0.7, 0.8, 1.0]);
    }

    #[test]
    fn converts_srgb_ui_colors_to_linear_without_shifting_cached_textures() {
        assert_eq!(srgb_to_linear(0.0), 0.0);
        assert_eq!(srgb_to_linear(1.0), 1.0);
        // Dark navy panel [0.05, 0.07, 0.13, 0.84] must map far below 0.05 linear
        let navy = srgb_to_linear_rgba([0.05, 0.07, 0.13, 0.84]);
        assert!((navy[0] - 0.00387).abs() < 0.0005, "got {:?}", navy);
        assert!((navy[1] - 0.00605).abs() < 0.0005, "got {:?}", navy);
        assert!((navy[2] - 0.01521).abs() < 0.0005, "got {:?}", navy);
        assert_eq!(navy[3], 0.84);
        // Mid-grey sRGB 0.5 -> ~0.214 linear
        assert!((srgb_to_linear(0.5) - 0.21404).abs() < 0.0005);

        // Linear region <= 0.04045
        assert!((srgb_to_linear(0.04045) - (0.04045 / 12.92)).abs() < 1e-5);

        // Verify compositor converts SolidWhite and GlyphAtlas only when srgb_ui_colors=true,
        // leaving TextureRef::Cached untouched!
        let vp = ViewportRect::fit_aspect(960, 544);
        let cam = CameraTransform::default();
        let cmds = vec![
            DrawCommand::Quad(QuadCommand::solid_hud(
                [0.0, 0.0, 100.0, 50.0],
                [0.05, 0.07, 0.13, 0.84],
            )),
            DrawCommand::Quad(QuadCommand::glyph(
                [10.0, 10.0, 12.0, 12.0],
                [0.0, 0.0, 0.5, 0.5],
                [0.5, 0.5, 0.5, 0.9],
            )),
            DrawCommand::Quad(QuadCommand::textured_world(
                "bg0",
                [0.0, 0.0, 480.0, 272.0],
                [0.5, 0.6, 0.7, 1.0],
            )),
        ];
        let mut verts = Vec::new();
        let mut idxs = Vec::new();
        let _ = build_render_steps(vp, cam, &cmds, true, &mut verts, &mut idxs);
        assert!((verts[0].color[0] - navy[0]).abs() < 1e-5);
        assert!((verts[4].color[0] - srgb_to_linear(0.5)).abs() < 1e-5);
        assert_eq!(verts[4].color[3], 0.9);
        assert_eq!(verts[8].color, [0.5, 0.6, 0.7, 1.0]);
    }
}
