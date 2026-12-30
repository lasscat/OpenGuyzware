use std::collections::HashMap;
use std::sync::Mutex;

use super::post_effects::ThumbnailReadbackCache;
use super::shaders::{
    CompositorVertex, PostEffectUniforms, COMPOSITOR_SHADER_WGSL, MIP_BLIT_SHADER_WGSL,
    POST_EFFECT_SHADER_WGSL,
};
use super::{DepthAttachment, GpuTextureEntry, OffscreenSceneTarget, SceneCompositor};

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

        let mip_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("ogw-gfx-mip-blit-shader"),
            source: wgpu::ShaderSource::Wgsl(MIP_BLIT_SHADER_WGSL.into()),
        });
        let mip_blit_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("ogw-gfx-pipeline-mip-blit"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &mip_shader,
                entry_point: Some("vs_mip"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[],
            },
            fragment: Some(wgpu::FragmentState {
                module: &mip_shader,
                entry_point: Some("fs_mip"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: wgpu::TextureFormat::Rgba8UnormSrgb,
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

        let sampler_linear = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ogw-gfx-linear-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let sampler_repeat = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("ogw-gfx-repeat-sampler"),
            address_mode_u: wgpu::AddressMode::Repeat,
            address_mode_v: wgpu::AddressMode::Repeat,
            address_mode_w: wgpu::AddressMode::Repeat,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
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
            None,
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
            None,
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
            mip_blit_pipeline,
            post_bgl,
            post_uniform_buf,
            post_bind_group: None,
            scene_copy_bind_group: None,
            last_post_effect_uniforms: None,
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
            pending_mipgen: Vec::new(),
            vertex_buffer,
            vertex_capacity: initial_vcap,
            index_buffer,
            index_capacity: initial_icap,
            scratch_vertices: Vec::new(),
            scratch_indices: Vec::new(),
            scratch_steps: Vec::new(),
            scratch_ui_steps: Vec::new(),
            thumb_cache: Mutex::new(ThumbnailReadbackCache::default()),
        }
    }

    pub(super) fn ensure_scene_targets(&mut self, device: &wgpu::Device, width: u32, height: u32) {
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
            let copy_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("ogw-gfx-scene-copy-bg"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&curr_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.sampler_linear),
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
            self.scene_copy_bind_group = Some(copy_bg);
            self.has_rendered_scene_rt = false;
        }
    }

    pub(super) fn ensure_group_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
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

    pub(super) fn ensure_depth_target(&mut self, device: &wgpu::Device, width: u32, height: u32) {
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

/// Returns the full mipmap chain length for a 2D texture of `(width, height)`.
pub fn calculate_mip_levels(width: u32, height: u32) -> u32 {
    if width <= 1 && height <= 1 {
        1
    } else {
        32 - width.max(height).leading_zeros()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn create_gpu_texture(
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
    mip_blit_pipeline: Option<&wgpu::RenderPipeline>,
) -> GpuTextureEntry {
    let w = width.max(1);
    let h = height.max(1);
    let extent = wgpu::Extent3d {
        width: w,
        height: h,
        depth_or_array_layers: 1,
    };
    let should_generate_mips = mip_blit_pipeline.is_some()
        && format == wgpu::TextureFormat::Rgba8UnormSrgb
        && (w >= 256 || h >= 256);
    let mip_level_count = if should_generate_mips {
        calculate_mip_levels(w, h)
    } else {
        1
    };
    let generate_mips = should_generate_mips && mip_level_count > 1;
    let usage = if generate_mips {
        wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::RENDER_ATTACHMENT
    } else {
        wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: extent,
        mip_level_count,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage,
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
        texture,
        bind_group,
        repeat_bind_group,
        width: w,
        height: h,
        mip_level_count,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn record_mipgen_passes(
    device: &wgpu::Device,
    encoder: &mut wgpu::CommandEncoder,
    layout: &wgpu::BindGroupLayout,
    sampler_clamp: &wgpu::Sampler,
    mip_pipeline: &wgpu::RenderPipeline,
    texture: &wgpu::Texture,
    format: wgpu::TextureFormat,
    mip_level_count: u32,
) {
    for mip in 1..mip_level_count {
        let src_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ogw-gfx-mipgen-src"),
            format: Some(format),
            dimension: Some(wgpu::TextureViewDimension::D2),
            aspect: wgpu::TextureAspect::All,
            base_mip_level: mip - 1,
            mip_level_count: Some(1),
            base_array_layer: 0,
            array_layer_count: None,
            ..Default::default()
        });
        let dst_view = texture.create_view(&wgpu::TextureViewDescriptor {
            label: Some("ogw-gfx-mipgen-dst"),
            format: Some(format),
            dimension: Some(wgpu::TextureViewDimension::D2),
            aspect: wgpu::TextureAspect::All,
            base_mip_level: mip,
            mip_level_count: Some(1),
            base_array_layer: 0,
            array_layer_count: None,
            ..Default::default()
        });
        let mip_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("ogw-gfx-mipgen-bg"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&src_view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler_clamp),
                },
            ],
        });
        let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("ogw-gfx-mipgen-pass"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: &dst_view,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            occlusion_query_set: None,
            timestamp_writes: None,
        });
        rpass.set_pipeline(mip_pipeline);
        rpass.set_bind_group(0, &mip_bg, &[]);
        rpass.draw(0..3, 0..1);
    }
}
