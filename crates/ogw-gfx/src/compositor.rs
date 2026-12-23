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

    /// Maps a virtual `480×272` coordinate `(vx, vy)` to OpenGL/wgpu NDC `[-1, 1]`.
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

/// Camera transform applied to world-space scene quads in virtual `480×272` coordinates.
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
    /// Applies camera pan and center-anchored zoom to a virtual `480×272` rectangle `[x, y, w, h]`.
    pub fn apply_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let cx = VIRTUAL_WIDTH * 0.5;
        let cy = VIRTUAL_HEIGHT * 0.5;
        let z = self.zoom.max(0.1);
        let x = cx + (rect[0] - cx + self.offset_x) * z;
        let y = cy + (rect[1] - cy + self.offset_y) * z;
        [x, y, rect[2] * z, rect[3] * z]
    }
}

/// Identifier of a GPU texture bound for a draw quad.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TextureRef {
    /// Built-in 1×1 opaque white texture (for solid colored panels, borders, screen fades/flashes).
    SolidWhite,
    /// Dynamic HiDPI glyph atlas texture owned by `SceneCompositor`.
    GlyphAtlas,
    /// Cached GIM / sprite texture uploaded via `SceneCompositor::ensure_texture`.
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

#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
struct QuadVertex {
    pos: [f32; 2],
    uv: [f32; 2],
    color: [f32; 4],
}

struct GpuTextureEntry {
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    width: u32,
    height: u32,
}

const QUAD_SHADER_WGSL: &str = r#"
struct VertexInput {
    @location(0) pos: vec2<f32>,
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
    out.clip_pos = vec4<f32>(in.pos, 0.0, 1.0);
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
"#;

/// HiDPI `wgpu` 2D scene compositor operating in virtual `480×272` PSP coordinates
/// with aspect-preserving letterboxing/pillarboxing, layered alpha blending,
/// per-sprite tint/scale, screen fade/flash quads, and camera transforms.
pub struct SceneCompositor {
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler_linear: wgpu::Sampler,
    white_tex: GpuTextureEntry,
    glyph_tex: GpuTextureEntry,
    cached_textures: HashMap<String, GpuTextureEntry>,
    vertex_buffer: wgpu::Buffer,
    vertex_capacity: usize,
}

impl SceneCompositor {
    /// Creates a new `wgpu` 2D compositor targeting `surface_format`.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ogw-gfx-quad-shader"),
            source: wgpu::ShaderSource::Wgsl(QUAD_SHADER_WGSL.into()),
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
            label: Some("ogw-gfx-quad-pipeline-layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ogw-gfx-quad-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<QuadVertex>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &[
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 8,
                            shader_location: 1,
                        },
                        wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x4,
                            offset: 16,
                            shader_location: 2,
                        },
                    ],
                }],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: surface_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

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

        let initial_cap = 2048usize;
        let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-gfx-quad-vbo"),
            size: (initial_cap * std::mem::size_of::<QuadVertex>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self {
            pipeline,
            bind_group_layout,
            sampler_linear,
            white_tex,
            glyph_tex,
            cached_textures: HashMap::new(),
            vertex_buffer,
            vertex_capacity: initial_cap,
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

    /// Renders an ordered list of `QuadCommand`s into `target_view` with aspect-preserving
    /// letterboxing/pillarboxing around the `480×272` virtual PSP viewport.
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
        // Batch consecutive quads sharing the same texture into single draw calls.
        let mut vertices: Vec<QuadVertex> = Vec::with_capacity(quads.len() * 6);
        let mut batches: Vec<(TextureRef, u32, u32)> = Vec::new();

        for q in quads {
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
            let start = vertices.len() as u32;
            vertices.extend_from_slice(&[
                QuadVertex {
                    pos: p0,
                    uv: [u0, v0],
                    color: c,
                },
                QuadVertex {
                    pos: p1,
                    uv: [u1, v0],
                    color: c,
                },
                QuadVertex {
                    pos: p2,
                    uv: [u1, v1],
                    color: c,
                },
                QuadVertex {
                    pos: p0,
                    uv: [u0, v0],
                    color: c,
                },
                QuadVertex {
                    pos: p2,
                    uv: [u1, v1],
                    color: c,
                },
                QuadVertex {
                    pos: p3,
                    uv: [u0, v1],
                    color: c,
                },
            ]);

            if let Some(last) = batches.last_mut() {
                if last.0 == q.texture {
                    last.2 += 6;
                    continue;
                }
            }
            batches.push((q.texture.clone(), start, 6));
        }

        if vertices.len() > self.vertex_capacity {
            let new_cap = vertices.len().next_power_of_two();
            self.vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ogw-gfx-quad-vbo"),
                size: (new_cap * std::mem::size_of::<QuadVertex>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.vertex_capacity = new_cap;
        }
        if !vertices.is_empty() {
            queue.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
        }

        let scissor_x = viewport.offset_x.floor().max(0.0) as u32;
        let scissor_y = viewport.offset_y.floor().max(0.0) as u32;
        let scissor_w = (viewport.width.ceil() as u32)
            .min((viewport.surface_width as u32).saturating_sub(scissor_x))
            .max(1);
        let scissor_h = (viewport.height.ceil() as u32)
            .min((viewport.surface_height as u32).saturating_sub(scissor_y))
            .max(1);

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
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });

        rpass.set_pipeline(&self.pipeline);
        rpass.set_scissor_rect(scissor_x, scissor_y, scissor_w, scissor_h);
        rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));

        for (tex_ref, start, count) in &batches {
            let bind_group = match tex_ref {
                TextureRef::SolidWhite => &self.white_tex.bind_group,
                TextureRef::GlyphAtlas => &self.glyph_tex.bind_group,
                TextureRef::Cached(key) => self
                    .cached_textures
                    .get(key)
                    .map(|e| &e.bind_group)
                    .unwrap_or(&self.white_tex.bind_group),
            };
            rpass.set_bind_group(0, bind_group, &[]);
            rpass.draw(*start..(*start + *count), 0..1);
        }
    }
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
        // 1920x1080 is 16:9; 480x272 is 30:17 (~1.7647 vs 1.7778) -> tiny pillarboxing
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

        // Letterboxing on tall 4:3 window (800x600)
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
}
