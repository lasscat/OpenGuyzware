use super::{srgb_to_linear, PostEffectState, SceneCompositor, ViewportRect};

#[derive(Default)]
pub(super) struct ThumbnailReadbackCache {
    scene_staging: Option<(wgpu::Buffer, u64)>,
    post_tex: Option<(
        wgpu::Texture,
        wgpu::TextureView,
        u32,
        u32,
        wgpu::TextureFormat,
    )>,
    post_staging: Option<(wgpu::Buffer, u64)>,
}

impl SceneCompositor {
    /// Invalidates the cached previous-scene transition snapshot so jumps, save loads,
    /// or returns to the title screen never wipe or crossfade from a stale prior scene.
    pub fn invalidate_transition_snapshot(&mut self) {
        self.has_rendered_scene_rt = false;
    }

    pub(super) fn copy_scene_to_prev_snapshot(&self, encoder: &mut wgpu::CommandEncoder) {
        if !self.has_rendered_scene_rt {
            return;
        }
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

    pub(super) fn write_post_effect_uniforms(
        &mut self,
        queue: &wgpu::Queue,
        post_effect: PostEffectState,
    ) {
        let mut uniforms = post_effect.to_uniforms();
        if self.surface_format.is_srgb() {
            uniforms.transition_color[0] = srgb_to_linear(uniforms.transition_color[0]);
            uniforms.transition_color[1] = srgb_to_linear(uniforms.transition_color[1]);
            uniforms.transition_color[2] = srgb_to_linear(uniforms.transition_color[2]);
            uniforms.flash_rgba[0] = srgb_to_linear(uniforms.flash_rgba[0]);
            uniforms.flash_rgba[1] = srgb_to_linear(uniforms.flash_rgba[1]);
            uniforms.flash_rgba[2] = srgb_to_linear(uniforms.flash_rgba[2]);
        }
        if self.last_post_effect_uniforms == Some(uniforms) {
            return;
        }
        queue.write_buffer(&self.post_uniform_buf, 0, bytemuck::bytes_of(&uniforms));
        self.last_post_effect_uniforms = Some(uniforms);
    }

    pub(super) fn execute_post_effect_pass(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        scissor: [u32; 4],
        clear_color: wgpu::Color,
    ) {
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

        let mut cache = self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner());
        let needs_new_buf = cache
            .scene_staging
            .as_ref()
            .is_none_or(|(_, cap)| *cap < buf_size);
        if needs_new_buf {
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ogw-gfx-thumb-readback"),
                size: buf_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            cache.scene_staging = Some((staging, buf_size));
        }
        let staging = &cache.scene_staging.as_ref().unwrap().0;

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
                buffer: staging,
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

        let slice = staging.slice(..buf_size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        if !matches!(rx.recv(), Ok(Ok(()))) {
            cache.scene_staging = None;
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

        let unpadded_bpr = render_w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = unpadded_bpr.div_ceil(align) * align;
        let buf_size = u64::from(padded_bpr) * u64::from(render_h);

        let mut cache = self.thumb_cache.lock().unwrap_or_else(|e| e.into_inner());
        let needs_new_tex = cache.post_tex.as_ref().is_none_or(|(_, _, w, h, fmt)| {
            *w != render_w || *h != render_h || *fmt != self.surface_format
        });
        if needs_new_tex {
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
            cache.post_tex = Some((temp_tex, temp_view, render_w, render_h, self.surface_format));
        }
        let needs_new_buf = cache
            .post_staging
            .as_ref()
            .is_none_or(|(_, cap)| *cap < buf_size);
        if needs_new_buf {
            let staging = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("ogw-gfx-post-thumb-readback"),
                size: buf_size,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            cache.post_staging = Some((staging, buf_size));
        }
        let (temp_tex, temp_view, _, _, _) = cache.post_tex.as_ref().unwrap();
        let staging = &cache.post_staging.as_ref().unwrap().0;

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("ogw-gfx-post-thumb-encoder"),
        });
        {
            let mut rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-gfx-post-thumb-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: temp_view,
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
                texture: temp_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: staging,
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

        let slice = staging.slice(..buf_size);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        device.poll(wgpu::Maintain::Wait);
        if !matches!(rx.recv(), Ok(Ok(()))) {
            cache.post_staging = None;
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
