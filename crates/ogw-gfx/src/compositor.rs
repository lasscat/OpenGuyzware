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

/// Ordered scene draw command interleaving 2D quads and indexed textured triangle meshes.
#[derive(Debug, Clone)]
pub enum DrawCommand {
    Quad(QuadCommand),
    Mesh(MeshCommand),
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct CompositorVertex {
    pos: [f32; 3],
    uv: [f32; 2],
    color: [f32; 4],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum PipelineKind {
    Alpha2d,
    Additive2d,
    Multiply2d,
    AlphaDepth3d,
    AlphaDepth3dCulled,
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
    width: u32,
    height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DrawBatch {
    texture: TextureRef,
    pipeline: PipelineKind,
    index_start: u32,
    index_count: u32,
}

const COMPOSITOR_SHADER_WGSL: &str = r#"
struct VertexInput {
    @location(0) pos: vec3<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) color: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    out.clip_pos = vec4<f32>(in.pos, 1.0);
    out.uv = in.uv;
    out.color = in.color;
    return out;
}

@group(0) @binding(0)
var t_diffuse: texture_2d<f32>;

@group(0) @binding(1)
var s_diffuse: sampler;

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let texel = textureSample(t_diffuse, s_diffuse, in.uv);
    return texel * in.color;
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
/// sprite tint/scale, screen fades, and camera transforms.
pub struct SceneCompositor {
    pipeline_alpha: wgpu::RenderPipeline,
    pipeline_additive: wgpu::RenderPipeline,
    pipeline_multiply: wgpu::RenderPipeline,
    pipeline_depth_3d: wgpu::RenderPipeline,
    pipeline_depth_3d_culled: wgpu::RenderPipeline,
    depth_target: Option<DepthAttachment>,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler_linear: wgpu::Sampler,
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
            wgpu::BlendState::ALPHA_BLENDING,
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
            wgpu::BlendState {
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
            },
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
            wgpu::BlendState {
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
            },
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
            wgpu::BlendState::ALPHA_BLENDING,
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
            wgpu::BlendState::ALPHA_BLENDING,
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

        let white_tex = create_gpu_texture(
            device,
            queue,
            &bind_group_layout,
            &sampler_linear,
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

        Self {
            pipeline_alpha,
            pipeline_additive,
            pipeline_multiply,
            pipeline_depth_3d,
            pipeline_depth_3d_culled,
            depth_target: None,
            bind_group_layout,
            sampler_linear,
            white_tex,
            glyph_tex,
            cached_textures: HashMap::new(),
            vertex_buffer,
            vertex_capacity: initial_vcap,
            index_buffer,
            index_capacity: initial_icap,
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
            key,
            w,
            h,
            rgba,
            wgpu::TextureFormat::Rgba8UnormSrgb,
        );
        self.cached_textures.insert(key.to_string(), entry);
    }

    /// Drops all cached scene textures (e.g. when switching discs or scripts).
    pub fn clear_texture_cache(&mut self) {
        self.cached_textures.clear();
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
        let (vertices, indices, batches) = build_indexed_batches(viewport, camera, commands);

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
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        }
        if !indices.is_empty() {
            queue.write_buffer(&self.index_buffer, 0, bytemuck::cast_slice(&indices));
        }

        let surf_w = viewport.surface_width.round().max(1.0) as u32;
        let surf_h = viewport.surface_height.round().max(1.0) as u32;
        self.ensure_depth_target(device, surf_w, surf_h);

        let scissor_x = viewport.offset_x.floor().max(0.0) as u32;
        let scissor_y = viewport.offset_y.floor().max(0.0) as u32;
        let scissor_w = (viewport.width.ceil() as u32)
            .min(surf_w.saturating_sub(scissor_x))
            .max(1);
        let scissor_h = (viewport.height.ceil() as u32)
            .min(surf_h.saturating_sub(scissor_y))
            .max(1);

        let depth_view = &self.depth_target.as_ref().unwrap().view;
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ogw-gfx-scene-pass"),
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

        rpass.set_scissor_rect(scissor_x, scissor_y, scissor_w, scissor_h);
        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);

        let mut active_pipeline: Option<PipelineKind> = None;
        for batch in &batches {
            if active_pipeline != Some(batch.pipeline) {
                let pipeline = match batch.pipeline {
                    PipelineKind::Alpha2d => &self.pipeline_alpha,
                    PipelineKind::Additive2d => &self.pipeline_additive,
                    PipelineKind::Multiply2d => &self.pipeline_multiply,
                    PipelineKind::AlphaDepth3d => &self.pipeline_depth_3d,
                    PipelineKind::AlphaDepth3dCulled => &self.pipeline_depth_3d_culled,
                };
                rpass.set_pipeline(pipeline);
                active_pipeline = Some(batch.pipeline);
            }

            let bind_group = match &batch.texture {
                TextureRef::SolidWhite => &self.white_tex.bind_group,
                TextureRef::GlyphAtlas => &self.glyph_tex.bind_group,
                TextureRef::Cached(key) => self
                    .cached_textures
                    .get(key)
                    .map(|e| &e.bind_group)
                    .unwrap_or(&self.white_tex.bind_group),
            };
            rpass.set_bind_group(0, bind_group, &[]);
            rpass.draw_indexed(
                batch.index_start..(batch.index_start + batch.index_count),
                0,
                0..1,
            );
        }
    }
}

fn build_indexed_batches(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
) -> (Vec<CompositorVertex>, Vec<u32>, Vec<DrawBatch>) {
    let mut vertices: Vec<CompositorVertex> = Vec::with_capacity(commands.len() * 8);
    let mut indices: Vec<u32> = Vec::with_capacity(commands.len() * 12);
    let mut batches: Vec<DrawBatch> = Vec::new();

    for cmd in commands {
        match cmd {
            DrawCommand::Quad(q) => {
                if q.color[3] <= 0.0005 || q.rect[2] <= 0.0 || q.rect[3] <= 0.0 {
                    continue;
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
                let c = q.color;
                let base_v = vertices.len() as u32;
                let idx_start = indices.len() as u32;
                vertices.extend_from_slice(&[
                    CompositorVertex {
                        pos: [p0[0], p0[1], 0.0],
                        uv: [u0, v0],
                        color: c,
                    },
                    CompositorVertex {
                        pos: [p1[0], p1[1], 0.0],
                        uv: [u1, v0],
                        color: c,
                    },
                    CompositorVertex {
                        pos: [p2[0], p2[1], 0.0],
                        uv: [u1, v1],
                        color: c,
                    },
                    CompositorVertex {
                        pos: [p3[0], p3[1], 0.0],
                        uv: [u0, v1],
                        color: c,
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
                    &mut batches,
                    &q.texture,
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
                    continue;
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
                        if m.cull_backface {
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
                        &mut batches,
                        &m.texture,
                        pipeline,
                        idx_start,
                        pushed_indices,
                    );
                }
            }
        }
    }

    (vertices, indices, batches)
}

fn push_batch(
    batches: &mut Vec<DrawBatch>,
    texture: &TextureRef,
    pipeline: PipelineKind,
    index_start: u32,
    index_count: u32,
) {
    if let Some(last) = batches.last_mut() {
        if last.texture == *texture && last.pipeline == pipeline {
            last.index_count += index_count;
            return;
        }
    }
    batches.push(DrawBatch {
        texture: texture.clone(),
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
    blend: wgpu::BlendState,
    depth_enabled: bool,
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
                ],
            }],
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(frag_entry),
            compilation_options: wgpu::PipelineCompilationOptions::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: surface_format,
                blend: Some(blend),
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
            depth_write_enabled: depth_enabled,
            depth_compare: if depth_enabled {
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
    sampler: &wgpu::Sampler,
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
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    GpuTextureEntry {
        _texture: texture,
        bind_group,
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
}
