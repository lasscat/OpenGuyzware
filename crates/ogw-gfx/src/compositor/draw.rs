use super::shaders::CompositorVertex;
use super::{
    srgb_to_linear_rgba, AlphaMode, BlendMode, CameraTransform, DrawCommand, PipelineKind,
    PostEffectState, QuadCommand, SceneCompositor, TextureRef, ViewportRect,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DrawBatch {
    pub(super) texture: TextureRef,
    pub(super) wrap_repeat: bool,
    pub(super) pipeline: PipelineKind,
    pub(super) index_start: u32,
    pub(super) index_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RenderStep {
    Batches(Vec<DrawBatch>),
    AlphaGroup {
        child_batches: Vec<DrawBatch>,
        blit_index_start: u32,
        blit_index_count: u32,
    },
}

impl SceneCompositor {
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
        self.flush_pending_mipmaps(device, queue);
        let mut vertices = std::mem::take(&mut self.scratch_vertices);
        let mut indices = std::mem::take(&mut self.scratch_indices);
        let mut steps = std::mem::take(&mut self.scratch_steps);
        vertices.clear();
        indices.clear();
        steps.clear();
        let srgb_ui = self.surface_format.is_srgb();
        build_render_steps_into(
            viewport,
            camera,
            commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
            &mut steps,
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

        self.scratch_vertices = vertices;
        self.scratch_indices = indices;
        self.scratch_steps = steps;
    }

    /// Two-pass GPU scene compositor applying hardware transitions (crossfade, horizontal/vertical
    /// wipes, iris, curtain), full-screen flash, camera shake, and color-grading filters (sepia,
    /// monochrome, mood tint) to `scene_commands` while keeping `ui_commands` razor-sharp on top.
    ///
    /// On identity frames (`post_effect.is_identity() && !capture_prev_snapshot`), `scene_rt` is
    /// still kept warm so subsequent transitions (`capture_prev_snapshot`) and save thumbnails
    /// remain accurate, while the `scene_rt` copy and UI overlay are merged into a single render
    /// pass onto `target_view` (eliminating the redundant post-effect shader pass and `LoadOp::Load`
    /// reload).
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
        self.flush_pending_mipmaps(device, queue);
        let surf_w = viewport.surface_width.round().max(1.0) as u32;
        let surf_h = viewport.surface_height.round().max(1.0) as u32;
        self.ensure_scene_targets(device, surf_w, surf_h);

        // Snapshot previous frame into `prev_scene_rt` right before rendering the incoming scene
        if capture_prev_snapshot {
            self.copy_scene_to_prev_snapshot(encoder);
        }

        // Upload both scene + UI geometry into one shared VBO/IBO so buffer writes never alias
        let mut vertices = std::mem::take(&mut self.scratch_vertices);
        let mut indices = std::mem::take(&mut self.scratch_indices);
        let mut scene_steps = std::mem::take(&mut self.scratch_steps);
        let mut ui_steps = std::mem::take(&mut self.scratch_ui_steps);
        vertices.clear();
        indices.clear();
        scene_steps.clear();
        ui_steps.clear();
        let srgb_ui = self.surface_format.is_srgb();
        build_render_steps_into(
            viewport,
            camera,
            scene_commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
            &mut scene_steps,
        );
        build_render_steps_into(
            viewport,
            CameraTransform::default(),
            ui_commands,
            srgb_ui,
            &mut vertices,
            &mut indices,
            &mut ui_steps,
        );

        let merge_identity_copy_and_ui =
            post_effect.is_identity() && !capture_prev_snapshot && clear_color.a >= 0.999;
        let blit_index_start = if merge_identity_copy_and_ui {
            let base_v = vertices.len() as u32;
            let idx_start = indices.len() as u32;
            let c = [1.0, 1.0, 1.0, 1.0];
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
            Some(idx_start)
        } else {
            None
        };

        self.upload_geometry(device, queue, &vertices, &indices);
        self.write_post_effect_uniforms(queue, post_effect);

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

        if let Some(idx_start) = blit_index_start {
            // Merged Pass 2: Blit `scene_rt` + leading UI batches onto `target_view` in one pass
            let copy_bg = self.scene_copy_bind_group.as_ref().unwrap();
            let depth_view = &self.depth_target.as_ref().unwrap().view;
            let merged_first_batches = match ui_steps.first() {
                Some(RenderStep::Batches(batches)) => Some(batches.as_slice()),
                _ => None,
            };
            {
                let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ogw-gfx-scene-copy-and-ui-pass"),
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
                rpass.set_scissor_rect(scissor[0], scissor[1], scissor[2], scissor[3]);
                rpass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
                rpass.set_index_buffer(self.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                rpass.set_pipeline(&self.pipeline_alpha);
                rpass.set_bind_group(0, copy_bg, &[]);
                rpass.draw_indexed(idx_start..(idx_start + 6), 0, 0..1);
                if let Some(batches) = merged_first_batches {
                    self.draw_batches_in_pass(&mut rpass, batches);
                }
            }
            let remaining = if merged_first_batches.is_some() {
                &ui_steps[1..]
            } else {
                &ui_steps[..]
            };
            if !remaining.is_empty() {
                self.execute_render_steps_onto_loaded(
                    encoder,
                    target_view,
                    scissor,
                    remaining,
                    "ogw-gfx-ui-overlay-pass",
                );
            }
        } else {
            // Pass 2: Fullscreen GPU post-effect & transition composite onto `target_view`
            self.execute_post_effect_pass(encoder, target_view, scissor, clear_color);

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

        self.scratch_vertices = vertices;
        self.scratch_indices = indices;
        self.scratch_steps = scene_steps;
        self.scratch_ui_steps = ui_steps;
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

#[cfg(test)]
pub(super) fn build_render_steps(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
    srgb_ui_colors: bool,
    vertices: &mut Vec<CompositorVertex>,
    indices: &mut Vec<u32>,
) -> Vec<RenderStep> {
    let mut steps = Vec::new();
    build_render_steps_into(
        viewport,
        camera,
        commands,
        srgb_ui_colors,
        vertices,
        indices,
        &mut steps,
    );
    steps
}

pub(super) fn build_render_steps_into(
    viewport: ViewportRect,
    camera: CameraTransform,
    commands: &[DrawCommand],
    srgb_ui_colors: bool,
    vertices: &mut Vec<CompositorVertex>,
    indices: &mut Vec<u32>,
    steps: &mut Vec<RenderStep>,
) {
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
}

#[cfg(test)]
pub(super) fn build_indexed_batches(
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
