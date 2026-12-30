use std::sync::Arc;

use egui::TextureId;
use ogw_gfx::SceneCompositor;
use winit::window::Window;

use crate::model::DecodedLayer;

pub(crate) const PHYRE_WHITE_TEXTURE_KEY: &str = "__ogw_phyre_white__";

pub(crate) struct OffscreenTarget {
    pub(crate) _texture: wgpu::Texture,
    pub(crate) view: wgpu::TextureView,
    pub(crate) egui_id: TextureId,
    pub(crate) width: u32,
    pub(crate) height: u32,
}

pub(crate) struct ActivePreview {
    pub(crate) source_path: String,
    pub(crate) from_override: bool,
    pub(crate) layers: Vec<DecodedLayer>,
    pub(crate) active_layer: usize,
    pub(crate) texture_id: Option<TextureId>,
    pub(crate) _gpu_texture: Option<wgpu::Texture>,
}

pub(crate) struct GpuState {
    pub(crate) window: Arc<Window>,
    pub(crate) surface: wgpu::Surface<'static>,
    pub(crate) device: wgpu::Device,
    pub(crate) queue: wgpu::Queue,
    pub(crate) config: wgpu::SurfaceConfiguration,
    pub(crate) compositor: SceneCompositor,
    pub(crate) live2d_compositor: SceneCompositor,
    pub(crate) live2d_target: Option<OffscreenTarget>,
    pub(crate) mp_compositor: SceneCompositor,
    pub(crate) mp_target: Option<OffscreenTarget>,
    pub(crate) egui_ctx: egui::Context,
    pub(crate) egui_state: egui_winit::State,
    pub(crate) egui_renderer: egui_wgpu::Renderer,
}

impl GpuState {
    pub(crate) fn new(window: Arc<Window>) -> Result<Self, Box<dyn std::error::Error>> {
        let size = window.inner_size();
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });
        let surface = instance.create_surface(Arc::clone(&window))?;
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or("no compatible wgpu adapter found")?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("ogw-desktop-device"),
                required_features: wgpu::Features::empty(),
                required_limits:
                    wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        ))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .unwrap_or(caps.formats[0]);

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | (caps.usages & wgpu::TextureUsages::COPY_SRC),
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        surface.configure(&device, &config);

        let compositor = SceneCompositor::new(&device, &queue, format);
        let live2d_compositor =
            SceneCompositor::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb);
        let mp_compositor =
            SceneCompositor::new(&device, &queue, wgpu::TextureFormat::Rgba8UnormSrgb);

        let egui_ctx = egui::Context::default();
        let egui_state = egui_winit::State::new(
            egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &window,
            Some(window.scale_factor() as f32),
            window.theme(),
            Some(device.limits().max_texture_dimension_2d as usize),
        );
        let egui_renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);

        Ok(Self {
            window,
            surface,
            device,
            queue,
            config,
            compositor,
            live2d_compositor,
            live2d_target: None,
            mp_compositor,
            mp_target: None,
            egui_ctx,
            egui_state,
            egui_renderer,
        })
    }

    pub(crate) fn ensure_live2d_target(&mut self, width: u32, height: u32) -> TextureId {
        ensure_offscreen_target(
            &self.device,
            &mut self.egui_renderer,
            &mut self.live2d_target,
            "ogw-live2d-explorer-rt",
            width,
            height,
        )
    }

    pub(crate) fn ensure_mp_target(&mut self, width: u32, height: u32) -> TextureId {
        ensure_offscreen_target(
            &self.device,
            &mut self.egui_renderer,
            &mut self.mp_target,
            "ogw-mp-explorer-rt",
            width,
            height,
        )
    }

    pub(crate) fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    pub(crate) fn upload_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: wgpu::FilterMode,
        old_id: Option<TextureId>,
    ) -> (wgpu::Texture, TextureId) {
        if let Some(id) = old_id {
            self.egui_renderer.free_texture(&id);
        }
        let extent = wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        };
        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ogw-gim-preview"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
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
            extent,
        );
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let id = self
            .egui_renderer
            .register_native_texture(&self.device, &view, filter);
        (texture, id)
    }

    pub(crate) fn update_or_upload_rgba_texture(
        &mut self,
        width: u32,
        height: u32,
        rgba: &[u8],
        filter: wgpu::FilterMode,
        existing: Option<(TextureId, wgpu::Texture, [u32; 2])>,
    ) -> (wgpu::Texture, TextureId) {
        let w = width.max(1);
        let h = height.max(1);
        if let Some((id, texture, [ew, eh])) = existing {
            if ew == w && eh == h {
                self.queue.write_texture(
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
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
                return (texture, id);
            }
            return self.upload_rgba_texture(w, h, rgba, filter, Some(id));
        }
        self.upload_rgba_texture(w, h, rgba, filter, None)
    }

    pub(crate) fn free_textures(&mut self, ids: impl IntoIterator<Item = TextureId>) {
        for id in ids {
            self.egui_renderer.free_texture(&id);
        }
    }
}

fn ensure_offscreen_target(
    device: &wgpu::Device,
    egui_renderer: &mut egui_wgpu::Renderer,
    slot: &mut Option<OffscreenTarget>,
    label: &'static str,
    width: u32,
    height: u32,
) -> TextureId {
    let w = width.clamp(64, 2048);
    let h = height.clamp(64, 2048);
    let needs_recreate = slot.as_ref().is_none_or(|t| t.width != w || t.height != h);
    if needs_recreate {
        if let Some(old) = slot.take() {
            egui_renderer.free_texture(&old.egui_id);
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let egui_id =
            egui_renderer.register_native_texture(device, &view, wgpu::FilterMode::Linear);
        *slot = Some(OffscreenTarget {
            _texture: texture,
            view,
            egui_id,
            width: w,
            height: h,
        });
    }
    slot.as_ref().unwrap().egui_id
}
