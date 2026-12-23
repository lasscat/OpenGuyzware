mod audio_player;
mod model;
mod vn_player;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use clap::Parser;
use egui::{Color32, RichText, TextureId, Vec2};
use ogw_gfx::{
    BlendMode, CameraTransform, DrawCommand, MeshCommand, MeshTransform, SceneCompositor,
    TextureRef, ViewportRect,
};
use ogw_live2d::{BlendMode as Live2dBlendMode, Live2dModelInstance};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio_player::AudioPlayer;
use crate::model::{filter_seekmap_entries, AssetCatalog, DecodedLayer};
use crate::vn_player::VnSession;

#[derive(Parser)]
#[command(
    name = "ogw-desktop",
    version,
    about = "OpenGuyzware cross-platform wgpu + winit Visual Novel player & UMD asset explorer"
)]
struct Args {
    /// Path to a PSP UMD .iso file or extracted UMD directory
    path: PathBuf,

    /// Launch directly in playable Visual Novel mode instead of Asset Explorer
    #[arg(long)]
    play: bool,

    /// Optional starting script stem, filename, or numeric script_id for playable mode (e.g. 1, AKYO_0000A, _0000ESS1)
    #[arg(long)]
    script: Option<String>,

    /// Optional local directory for JSON save-state slots (defaults to platform user data dir)
    #[arg(long = "save-dir")]
    save_dir: Option<PathBuf>,

    /// Optional loose-file mod/translation override directory (can be passed multiple times)
    #[arg(long = "override-dir")]
    override_dirs: Vec<PathBuf>,

    /// Enable seekmap CRC-32/MPEG-2 verification on archive reads
    #[arg(long)]
    verify_crc: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Explorer,
    Playable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Seekmap,
    Live2d,
    Audio,
    FirstDat,
    Pmf,
}

struct Live2dPreviewState {
    model_idx: usize,
    model_name: String,
    instance: Live2dModelInstance,
    texture_keys: Vec<String>,
    playing_motion_name: Option<String>,
    motion_looping: bool,
    zoom: f32,
    mouth_slider: f32,
    blush: bool,
    param_filter: String,
    motion_filter: String,
    last_tick: Instant,
    last_mesh_count: usize,
    desired_px: (u32, u32),
}

struct OffscreenTarget {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    egui_id: TextureId,
    width: u32,
    height: u32,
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
    compositor: SceneCompositor,
    live2d_compositor: SceneCompositor,
    live2d_target: Option<OffscreenTarget>,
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

        let compositor = SceneCompositor::new(&device, &queue, format);
        let live2d_compositor =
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
            egui_ctx,
            egui_state,
            egui_renderer,
        })
    }

    fn ensure_live2d_target(&mut self, width: u32, height: u32) -> TextureId {
        let w = width.clamp(64, 2048);
        let h = height.clamp(64, 2048);
        let needs_recreate = self
            .live2d_target
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if needs_recreate {
            if let Some(old) = self.live2d_target.take() {
                self.egui_renderer.free_texture(&old.egui_id);
            }
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-live2d-explorer-rt"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8UnormSrgb,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let egui_id = self.egui_renderer.register_native_texture(
                &self.device,
                &view,
                wgpu::FilterMode::Linear,
            );
            self.live2d_target = Some(OffscreenTarget {
                _texture: texture,
                view,
                egui_id,
                width: w,
                height: h,
            });
        }
        self.live2d_target.as_ref().unwrap().egui_id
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

struct DesktopApp {
    umd_path: PathBuf,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    initial_script: Option<String>,
    save_dir: Option<PathBuf>,

    mode: AppMode,
    catalog: AssetCatalog,
    vn: Option<VnSession>,
    audio: AudioPlayer,
    gpu: Option<GpuState>,

    // Explorer state
    tab: SidebarTab,
    search_query: String,
    gim_only: bool,
    selected_bank: usize,
    audio_search: String,
    zoom_scale: f32,
    fit_to_window: bool,
    nearest_filter: bool,
    preview: Option<ActivePreview>,
    live2d_preview: Option<Live2dPreviewState>,
    status_message: String,

    // Pointer tracking in physical pixels
    cursor_physical: (f32, f32),
}

impl DesktopApp {
    fn new(args: Args, catalog: AssetCatalog, vn: Option<VnSession>) -> Self {
        let mode = if args.play {
            AppMode::Playable
        } else {
            AppMode::Explorer
        };
        let status = format!(
            "Mounted {} ({:?}, {:?}, {:?})",
            catalog.disc_id,
            catalog.vfs.features().generation,
            catalog.vfs.features().audio_middleware,
            catalog.vfs.features().portrait_backend,
        );
        Self {
            umd_path: args.path,
            override_dirs: args.override_dirs,
            verify_crc: args.verify_crc,
            initial_script: args.script,
            save_dir: args.save_dir,
            mode,
            catalog,
            vn,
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
            live2d_preview: None,
            status_message: status,
            cursor_physical: (0.0, 0.0),
        }
    }

    fn ensure_vn_session(&mut self) -> bool {
        if self.vn.is_some() {
            return true;
        }
        match VnSession::open(
            &self.umd_path,
            &self.override_dirs,
            self.verify_crc,
            self.initial_script.as_deref(),
            self.save_dir.as_ref(),
        ) {
            Ok(session) => {
                self.vn = Some(session);
                true
            }
            Err(err) => {
                self.status_message = format!("Failed to start VN mode: {err}");
                false
            }
        }
    }

    fn switch_mode(&mut self, target: AppMode) {
        if self.mode == target {
            return;
        }
        match target {
            AppMode::Playable => {
                self.audio.stop();
                if self.ensure_vn_session() {
                    self.mode = AppMode::Playable;
                }
            }
            AppMode::Explorer => {
                self.audio.stop_vn_all();
                self.mode = AppMode::Explorer;
            }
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
        match self.mode {
            AppMode::Explorer => self.render_explorer_frame(),
            AppMode::Playable => self.render_playable_frame(),
        }
    }

    fn render_playable_frame(&mut self) {
        if !self.ensure_vn_session() {
            self.mode = AppMode::Explorer;
            return;
        }
        if let Some(ref mut vn) = self.vn {
            if let Err(err) = vn.tick(&mut self.audio) {
                self.status_message = format!("VN runtime error: {err}");
            }
        }

        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let ppp = gpu.window.scale_factor() as f32;

        let mut switch_to_explorer = false;
        let mut req_quick_save = false;
        let mut req_quick_load = false;
        let mut req_save_slot: Option<usize> = None;
        let mut req_load_slot: Option<usize> = None;
        let mut req_jump_script: Option<usize> = None;

        let ui_hidden = self.vn.as_ref().is_some_and(|v| v.runtime.ui_hidden);
        let top_bar_logical_h = if ui_hidden { 0.0 } else { 30.0 };

        let full_output = ctx.run(raw_input, |ctx| {
            let Some(ref mut vn) = self.vn else {
                return;
            };
            if vn.runtime.ui_hidden {
                return;
            }

            egui::TopBottomPanel::top("vn_hud_bar")
                .exact_height(top_bar_logical_h)
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        if ui
                            .button("Asset Explorer (F1)")
                            .on_hover_text("Switch to UMD Asset Explorer")
                            .clicked()
                        {
                            switch_to_explorer = true;
                        }
                        ui.separator();

                        let sid = vn.runtime.vm().state().script_id;
                        let sname = vn
                            .runtime
                            .host()
                            .resolved_scripts()
                            .get(sid)
                            .map(|r| r.stem.as_str())
                            .unwrap_or("?");
                        ui.label(
                            RichText::new(format!("{} [#{sid} {sname}]", self.catalog.disc_id))
                                .strong(),
                        );

                        if let Some(ref ch) = vn.runtime.state().chapter_title {
                            ui.label(RichText::new(format!("• {ch}")).weak());
                        }
                        ui.separator();

                        if ui
                            .selectable_label(vn.runtime.auto_mode, "Auto (A)")
                            .clicked()
                        {
                            vn.runtime.toggle_auto();
                        }
                        if ui
                            .selectable_label(vn.runtime.skip_read_mode, "Skip-Read (S)")
                            .clicked()
                        {
                            vn.runtime.toggle_skip_read();
                        }
                        if ui
                            .selectable_label(vn.runtime.backlog_open, "Backlog (B)")
                            .clicked()
                        {
                            vn.runtime.toggle_backlog();
                        }
                        if ui.button("Hide UI (H)").clicked() {
                            vn.runtime.toggle_ui_hidden();
                        }
                        ui.separator();

                        if ui.button("Q.Save (F5)").clicked() {
                            req_quick_save = true;
                        }
                        if ui.button("Q.Load (F9)").clicked() {
                            req_quick_load = true;
                        }
                        if ui
                            .selectable_label(vn.save_modal_open, "Slots (F6)")
                            .clicked()
                        {
                            vn.save_modal_open = !vn.save_modal_open;
                        }
                        ui.separator();

                        if ui.button("Script #1 (F2)").clicked() {
                            req_jump_script = Some(1);
                        }
                        if ui
                            .selectable_label(vn.chapter_picker_open, "Chapters (F3)")
                            .clicked()
                        {
                            vn.chapter_picker_open = !vn.chapter_picker_open;
                        }

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if let Some(ref bgm) = vn.runtime.state().active_bgm_label[0] {
                                ui.colored_label(
                                    Color32::from_rgb(135, 210, 255),
                                    format!("♪ {bgm}"),
                                );
                            }
                        });
                    });
                });

            // Optional Chapter / Script Selector modal
            if vn.chapter_picker_open {
                let mut open = vn.chapter_picker_open;
                egui::Window::new("Chapter / Script Jump (F3)")
                    .open(&mut open)
                    .default_width(360.0)
                    .default_height(420.0)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Filter:");
                            ui.text_edit_singleline(&mut vn.chapter_filter);
                        });
                        ui.separator();
                        let q = vn.chapter_filter.trim().to_ascii_lowercase();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for entry in vn.runtime.host().resolved_scripts() {
                                if !q.is_empty()
                                    && !entry.stem.to_ascii_lowercase().contains(&q)
                                    && !entry.script_id.to_string().contains(&q)
                                {
                                    continue;
                                }
                                let active = vn.runtime.vm().state().script_id == entry.script_id;
                                let label = format!("[{:03}] {}", entry.script_id, entry.stem);
                                if ui.selectable_label(active, label).clicked() {
                                    req_jump_script = Some(entry.script_id);
                                }
                            }
                        });
                    });
                vn.chapter_picker_open = open;
            }

            // Optional Save / Load Slots modal
            if vn.save_modal_open {
                let mut open = vn.save_modal_open;
                let existing = vn.save_manager.list_slots(10);
                egui::Window::new("Save / Load Slots (F6)")
                    .open(&mut open)
                    .default_width(420.0)
                    .show(ctx, |ui| {
                        ui.label(
                            RichText::new(format!(
                                "Save folder: {}",
                                vn.save_manager.save_dir().display()
                            ))
                            .weak(),
                        );
                        ui.separator();
                        for slot in 0..8 {
                            let info = existing.iter().find(|s| s.slot == slot);
                            ui.horizontal(|ui| {
                                ui.label(RichText::new(format!("Slot {}", slot + 1)).strong());
                                if ui.button("Save").clicked() {
                                    req_save_slot = Some(slot);
                                }
                                if ui
                                    .add_enabled(info.is_some(), egui::Button::new("Load"))
                                    .clicked()
                                {
                                    req_load_slot = Some(slot);
                                }
                                if let Some(meta) = info {
                                    let preview: String =
                                        meta.last_dialogue.chars().take(28).collect();
                                    ui.label(format!(
                                        "{} — {}",
                                        meta.script_name,
                                        preview.replace('\n', " ")
                                    ));
                                } else {
                                    ui.label(RichText::new("(empty)").weak());
                                }
                            });
                        }
                    });
                vn.save_modal_open = open;
            }
        });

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
                label: Some("ogw-desktop-vn-encoder"),
            });

        // Pass 1: Native HiDPI wgpu 2D scene compositor + Japanese ruby text & VN UI
        if let Some(ref mut vn) = self.vn {
            vn.render_scene(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                &view,
                &mut gpu.compositor,
                gpu.config.width,
                gpu.config.height,
                top_bar_logical_h * ppp,
            );
        }

        // Pass 2: Slim egui HUD bar & optional Save/Chapter modals layered on top (`LoadOp::Load`)
        gpu.egui_renderer.update_buffers(
            &gpu.device,
            &gpu.queue,
            &mut encoder,
            &tris,
            &screen_desc,
        );
        {
            let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("ogw-desktop-vn-hud-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Load,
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

        // Process deferred VN actions
        if switch_to_explorer {
            self.switch_mode(AppMode::Explorer);
        }
        if let Some(ref mut vn) = self.vn {
            if req_quick_save {
                vn.quick_save();
            }
            if req_quick_load {
                vn.quick_load(&mut self.audio);
            }
            if let Some(slot) = req_save_slot {
                vn.save_slot(slot);
            }
            if let Some(slot) = req_load_slot {
                vn.load_slot(slot, &mut self.audio);
                vn.save_modal_open = false;
            }
            if let Some(sid) = req_jump_script {
                self.audio.stop_vn_all();
                match vn.runtime.start_script_id(sid) {
                    Ok(()) => {
                        vn.chapter_picker_open = false;
                        vn.notify(format!("Jumped to script #{sid}"));
                    }
                    Err(err) => vn.notify(format!("Jump failed: {err}")),
                }
            }
        }
    }

    fn render_explorer_frame(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();

        let mut switch_to_playable = false;
        let mut pending_seekmap_gim: Option<ogw_vfs::SeekmapEntry> = None;
        let mut pending_resident_gim: Option<model::ResidentAsset> = None;
        let mut pending_resident_audio: Option<model::ResidentAsset> = None;
        let mut pending_bank_track: Option<(usize, usize)> = None;
        let mut pending_live2d_model: Option<usize> = None;
        let mut pending_live2d_motion: Option<usize> = None;
        let mut layer_changed = false;
        let mut filter_changed = false;

        // Tick active Live2D previewer and prepare its offscreen HiDPI texture ID before egui layout.
        let ppp = gpu.window.scale_factor() as f32;
        let live2d_tex_id = if self.tab == SidebarTab::Live2d {
            if let Some(ref mut l2d) = self.live2d_preview {
                let now = Instant::now();
                let dt = now.duration_since(l2d.last_tick).as_secs_f32().min(0.1);
                l2d.last_tick = now;
                l2d.instance.set_mouth_open(l2d.mouth_slider);
                l2d.instance.set_blush(l2d.blush);
                l2d.instance.update(dt);
                let (rw, rh) = l2d.desired_px;
                Some(gpu.ensure_live2d_target(rw, rh))
            } else {
                None
            }
        } else {
            None
        };

        let full_output = ctx.run(raw_input, |ctx| {
            // Top info bar
            egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Play Visual Novel (F1)")
                        .on_hover_text("Switch to playable Visual Novel mode")
                        .clicked()
                    {
                        switch_to_playable = true;
                    }
                    ui.separator();
                    ui.label(
                        RichText::new(format!(
                            "OpenGuyzware Explorer — {} [{}]",
                            self.catalog.disc_title, self.catalog.disc_id
                        ))
                        .strong(),
                    );
                    ui.separator();
                    let f = self.catalog.vfs.features();
                    ui.label(format!(
                        "{:?} | {:?} | {:?}",
                        f.generation, f.audio_middleware, f.portrait_backend
                    ));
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
                        if !self.catalog.live2d_models.is_empty() {
                            ui.selectable_value(
                                &mut self.tab,
                                SidebarTab::Live2d,
                                format!("Live2D ({})", self.catalog.live2d_models.len()),
                            );
                        }
                        ui.selectable_value(&mut self.tab, SidebarTab::Audio, "Audio");
                        ui.selectable_value(&mut self.tab, SidebarTab::FirstDat, "first.dat");
                        ui.selectable_value(&mut self.tab, SidebarTab::Pmf, "PMF");
                    });
                    ui.separator();

                    match self.tab {
                        SidebarTab::Live2d => {
                            ui.label(
                                RichText::new(format!(
                                    "Models ({} .moc)",
                                    self.catalog.live2d_models.len()
                                ))
                                .strong(),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("live2d_models_scroll")
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    for (idx, entry) in self.catalog.live2d_models.iter().enumerate()
                                    {
                                        let selected = self
                                            .live2d_preview
                                            .as_ref()
                                            .is_some_and(|p| p.model_idx == idx);
                                        let label = format!("[{idx:02}] {}", entry.name);
                                        if ui.selectable_label(selected, label).clicked() {
                                            pending_live2d_model = Some(idx);
                                        }
                                    }
                                });

                            ui.separator();
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "Motions ({} .mtn)",
                                        self.catalog.live2d_motions.len()
                                    ))
                                    .strong(),
                                );
                                if let Some(ref mut l2d) = self.live2d_preview {
                                    ui.checkbox(&mut l2d.motion_looping, "Loop");
                                    if ui.button("Stop").clicked() {
                                        l2d.instance.stop_motion();
                                        l2d.playing_motion_name = None;
                                    }
                                }
                            });

                            let mtn_query = if let Some(ref mut l2d) = self.live2d_preview {
                                ui.horizontal(|ui| {
                                    ui.label("Filter:");
                                    ui.text_edit_singleline(&mut l2d.motion_filter);
                                });
                                l2d.motion_filter.trim().to_ascii_lowercase()
                            } else {
                                ui.label(
                                    RichText::new("Select a .moc model above to play motions.")
                                        .weak(),
                                );
                                String::new()
                            };

                            egui::ScrollArea::vertical()
                                .id_salt("live2d_motions_scroll")
                                .show(ui, |ui| {
                                    for (idx, entry) in
                                        self.catalog.live2d_motions.iter().enumerate()
                                    {
                                        if !mtn_query.is_empty()
                                            && !entry
                                                .name
                                                .to_ascii_lowercase()
                                                .contains(&mtn_query)
                                        {
                                            continue;
                                        }
                                        let active = self.live2d_preview.as_ref().is_some_and(
                                            |p| p.playing_motion_name.as_deref() == Some(&entry.name),
                                        );
                                        let label = format!("[{idx:03}] {}", entry.name);
                                        if ui.selectable_label(active, label).clicked() {
                                            pending_live2d_motion = Some(idx);
                                        }
                                    }
                                });
                        }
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
                                    let header = format!("{} ({})", group.container, filtered.len());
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
                                                let label =
                                                    format!("{} ({} B)", entry.name, entry.size);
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

            // Optional right-hand Live2D parameter scrubber panel
            if self.tab == SidebarTab::Live2d {
                if let Some(ref mut l2d) = self.live2d_preview {
                    egui::SidePanel::right("live2d_params_panel")
                        .default_width(290.0)
                        .min_width(220.0)
                        .show(ctx, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Parameters").strong());
                                if ui.button("Reset All").clicked() {
                                    l2d.instance.reset_params_to_default();
                                    l2d.mouth_slider = 0.0;
                                    l2d.blush = false;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.checkbox(&mut l2d.instance.auto_blink, "Auto Blink");
                                ui.checkbox(&mut l2d.instance.auto_breath, "Breath");
                                ui.checkbox(&mut l2d.blush, "Blush");
                            });
                            ui.add(
                                egui::Slider::new(&mut l2d.mouth_slider, 0.0..=1.0)
                                    .text("Lip-Sync"),
                            );
                            ui.horizontal(|ui| {
                                ui.label("Filter:");
                                ui.text_edit_singleline(&mut l2d.param_filter);
                            });
                            ui.separator();

                            let q = l2d.param_filter.trim().to_ascii_lowercase();
                            let defs = l2d.instance.model().params.clone();
                            egui::ScrollArea::vertical()
                                .id_salt("live2d_params_scroll")
                                .show(ui, |ui| {
                                    for (idx, def) in defs.iter().enumerate() {
                                        if !q.is_empty()
                                            && !def.id.to_ascii_lowercase().contains(&q)
                                        {
                                            continue;
                                        }
                                        let mut val = l2d.instance.param_values()[idx];
                                        let resp = ui.add(
                                            egui::Slider::new(&mut val, def.min..=def.max)
                                                .text(&def.id)
                                                .step_by(0.01),
                                        );
                                        if resp.changed() {
                                            l2d.instance.set_param_by_index(idx, val);
                                        }
                                    }
                                });
                        });
                }
            }

            // Central live wgpu preview pane (Live2D mesh previewer OR GIM texture previewer)
            egui::CentralPanel::default().show(ctx, |ui| {
                if self.tab == SidebarTab::Live2d {
                    if let Some(ref mut l2d) = self.live2d_preview {
                        let model = l2d.instance.model();
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&l2d.model_name).strong());
                            ui.separator();
                            ui.label(format!(
                                "moc v{} | {}x{} | {} params | {} deformers | {} drawables ({} active)",
                                model.version,
                                model.canvas_width,
                                model.canvas_height,
                                model.params.len(),
                                model.deformers.len(),
                                model.drawables.len(),
                                l2d.last_mesh_count
                            ));
                            ui.separator();
                            ui.add(egui::Slider::new(&mut l2d.zoom, 0.5..=2.5).text("Zoom"));
                            if let Some(ref mname) = l2d.playing_motion_name {
                                ui.colored_label(
                                    Color32::from_rgb(130, 215, 255),
                                    format!("▶ {mname}"),
                                );
                            }
                        });
                        ui.separator();

                        let avail = ui.available_size();
                        let px_w = ((avail.x * ppp).round() as u32).clamp(256, 2048);
                        let px_h = ((avail.y * ppp).round() as u32).clamp(256, 2048);
                        l2d.desired_px = (px_w, px_h);

                        if let Some(tex_id) = live2d_tex_id {
                            ui.centered_and_justified(|ui| {
                                ui.image(egui::load::SizedTexture::new(tex_id, avail));
                            });
                        }
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(
                                    "Select a Live2D .moc model on the left to inspect its rig,\n\
                                     scrub parameters in real time, and play .mtn motion curves at native HiDPI.",
                                )
                                .weak(),
                            );
                        });
                    }
                } else if let Some(ref mut prev) = self.preview {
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
                            ui.add(
                                egui::Slider::new(&mut self.zoom_scale, 0.25..=4.0).text("Zoom"),
                            );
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
                                 select a CRI audio track from Audio Banks to play,\n\
                                 or click 'Play Visual Novel (F1)' to run the game live.",
                            )
                            .weak(),
                        );
                    });
                }
            });
        });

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

        // Pass 0 (when Live2D tab has an active model): render HiDPI indexed Live2D meshes into offscreen target
        if self.tab == SidebarTab::Live2d {
            if let (Some(ref mut l2d), Some(ref rt)) =
                (&mut self.live2d_preview, &gpu.live2d_target)
            {
                let cw = l2d.instance.model().canvas_width as f32;
                let ch = l2d.instance.model().canvas_height as f32;
                let vp = ViewportRect::fit_logical(rt.width, rt.height, cw, ch);
                let meshes = l2d.instance.evaluate_meshes();
                l2d.last_mesh_count = meshes.len();

                let mut cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                let z = l2d.zoom;
                let transform = MeshTransform {
                    pivot: [cw * 0.5, ch * 0.45],
                    scale: [z, z],
                    translate: [cw * 0.5, ch * 0.45],
                };
                for mesh in meshes {
                    let Some(tex_key) = l2d.texture_keys.get(mesh.texture_index as usize) else {
                        continue;
                    };
                    let blend = match mesh.blend_mode {
                        Live2dBlendMode::Alpha => BlendMode::Alpha,
                        Live2dBlendMode::Additive => BlendMode::Additive,
                        Live2dBlendMode::Multiply => BlendMode::Multiply,
                    };
                    cmds.push(DrawCommand::Mesh(MeshCommand {
                        texture: TextureRef::Cached(tex_key.clone()),
                        positions: mesh.positions,
                        uvs: mesh.uvs,
                        indices: mesh.indices,
                        color: [1.0, 1.0, 1.0, mesh.opacity],
                        blend_mode: blend,
                        transform,
                        apply_camera: false,
                    }));
                }

                gpu.live2d_compositor.render_commands(
                    &gpu.device,
                    &gpu.queue,
                    &mut encoder,
                    &rt.view,
                    vp,
                    CameraTransform::default(),
                    &cmds,
                    wgpu::Color {
                        r: 0.11,
                        g: 0.12,
                        b: 0.15,
                        a: 1.0,
                    },
                );
            }
        }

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

        if switch_to_playable {
            self.switch_mode(AppMode::Playable);
            return;
        }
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
        if let Some(model_idx) = pending_live2d_model {
            match self.catalog.load_live2d_model(model_idx) {
                Ok(loaded) => {
                    let mut tex_keys = Vec::with_capacity(loaded.textures.len());
                    if let Some(ref mut gpu) = self.gpu {
                        for (path, gim) in &loaded.textures {
                            gpu.live2d_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                path,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                            tex_keys.push(path.clone());
                        }
                    }
                    self.status_message = format!(
                        "Loaded Live2D {} ({}x{}, {} textures)",
                        loaded.name,
                        loaded.model.canvas_width,
                        loaded.model.canvas_height,
                        loaded.textures.len()
                    );
                    self.live2d_preview = Some(Live2dPreviewState {
                        model_idx,
                        model_name: loaded.name,
                        instance: Live2dModelInstance::new(loaded.model),
                        texture_keys: tex_keys,
                        playing_motion_name: None,
                        motion_looping: true,
                        zoom: 1.0,
                        mouth_slider: 0.0,
                        blush: false,
                        param_filter: String::new(),
                        motion_filter: String::new(),
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        desired_px: (768, 768),
                    });
                }
                Err(err) => self.status_message = format!("Live2D load error: {err}"),
            }
        }
        if let Some(motion_idx) = pending_live2d_motion {
            match self.catalog.load_live2d_motion(motion_idx) {
                Ok((mname, clip)) => {
                    if let Some(ref mut l2d) = self.live2d_preview {
                        let looping = l2d.motion_looping;
                        l2d.instance.play_motion(clip, looping);
                        l2d.playing_motion_name = Some(mname.clone());
                        self.status_message = format!("Playing Live2D motion {mname}");
                    }
                }
                Err(err) => self.status_message = format!("Live2D motion error: {err}"),
            }
        }
    }

    fn handle_playable_key(&mut self, code: KeyCode) {
        if code == KeyCode::F1 {
            self.switch_mode(AppMode::Explorer);
            return;
        }
        let Some(ref mut vn) = self.vn else {
            return;
        };
        match code {
            KeyCode::Space | KeyCode::Enter => {
                let _ = vn.runtime.advance();
                vn.dispatch_audio_cues(&mut self.audio);
            }
            KeyCode::ArrowUp => {
                if vn.runtime.backlog_open {
                    vn.scroll_backlog(1);
                } else {
                    vn.runtime.move_choice_selection(-1);
                }
            }
            KeyCode::ArrowDown => {
                if vn.runtime.backlog_open {
                    vn.scroll_backlog(-1);
                } else {
                    vn.runtime.move_choice_selection(1);
                }
            }
            KeyCode::KeyA => {
                vn.runtime.toggle_auto();
                vn.notify(if vn.runtime.auto_mode {
                    "Auto Mode: ON"
                } else {
                    "Auto Mode: OFF"
                });
            }
            KeyCode::KeyS | KeyCode::Tab => {
                vn.runtime.toggle_skip_read();
                vn.notify(if vn.runtime.skip_read_mode {
                    "Skip-Read Mode: ON"
                } else {
                    "Skip-Read Mode: OFF"
                });
            }
            KeyCode::KeyB | KeyCode::KeyL => {
                vn.runtime.toggle_backlog();
            }
            KeyCode::KeyH => {
                vn.runtime.toggle_ui_hidden();
            }
            KeyCode::Escape => {
                if vn.runtime.backlog_open {
                    vn.runtime.backlog_open = false;
                } else if vn.chapter_picker_open {
                    vn.chapter_picker_open = false;
                } else if vn.save_modal_open {
                    vn.save_modal_open = false;
                } else if vn.runtime.ui_hidden {
                    vn.runtime.ui_hidden = false;
                }
            }
            KeyCode::F2 => {
                self.audio.stop_vn_all();
                if vn.runtime.host().resolved_scripts().len() > 1 {
                    let _ = vn.runtime.start_script_id(1);
                    vn.notify("Jumped to Script #1");
                }
            }
            KeyCode::F3 => {
                vn.chapter_picker_open = !vn.chapter_picker_open;
            }
            KeyCode::F5 => {
                vn.quick_save();
            }
            KeyCode::F6 => {
                vn.save_modal_open = !vn.save_modal_open;
            }
            KeyCode::F9 => {
                vn.quick_load(&mut self.audio);
            }
            KeyCode::Digit1
            | KeyCode::Digit2
            | KeyCode::Digit3
            | KeyCode::Digit4
            | KeyCode::Digit5
            | KeyCode::Digit6
            | KeyCode::Digit7
            | KeyCode::Digit8
            | KeyCode::Digit9 => {
                let idx = match code {
                    KeyCode::Digit1 => 0,
                    KeyCode::Digit2 => 1,
                    KeyCode::Digit3 => 2,
                    KeyCode::Digit4 => 3,
                    KeyCode::Digit5 => 4,
                    KeyCode::Digit6 => 5,
                    KeyCode::Digit7 => 6,
                    KeyCode::Digit8 => 7,
                    KeyCode::Digit9 => 8,
                    _ => 0,
                };
                if vn.runtime.choose(idx).is_ok() {
                    vn.dispatch_audio_cues(&mut self.audio);
                }
            }
            _ => {}
        }
    }
}

impl ApplicationHandler for DesktopApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title(format!("OpenGuyzware — {}", self.catalog.disc_title))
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
        let mut egui_consumed = false;
        let mut egui_wants_kb = false;
        let mut egui_wants_ptr = false;

        if let Some(gpu) = self.gpu.as_mut() {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            repaint = resp.repaint;
            egui_consumed = resp.consumed;
            egui_wants_kb = gpu.egui_ctx.wants_keyboard_input();
            egui_wants_ptr = gpu.egui_ctx.wants_pointer_input();
        }

        match event {
            WindowEvent::CloseRequested => {
                self.audio.stop_all();
                event_loop.exit();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(new_size.width, new_size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_physical = (position.x as f32, position.y as f32);
                if self.mode == AppMode::Playable && !egui_wants_ptr {
                    if let Some(ref mut vn) = self.vn {
                        vn.handle_cursor_moved(self.cursor_physical.0, self.cursor_physical.1);
                    }
                }
            }
            WindowEvent::MouseInput {
                state: ElementState::Pressed,
                button,
                ..
            } => {
                if self.mode == AppMode::Playable && !egui_consumed && !egui_wants_ptr {
                    if let Some(ref mut vn) = self.vn {
                        match button {
                            MouseButton::Left => {
                                vn.handle_left_click(
                                    self.cursor_physical.0,
                                    self.cursor_physical.1,
                                    &mut self.audio,
                                );
                            }
                            MouseButton::Right => {
                                vn.runtime.toggle_ui_hidden();
                            }
                            _ => {}
                        }
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.mode == AppMode::Playable && !egui_consumed && !egui_wants_ptr {
                    let y = match delta {
                        MouseScrollDelta::LineDelta(_, dy) => dy,
                        MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 30.0,
                    };
                    if let Some(ref mut vn) = self.vn {
                        if y > 0.2 {
                            vn.scroll_backlog(1);
                        } else if y < -0.2 {
                            vn.scroll_backlog(-1);
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                if let PhysicalKey::Code(code) = key_ev.physical_key {
                    if self.mode == AppMode::Explorer && code == KeyCode::F1 && !egui_wants_kb {
                        self.switch_mode(AppMode::Playable);
                    } else if self.mode == AppMode::Playable && !egui_wants_kb {
                        self.handle_playable_key(code);
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                let live2d_animating =
                    self.tab == SidebarTab::Live2d && self.live2d_preview.is_some();
                if self.mode == AppMode::Playable || self.audio.is_playing() || live2d_animating {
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
    let catalog = AssetCatalog::open(args.path.clone(), &args.override_dirs, args.verify_crc)?;
    let vn = if args.play {
        Some(VnSession::open(
            &args.path,
            &args.override_dirs,
            args.verify_crc,
            args.script.as_deref(),
            args.save_dir.as_ref(),
        )?)
    } else {
        None
    };

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = DesktopApp::new(args, catalog, vn);
    event_loop.run_app(&mut app)?;
    Ok(())
}
