mod audio_player;
mod model;

use std::path::PathBuf;
use std::sync::Arc;

use clap::Parser;
use egui::{Color32, RichText, TextureId, Vec2};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

use crate::audio_player::AudioPlayer;
use crate::model::{filter_seekmap_entries, AssetCatalog, DecodedLayer};

#[derive(Parser)]
#[command(
    name = "ogw-desktop",
    version,
    about = "OpenGuyzware cross-platform wgpu + winit UMD asset explorer"
)]
struct Args {
    /// Path to a PSP UMD .iso file or extracted UMD directory
    path: PathBuf,

    /// Optional loose-file mod/translation override directory (can be passed multiple times)
    #[arg(long = "override-dir")]
    override_dirs: Vec<PathBuf>,

    /// Enable seekmap CRC-32/MPEG-2 verification on archive reads
    #[arg(long)]
    verify_crc: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Seekmap,
    Audio,
    FirstDat,
    Pmf,
}

struct ActivePreview {
    source_path: String,
    from_override: bool,
    layers: Vec<DecodedLayer>,
    active_layer: usize,
    texture_id: Option<TextureId>,
    _gpu_texture: Option<wgpu::Texture>,
}

struct GpuState {
    window: Arc<Window>,
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    egui_ctx: egui::Context,
    egui_state: egui_winit::State,
    egui_renderer: egui_wgpu::Renderer,
}

impl GpuState {
    fn new(window: Arc<Window>) -> Result<Self, Box<dyn std::error::Error>> {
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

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
            egui_ctx,
            egui_state,
            egui_renderer,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.config.width = width;
            self.config.height = height;
            self.surface.configure(&self.device, &self.config);
        }
    }

    fn upload_rgba_texture(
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
}

struct ExplorerApp {
    catalog: AssetCatalog,
    audio: AudioPlayer,
    gpu: Option<GpuState>,
    tab: SidebarTab,
    search_query: String,
    gim_only: bool,
    selected_bank: usize,
    audio_search: String,
    zoom_scale: f32,
    fit_to_window: bool,
    nearest_filter: bool,
    preview: Option<ActivePreview>,
    status_message: String,
}

impl ExplorerApp {
    fn new(catalog: AssetCatalog) -> Self {
        let status = format!(
            "Mounted {} ({:?}, {:?}, {:?})",
            catalog.disc_id,
            catalog.vfs.features().generation,
            catalog.vfs.features().audio_middleware,
            catalog.vfs.features().portrait_backend,
        );
        Self {
            catalog,
            audio: AudioPlayer::new(),
            gpu: None,
            tab: SidebarTab::Seekmap,
            search_query: String::new(),
            gim_only: true,
            selected_bank: 0,
            audio_search: String::new(),
            zoom_scale: 2.0,
            fit_to_window: true,
            nearest_filter: false,
            preview: None,
            status_message: status,
        }
    }

    fn set_preview(&mut self, source_path: String, from_override: bool, layers: Vec<DecodedLayer>) {
        let old_id = self.preview.as_ref().and_then(|p| p.texture_id);
        let filter = if self.nearest_filter {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        let (gpu_tex, tex_id) =
            if let (Some(gpu), Some(first)) = (self.gpu.as_mut(), layers.first()) {
                let (t, id) = gpu.upload_rgba_texture(
                    first.image.width,
                    first.image.height,
                    &first.image.rgba,
                    filter,
                    old_id,
                );
                (Some(t), Some(id))
            } else {
                (None, None)
            };
        self.preview = Some(ActivePreview {
            source_path,
            from_override,
            layers,
            active_layer: 0,
            texture_id: tex_id,
            _gpu_texture: gpu_tex,
        });
    }

    fn refresh_active_layer_texture(&mut self) {
        let filter = if self.nearest_filter {
            wgpu::FilterMode::Nearest
        } else {
            wgpu::FilterMode::Linear
        };
        if let (Some(gpu), Some(prev)) = (self.gpu.as_mut(), self.preview.as_mut()) {
            if let Some(layer) = prev.layers.get(prev.active_layer) {
                let (t, id) = gpu.upload_rgba_texture(
                    layer.image.width,
                    layer.image.height,
                    &layer.image.rgba,
                    filter,
                    prev.texture_id,
                );
                prev._gpu_texture = Some(t);
                prev.texture_id = Some(id);
            }
        }
    }

    fn render_frame(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();

        let mut pending_seekmap_gim: Option<ogw_vfs::SeekmapEntry> = None;
        let mut pending_resident_gim: Option<model::ResidentAsset> = None;
        let mut pending_resident_audio: Option<model::ResidentAsset> = None;
        let mut pending_bank_track: Option<(usize, usize)> = None;
        let mut layer_changed = false;
        let mut filter_changed = false;

        let full_output = ctx.run(raw_input, |ctx| {
            // Top info bar
            egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "OpenGuyzware Explorer — {} [{}]",
                            self.catalog.disc_title, self.catalog.disc_id
                        ))
                        .strong(),
                    );
                    ui.separator();
                    let f = self.catalog.vfs.features();
                    ui.label(format!("{:?} | {:?} | {:?}", f.generation, f.audio_middleware, f.portrait_backend));
                    ui.separator();
                    let mut crc = self.catalog.vfs.verify_crc();
                    if ui.checkbox(&mut crc, "Verify CRC32").changed() {
                        self.catalog.vfs.set_verify_crc(crc);
                    }
                    if !self.catalog.vfs.override_dirs().is_empty() {
                        ui.separator();
                        ui.colored_label(
                            Color32::from_rgb(120, 220, 140),
                            format!("Overrides: {}", self.catalog.vfs.override_dirs().len()),
                        );
                    }
                });
            });

            // Bottom audio player & status bar
            egui::TopBottomPanel::bottom("audio_bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if let Some(label) = self.audio.track_label.clone() {
                        let play_label = if self.audio.is_playing() {
                            "Pause"
                        } else if self.audio.is_paused() {
                            "Resume"
                        } else {
                            "Play"
                        };
                        if ui.button(play_label).clicked() {
                            self.audio.toggle_pause();
                        }
                        if ui.button("Stop").clicked() {
                            self.audio.stop();
                        }
                        let mut looping = self.audio.loop_enabled();
                        if ui.checkbox(&mut looping, "Loop").changed() {
                            self.audio.set_loop_enabled(looping);
                        }
                        ui.separator();
                        ui.label(RichText::new(label).strong());
                        if let Some(ref info) = self.audio.track_info {
                            let pos = self.audio.playback_seconds();
                            let dur = info.duration_seconds();
                            ui.label(format!(
                                "{:?} {} Hz {}ch | {:.1}s / {:.1}s",
                                info.codec, info.sample_rate, info.channels, pos, dur
                            ));
                            if info.loop_points.is_some() {
                                ui.colored_label(Color32::from_rgb(120, 200, 255), "[LOOP]");
                            }
                        }
                        // Live lip-sync RMS level bar
                        let rms = self.audio.current_rms();
                        ui.separator();
                        ui.label("RMS:");
                        ui.add(
                            egui::ProgressBar::new((rms * 2.2).clamp(0.0, 1.0))
                                .desired_width(90.0),
                        );
                    } else if let Some(ref err) = self.audio.backend_error {
                        ui.colored_label(Color32::YELLOW, err);
                    } else {
                        ui.label("Audio idle — select a track from Audio Banks or first.dat");
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(RichText::new(&self.status_message).weak());
                    });
                });
            });

            // Left browser sidebar
            egui::SidePanel::left("browser_panel")
                .default_width(320.0)
                .min_width(220.0)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut self.tab, SidebarTab::Seekmap, "Seekmap");
                        ui.selectable_value(&mut self.tab, SidebarTab::Audio, "Audio");
                        ui.selectable_value(&mut self.tab, SidebarTab::FirstDat, "first.dat");
                        ui.selectable_value(&mut self.tab, SidebarTab::Pmf, "PMF");
                    });
                    ui.separator();

                    match self.tab {
                        SidebarTab::Seekmap => {
                            ui.horizontal(|ui| {
                                ui.label("Filter:");
                                ui.text_edit_singleline(&mut self.search_query);
                            });
                            ui.checkbox(&mut self.gim_only, "GIM textures only");
                            ui.separator();

                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for group in &self.catalog.seekmap_groups {
                                    let filtered = filter_seekmap_entries(
                                        &group.entries,
                                        &self.search_query,
                                        self.gim_only,
                                    );
                                    if filtered.is_empty() {
                                        continue;
                                    }
                                    let header = format!(
                                        "{} ({})",
                                        group.container,
                                        filtered.len()
                                    );
                                    egui::CollapsingHeader::new(header)
                                        .default_open(!self.search_query.is_empty())
                                        .show(ui, |ui| {
                                            for entry in filtered.iter().take(400) {
                                                let selected = self
                                                    .preview
                                                    .as_ref()
                                                    .is_some_and(|p| p.source_path == entry.path);
                                                let low = entry.name.to_ascii_lowercase();
                                                let is_gim = low.ends_with(".gim")
                                                    || low.ends_with(".gim.gz");
                                                let label = format!(
                                                    "{} ({} B)",
                                                    entry.name, entry.size
                                                );
                                                if ui.selectable_label(selected, label).clicked()
                                                    && is_gim
                                                {
                                                    pending_seekmap_gim = Some((*entry).clone());
                                                }
                                            }
                                            if filtered.len() > 400 {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "... {} more (narrow filter)",
                                                        filtered.len() - 400
                                                    ))
                                                    .weak(),
                                                );
                                            }
                                        });
                                }
                            });
                        }
                        SidebarTab::Audio => {
                            if self.catalog.audio_banks.is_empty() {
                                ui.label("No .afs or .awb audio banks found on disc.");
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    for (idx, bank) in self.catalog.audio_banks.iter().enumerate() {
                                        let label =
                                            format!("{} ({})", bank.display_name, bank.track_count);
                                        ui.selectable_value(&mut self.selected_bank, idx, label);
                                    }
                                });
                                ui.horizontal(|ui| {
                                    ui.label("Search:");
                                    ui.text_edit_singleline(&mut self.audio_search);
                                });
                                ui.separator();

                                if let Some(bank) = self.catalog.audio_banks.get(self.selected_bank) {
                                    let q = self.audio_search.trim().to_ascii_lowercase();
                                    let matching: Vec<(usize, &String)> = bank
                                        .track_names
                                        .iter()
                                        .enumerate()
                                        .filter(|(i, name)| {
                                            q.is_empty()
                                                || name.to_ascii_lowercase().contains(&q)
                                                || i.to_string().contains(&q)
                                        })
                                        .collect();

                                    let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
                                    egui::ScrollArea::vertical().show_rows(
                                        ui,
                                        row_h,
                                        matching.len(),
                                        |ui, row_range| {
                                            for &(idx, name) in &matching[row_range] {
                                                let label = format!("[{idx:05}] {name}");
                                                if ui.button(label).clicked() {
                                                    pending_bank_track =
                                                        Some((self.selected_bank, idx));
                                                }
                                            }
                                        },
                                    );
                                }
                            }
                        }
                        SidebarTab::FirstDat => {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for asset in &self.catalog.resident_assets {
                                    let tag = if asset.is_gim { "GIM" } else { "AUD" };
                                    let label = format!(
                                        "[{tag}] {}/{} ({} B)",
                                        asset.container, asset.name, asset.size
                                    );
                                    if ui.button(label).clicked() {
                                        if asset.is_gim {
                                            pending_resident_gim = Some(asset.clone());
                                        } else if asset.is_audio {
                                            pending_resident_audio = Some(asset.clone());
                                        }
                                    }
                                }
                            });
                        }
                        SidebarTab::Pmf => {
                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for pmf in &self.catalog.pmf_entries {
                                    ui.group(|ui| {
                                        ui.label(RichText::new(&pmf.display_name).strong());
                                        if let Some(ref h) = pmf.header {
                                            ui.label(format!(
                                                "PSMF {} | {}x{} H.264 | {}ch {} Hz AT3+ | {:.1}s",
                                                h.version,
                                                h.video_width,
                                                h.video_height,
                                                h.audio_channels,
                                                h.audio_sample_rate,
                                                h.duration_seconds()
                                            ));
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{} ({:.2} MiB)",
                                                pmf.umd_path,
                                                pmf.size as f64 / (1024.0 * 1024.0)
                                            ))
                                            .weak(),
                                        );
                                    });
                                }
                            });
                        }
                    }
                });

            // Central live wgpu GIM texture preview pane
            egui::CentralPanel::default().show(ctx, |ui| {
                if let Some(ref mut prev) = self.preview {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&prev.source_path).strong());
                        if prev.from_override {
                            ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                        }
                        ui.separator();
                        if let Some(layer) = prev.layers.get(prev.active_layer) {
                            ui.label(format!(
                                "{}x{} {:?} (swizzled={})",
                                layer.image.width,
                                layer.image.height,
                                layer.image.pixel_format,
                                layer.image.swizzled
                            ));
                        }
                        ui.separator();
                        ui.checkbox(&mut self.fit_to_window, "Fit");
                        if !self.fit_to_window {
                            ui.add(egui::Slider::new(&mut self.zoom_scale, 0.25..=4.0).text("Zoom"));
                        }
                        if ui.checkbox(&mut self.nearest_filter, "Nearest").changed() {
                            filter_changed = true;
                        }
                    });

                    if prev.layers.len() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(format!("Sprite bundle ({} layers):", prev.layers.len()));
                            for (i, layer) in prev.layers.iter().enumerate() {
                                if ui
                                    .selectable_label(prev.active_layer == i, format!("#{i}"))
                                    .on_hover_text(&layer.label)
                                    .clicked()
                                {
                                    prev.active_layer = i;
                                    layer_changed = true;
                                }
                            }
                        });
                    }
                    ui.separator();

                    if let (Some(tex_id), Some(layer)) =
                        (prev.texture_id, prev.layers.get(prev.active_layer))
                    {
                        let img_w = layer.image.width as f32;
                        let img_h = layer.image.height as f32;
                        let avail = ui.available_size();
                        let draw_size = if self.fit_to_window {
                            let scale = (avail.x / img_w).min(avail.y / img_h).max(0.05);
                            Vec2::new(img_w * scale, img_h * scale)
                        } else {
                            Vec2::new(img_w * self.zoom_scale, img_h * self.zoom_scale)
                        };

                        egui::ScrollArea::both().show(ui, |ui| {
                            ui.centered_and_justified(|ui| {
                                ui.image(egui::load::SizedTexture::new(tex_id, draw_size));
                            });
                        });
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.label(
                            RichText::new(
                                "Select a GIM texture from Seekmap or first.dat to preview live via wgpu,\n\
                                 or select a CRI audio track from Audio Banks to play.",
                            )
                            .weak(),
                        );
                    });
                }
            });
        });

        // Submit wgpu frame
        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);
        let tris = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        for (id, delta) in &full_output.textures_delta.set {
            gpu.egui_renderer
                .update_texture(&gpu.device, &gpu.queue, *id, delta);
        }

        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width, gpu.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let output_frame = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return;
            }
            Err(_) => return,
        };

        let view = output_frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-desktop-encoder"),
            });

        gpu.egui_renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &tris,
            &screen_desc,
        );

        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-desktop-render-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.08,
                            g: 0.09,
                            b: 0.11,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            let mut rpass = rpass.forget_lifetime();
            gpu.egui_renderer.render(&mut rpass, &tris, &screen_desc);
        }

        gpu.queue.submit(Some(encoder.finish()));
        output_frame.present();

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        // Process deferred UI actions after releasing GPU borrow
        if let Some(entry) = pending_seekmap_gim {
            match self.catalog.load_seekmap_gim(&entry) {
                Ok((layers, from_ov)) => {
                    self.status_message =
                        format!("Decoded {} ({} layer(s))", entry.path, layers.len());
                    self.set_preview(entry.path, from_ov, layers);
                }
                Err(err) => self.status_message = format!("GIM error: {err}"),
            }
        }
        if let Some(asset) = pending_resident_gim {
            match self.catalog.load_resident_gim(&asset) {
                Ok(layers) => {
                    let path = format!("first.dat/{}/{}", asset.container, asset.name);
                    self.status_message = format!("Decoded {path}");
                    self.set_preview(path, false, layers);
                }
                Err(err) => self.status_message = format!("GIM error: {err}"),
            }
        }
        if let Some(asset) = pending_resident_audio {
            match self.catalog.load_resident_audio(&asset) {
                Ok(decoded) => {
                    let label = format!("first.dat/{}/{}", asset.container, asset.name);
                    match self.audio.play(label.clone(), decoded) {
                        Ok(()) => self.status_message = format!("Playing {label}"),
                        Err(err) => self.status_message = format!("Audio error: {err}"),
                    }
                }
                Err(err) => self.status_message = format!("Decode error: {err}"),
            }
        }
        if let Some((bank_idx, track_idx)) = pending_bank_track {
            if let Some(bank) = self.catalog.audio_banks.get(bank_idx).cloned() {
                let name = bank
                    .track_names
                    .get(track_idx)
                    .cloned()
                    .unwrap_or_else(|| format!("track_{track_idx}"));
                match self.catalog.load_bank_track(&bank, track_idx) {
                    Ok(decoded) => {
                        let label = format!("{}/{}", bank.display_name, name);
                        match self.audio.play(label.clone(), decoded) {
                            Ok(()) => self.status_message = format!("Playing {label}"),
                            Err(err) => self.status_message = format!("Audio error: {err}"),
                        }
                    }
                    Err(err) => self.status_message = format!("Audio decode error: {err}"),
                }
            }
        }
        if layer_changed || filter_changed {
            self.refresh_active_layer_texture();
        }
    }
}

impl ApplicationHandler for ExplorerApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!(
                "OpenGuyzware Explorer — {}",
                self.catalog.disc_title
            ))
            .with_inner_size(LogicalSize::new(1200.0, 760.0));
        let window = Arc::new(
            event_loop
                .create_window(attrs)
                .expect("failed to create desktop window"),
        );
        match GpuState::new(window) {
            Ok(gpu) => {
                gpu.window.request_redraw();
                self.gpu = Some(gpu);
            }
            Err(err) => {
                eprintln!("wgpu initialization error: {err}");
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let mut repaint = false;
        if let Some(gpu) = self.gpu.as_mut() {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            repaint = resp.repaint;
        }

        match event {
            WindowEvent::CloseRequested => {
                self.audio.stop();
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(new_size.width, new_size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                if self.audio.is_playing() {
                    if let Some(gpu) = self.gpu.as_ref() {
                        gpu.window.request_redraw();
                    }
                }
            }
            _ => {
                if repaint {
                    if let Some(gpu) = self.gpu.as_ref() {
                        gpu.window.request_redraw();
                    }
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let catalog = AssetCatalog::open(args.path, &args.override_dirs, args.verify_crc)?;

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = ExplorerApp::new(catalog);
    event_loop.run_app(&mut app)?;
    Ok(())
}
