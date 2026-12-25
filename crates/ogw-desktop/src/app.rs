use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use ogw_engine::{
    GalleryTab, GameLibrary, PlayerAction, PlayerOverlayMode, SaveManager, SAVE_SLOT_COUNT,
};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::ActiveEventLoop;
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio_player::AudioPlayer;
use crate::diagnostics;
use crate::explorer::{ExplorerState, SidebarTab};
use crate::gamepad::GamepadController;
use crate::input::{set_window_fullscreen, FlowchartDragTracker, WheelAccumulator};
use crate::library_ui::{
    render_library_ui, LibraryAction, LibraryCoverTextures, LibraryPlatformFilter, LibrarySortOrder,
};
use crate::model::AssetCatalog;
use crate::renderer::GpuState;
use crate::vn_player::VnSession;
use crate::Args;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AppMode {
    Library,
    Explorer,
    Playable,
}

pub(crate) struct DesktopApp {
    pub(crate) umd_path: Option<PathBuf>,
    pub(crate) disc2_path: Option<PathBuf>,
    pub(crate) override_dirs: Vec<PathBuf>,
    pub(crate) verify_crc: bool,
    pub(crate) initial_script: Option<String>,
    pub(crate) save_dir: Option<PathBuf>,
    pub(crate) custom_font: Option<PathBuf>,
    pub(crate) diagnostics: diagnostics::DiagnosticArgs,

    pub(crate) mode: AppMode,
    pub(crate) library: GameLibrary,
    pub(crate) library_path: PathBuf,
    pub(crate) cover_cache_dir: PathBuf,
    pub(crate) library_selected: Option<String>,
    pub(crate) library_filter: String,
    pub(crate) library_platform_filter: LibraryPlatformFilter,
    pub(crate) library_sort_order: LibrarySortOrder,
    pub(crate) library_grid_cols: usize,
    pub(crate) saved_series_ids: HashSet<String>,
    pub(crate) cover_textures: LibraryCoverTextures,

    pub(crate) catalog: Option<AssetCatalog>,
    pub(crate) vn: Option<VnSession>,
    pub(crate) audio: AudioPlayer,
    pub(crate) gamepad: GamepadController,
    pub(crate) last_gamepad_poll: Instant,
    pub(crate) gpu: Option<GpuState>,

    // Playable UI & window coordination state
    pub(crate) flowchart_search_buf: String,
    pub(crate) flowchart_drag: FlowchartDragTracker,
    pub(crate) wheel_accum: WheelAccumulator,
    pub(crate) modifiers: ModifiersState,
    pub(crate) last_vn_fullscreen_setting: Option<bool>,
    pub(crate) vn_hud_height_logical: f32,

    // Explorer state
    pub(crate) explorer: ExplorerState,
    pub(crate) status_message: String,

    // Pointer tracking in physical pixels
    pub(crate) cursor_physical: (f32, f32),
    pub(crate) gallery_drag_active: bool,
    pub(crate) gallery_drag_is_pan: bool,
    pub(crate) gallery_drag_moved: bool,
    pub(crate) gallery_drag_start_px: (f32, f32),
    pub(crate) gallery_drag_last_px: (f32, f32),
}

impl DesktopApp {
    pub(crate) fn new(args: Args, catalog: Option<AssetCatalog>, vn: Option<VnSession>) -> Self {
        let library_path = GameLibrary::default_library_path();
        let cover_cache_dir = GameLibrary::default_cover_cache_dir();
        let mut library = GameLibrary::load_or_default(&library_path);
        library.sort_by_recent_then_title();
        let library_selected = library.games.first().map(|g| g.logical_series_id.clone());

        let (mode, status) = if args.path.is_none() {
            (
                AppMode::Library,
                format!(
                    "Loaded {} title(s) from {}",
                    library.games.len(),
                    library_path.display()
                ),
            )
        } else if args.play {
            let disc_lbl = vn
                .as_ref()
                .map(|v| v.core.runtime.host().disc_id().to_string())
                .unwrap_or_else(|| "UMD".to_string());
            (AppMode::Playable, format!("Playing {disc_lbl}"))
        } else {
            let status = catalog
                .as_ref()
                .map(|c| {
                    format!(
                        "Mounted {} ({:?}, {:?}, {:?})",
                        c.disc_id,
                        c.vfs.features().generation,
                        c.vfs.features().audio_middleware,
                        c.vfs.features().portrait_backend,
                    )
                })
                .unwrap_or_else(|| "Ready".to_string());
            (AppMode::Explorer, status)
        };

        let mut app = Self {
            umd_path: args.path,
            disc2_path: args.disc2,
            override_dirs: args.override_dirs,
            verify_crc: args.verify_crc,
            initial_script: args.script,
            save_dir: args.save_dir,
            custom_font: args.font,
            diagnostics: args.diagnostics,
            mode,
            library,
            library_path,
            cover_cache_dir,
            library_selected,
            library_filter: String::new(),
            library_platform_filter: LibraryPlatformFilter::All,
            library_sort_order: LibrarySortOrder::Recent,
            library_grid_cols: 1,
            saved_series_ids: HashSet::new(),
            cover_textures: LibraryCoverTextures::default(),
            catalog,
            vn,
            audio: AudioPlayer::new(),
            gamepad: GamepadController::new(),
            last_gamepad_poll: Instant::now(),
            gpu: None,
            flowchart_search_buf: String::new(),
            flowchart_drag: FlowchartDragTracker::default(),
            wheel_accum: WheelAccumulator::default(),
            modifiers: ModifiersState::empty(),
            last_vn_fullscreen_setting: None,
            vn_hud_height_logical: 34.0,
            explorer: ExplorerState::new(),
            status_message: status,
            cursor_physical: (0.0, 0.0),
            gallery_drag_active: false,
            gallery_drag_is_pan: false,
            gallery_drag_moved: false,
            gallery_drag_start_px: (0.0, 0.0),
            gallery_drag_last_px: (0.0, 0.0),
        };
        app.refresh_saved_series_ids();
        app
    }

    pub(crate) fn refresh_saved_series_ids(&mut self) {
        self.saved_series_ids.clear();
        for game in &self.library.games {
            let mgr = SaveManager::default_for_series(&game.logical_series_id);
            if mgr.has_any_save(SAVE_SLOT_COUNT) {
                self.saved_series_ids.insert(game.logical_series_id.clone());
            }
        }
    }

    pub(crate) fn sync_window_fullscreen_from_vn(&mut self) {
        let Some(ref vn) = self.vn else {
            return;
        };
        let desired = vn.core.settings.fullscreen;
        if self.last_vn_fullscreen_setting == Some(desired) {
            return;
        }
        self.last_vn_fullscreen_setting = Some(desired);
        if let Some(ref gpu) = self.gpu {
            set_window_fullscreen(&gpu.window, desired);
        }
    }

    pub(crate) fn toggle_fullscreen(&mut self) {
        let currently_full = self
            .gpu
            .as_ref()
            .is_some_and(|gpu| gpu.window.fullscreen().is_some());
        let next = !currently_full;
        if let Some(ref gpu) = self.gpu {
            set_window_fullscreen(&gpu.window, next);
        }
        if let Some(ref mut vn) = self.vn {
            vn.core.settings.fullscreen = next;
            vn.core.persist_settings();
            self.last_vn_fullscreen_setting = Some(next);
            vn.notify(if next {
                "Fullscreen On (Alt+Enter / F12)"
            } else {
                "Windowed Mode (Alt+Enter / F12)"
            });
        }
    }

    pub(crate) fn save_library(&mut self) {
        if let Err(err) = self.library.save(&self.library_path) {
            self.status_message = format!("Failed to save library.json: {err}");
        }
    }

    pub(crate) fn update_window_title(&self) {
        let Some(ref gpu) = self.gpu else {
            return;
        };
        let title = match self.mode {
            AppMode::Library => "OpenGuyzware — Game Library".to_string(),
            AppMode::Explorer => self
                .catalog
                .as_ref()
                .map(|c| format!("OpenGuyzware Explorer — {}", c.disc_title))
                .unwrap_or_else(|| "OpenGuyzware Explorer".to_string()),
            AppMode::Playable => self
                .vn
                .as_ref()
                .map(|v| format!("OpenGuyzware — {}", v.core.runtime.host().disc_id()))
                .unwrap_or_else(|| "OpenGuyzware".to_string()),
        };
        gpu.window.set_title(&title);
    }

    pub(crate) fn ensure_catalog(&mut self) -> bool {
        if self.catalog.is_some() {
            return true;
        }
        let Some(ref path) = self.umd_path else {
            return false;
        };
        match AssetCatalog::open(path.clone(), &self.override_dirs, self.verify_crc) {
            Ok(cat) => {
                self.status_message = format!(
                    "Mounted {} ({:?}, {:?}, {:?})",
                    cat.disc_id,
                    cat.vfs.features().generation,
                    cat.vfs.features().audio_middleware,
                    cat.vfs.features().portrait_backend,
                );
                self.catalog = Some(cat);
                true
            }
            Err(err) => {
                self.status_message = format!("Failed to open Explorer: {err}");
                false
            }
        }
    }

    pub(crate) fn ensure_vn_session(&mut self) -> bool {
        if self.vn.is_some() {
            return true;
        }
        let Some(ref path) = self.umd_path else {
            return false;
        };
        match VnSession::open(
            path,
            self.disc2_path.as_ref(),
            &self.override_dirs,
            self.verify_crc,
            self.initial_script.as_deref(),
            self.save_dir.as_ref(),
            self.custom_font.as_deref(),
            &self.diagnostics,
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

    pub(crate) fn launch_from_library(&mut self, series_id: &str, target_mode: AppMode) {
        let Some(entry) = self.library.find_game(series_id).cloned() else {
            return;
        };
        let Some(disc1) = entry.primary_disc_path().cloned() else {
            self.status_message = format!("No disc path configured for {}", entry.title);
            return;
        };
        let disc2 = entry.disc2_path().cloned();

        // Tear down any previous session cleanly
        if let Some(ref mut vn) = self.vn {
            vn.stop_movie(&mut self.audio);
            vn.core.persist_system_save();
        }
        self.audio.stop_all();
        self.vn = None;
        self.catalog = None;
        self.explorer.clear_previews();
        if let Some(ref mut gpu) = self.gpu {
            gpu.compositor.clear_texture_cache();
            gpu.live2d_compositor.clear_texture_cache();
            gpu.mp_compositor.clear_texture_cache();
        }

        self.umd_path = Some(disc1);
        self.disc2_path = disc2;
        self.override_dirs = entry.override_dirs.clone();
        self.custom_font = entry.custom_font_path.clone();
        self.initial_script = None;

        self.library.mark_played(&entry.logical_series_id);
        self.save_library();

        self.switch_mode(target_mode);
    }

    pub(crate) fn switch_mode(&mut self, target: AppMode) {
        if self.mode == target {
            return;
        }
        match target {
            AppMode::Library => {
                if let Some(ref mut vn) = self.vn {
                    vn.stop_movie(&mut self.audio);
                    vn.core.persist_system_save();
                }
                self.audio.stop_all();
                self.vn = None;
                self.catalog = None;
                self.flowchart_drag.cancel();
                self.flowchart_search_buf.clear();
                self.last_vn_fullscreen_setting = None;
                self.refresh_saved_series_ids();
                self.mode = AppMode::Library;
                self.update_window_title();
            }
            AppMode::Playable => {
                self.audio.stop();
                if self.ensure_vn_session() {
                    self.mode = AppMode::Playable;
                    self.update_window_title();
                }
            }
            AppMode::Explorer => {
                if let Some(ref mut vn) = self.vn {
                    vn.stop_movie(&mut self.audio);
                    vn.core.persist_system_save();
                }
                self.audio.stop_vn_all();
                if self.ensure_catalog() {
                    self.mode = AppMode::Explorer;
                    self.update_window_title();
                }
            }
        }
    }

    fn render_frame(&mut self) {
        match self.mode {
            AppMode::Library => self.render_library_frame(),
            AppMode::Explorer => self.render_explorer_frame(),
            AppMode::Playable => self.render_playable_frame(),
        }
    }

    fn render_library_frame(&mut self) {
        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let mut pending_action: Option<LibraryAction> = None;

        let full_output = ctx.run(raw_input, |ctx| {
            let gpu_ref = &mut *gpu;
            pending_action = render_library_ui(
                ctx,
                &self.library,
                &mut self.library_selected,
                &mut self.library_filter,
                &mut self.library_platform_filter,
                &mut self.library_sort_order,
                &mut self.library_grid_cols,
                &self.saved_series_ids,
                &self.status_message,
                &mut self.cover_textures,
                |w, h, rgba| {
                    gpu_ref.upload_rgba_texture(w, h, rgba, wgpu::FilterMode::Linear, None)
                },
            );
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
                label: Some("ogw-desktop-library-encoder"),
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
                label: Some("ogw-desktop-library-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.04,
                            g: 0.05,
                            b: 0.08,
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

        if let Some(act) = pending_action {
            self.handle_library_action(act);
        }
    }

    fn handle_library_action(&mut self, action: LibraryAction) {
        match action {
            LibraryAction::LaunchPlay(sid) => {
                self.launch_from_library(&sid, AppMode::Playable);
            }
            LibraryAction::LaunchContinue(sid) => {
                self.launch_from_library(&sid, AppMode::Playable);
                if let Some(ref mut vn) = self.vn {
                    vn.core.continue_latest_save(&mut self.audio);
                }
            }
            LibraryAction::LaunchExplorer(sid) => {
                self.launch_from_library(&sid, AppMode::Explorer);
            }
            LibraryAction::AddIso => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Add PSP or PS3 .iso Image")
                    .add_filter("Disc ISO Image", &["iso", "ISO"])
                    .pick_file()
                {
                    match self.library.add_disc(&path, Some(&self.cover_cache_dir)) {
                        Ok((entry, _)) => {
                            if let Some(ref p) = entry.icon0_cache_path {
                                self.cover_textures.invalidate_path(p);
                            }
                            if let Some(ref p) = entry.pic1_cache_path {
                                self.cover_textures.invalidate_path(p);
                            }
                            self.library_selected = Some(entry.logical_series_id.clone());
                            self.status_message = format!(
                                "Added {} [{}] ({} disc(s))",
                                entry.title,
                                entry.logical_series_id,
                                entry.discs.len()
                            );
                            self.refresh_saved_series_ids();
                            self.save_library();
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to add ISO: {err}");
                        }
                    }
                }
            }
            LibraryAction::AddUmdFolder => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Add Extracted PSP UMD or PS3 Disc Folder")
                    .pick_folder()
                {
                    match self.library.add_disc(&dir, Some(&self.cover_cache_dir)) {
                        Ok((entry, _)) => {
                            if let Some(ref p) = entry.icon0_cache_path {
                                self.cover_textures.invalidate_path(p);
                            }
                            if let Some(ref p) = entry.pic1_cache_path {
                                self.cover_textures.invalidate_path(p);
                            }
                            self.library_selected = Some(entry.logical_series_id.clone());
                            self.status_message = format!(
                                "Added {} [{}] ({} disc(s))",
                                entry.title,
                                entry.logical_series_id,
                                entry.discs.len()
                            );
                            self.refresh_saved_series_ids();
                            self.save_library();
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to add disc folder: {err}");
                        }
                    }
                }
            }
            LibraryAction::ScanFolder => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Scan Folder for PSP / PS3 ISO or Disc Dumps")
                    .pick_folder()
                {
                    let report = self
                        .library
                        .scan_directory(&dir, Some(&self.cover_cache_dir));
                    self.status_message = format!(
                        "Scanned {} candidate(s): {} disc(s) indexed into {} logical game(s) ({} cover(s) extracted, {} error(s))",
                        report.scanned_candidates,
                        report.added_or_updated_discs,
                        report.paired_games_count,
                        report.covers_extracted,
                        report.errors.len()
                    );
                    if self.library_selected.is_none() {
                        self.library_selected = self
                            .library
                            .games
                            .first()
                            .map(|g| g.logical_series_id.clone());
                    }
                    self.refresh_saved_series_ids();
                    self.save_library();
                }
            }
            LibraryAction::AttachDisc2Iso(sid) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Attach Disc 2 (.iso)")
                    .add_filter("PSP ISO Image", &["iso", "ISO"])
                    .pick_file()
                {
                    match self
                        .library
                        .attach_disc_to_game(&sid, &path, Some(&self.cover_cache_dir))
                    {
                        Ok(entry) => {
                            self.status_message = format!(
                                "Paired Disc 2 onto {} ({} discs total)",
                                entry.title,
                                entry.discs.len()
                            );
                            self.save_library();
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to attach Disc 2: {err}");
                        }
                    }
                }
            }
            LibraryAction::AttachDisc2Folder(sid) => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Attach Disc 2 Extracted UMD Folder")
                    .pick_folder()
                {
                    match self
                        .library
                        .attach_disc_to_game(&sid, &dir, Some(&self.cover_cache_dir))
                    {
                        Ok(entry) => {
                            self.status_message = format!(
                                "Paired Disc 2 onto {} ({} discs total)",
                                entry.title,
                                entry.discs.len()
                            );
                            self.save_library();
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to attach Disc 2: {err}");
                        }
                    }
                }
            }
            LibraryAction::AddOverrideDir(sid) => {
                if let Some(dir) = rfd::FileDialog::new()
                    .set_title("Select Mod / Translation Override Folder")
                    .pick_folder()
                {
                    if let Err(err) = self.library.add_override_dir(&sid, dir.clone()) {
                        self.status_message = format!("Failed to add override folder: {err}");
                    } else {
                        self.status_message = format!("Added override folder: {}", dir.display());
                        self.save_library();
                    }
                }
            }
            LibraryAction::RemoveOverrideDir(sid, idx) => {
                if self.library.remove_override_dir(&sid, idx).is_ok() {
                    self.status_message = "Removed override folder".to_string();
                    self.save_library();
                }
            }
            LibraryAction::PickCustomFont(sid) => {
                if let Some(font) = rfd::FileDialog::new()
                    .set_title("Choose Custom Font (.ttf / .otf / .ttc)")
                    .add_filter("Fonts", &["ttf", "otf", "ttc", "TTF", "OTF", "TTC"])
                    .pick_file()
                {
                    if let Err(err) = self.library.set_custom_font(&sid, Some(font.clone())) {
                        self.status_message = format!("Failed to set font: {err}");
                    } else {
                        self.status_message = format!("Set custom font: {}", font.display());
                        self.save_library();
                    }
                }
            }
            LibraryAction::ClearCustomFont(sid) => {
                if self.library.set_custom_font(&sid, None).is_ok() {
                    self.status_message = "Reset custom font to system default".to_string();
                    self.save_library();
                }
            }
            LibraryAction::RemoveGame(sid) => {
                if self.library.remove_game(&sid) {
                    self.library_selected = self
                        .library
                        .games
                        .first()
                        .map(|g| g.logical_series_id.clone());
                    self.saved_series_ids.remove(&sid);
                    self.status_message = format!("Removed {sid} from library");
                    self.save_library();
                }
            }
        }
    }
}

impl ApplicationHandler for DesktopApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gpu.is_some() {
            return;
        }
        let initial_title = match self.mode {
            AppMode::Library => "OpenGuyzware — Game Library".to_string(),
            AppMode::Explorer => self
                .catalog
                .as_ref()
                .map(|c| format!("OpenGuyzware Explorer — {}", c.disc_title))
                .unwrap_or_else(|| "OpenGuyzware Explorer".to_string()),
            AppMode::Playable => self
                .vn
                .as_ref()
                .map(|v| format!("OpenGuyzware — {}", v.core.runtime.host().disc_id()))
                .unwrap_or_else(|| "OpenGuyzware".to_string()),
        };
        let attrs = Window::default_attributes()
            .with_title(initial_title)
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
                if let Some(ref mut vn) = self.vn {
                    vn.stop_movie(&mut self.audio);
                    vn.core.persist_system_save();
                }
                self.audio.stop_all();
                event_loop.exit();
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(new_size.width, new_size.height);
                    gpu.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor_physical = (position.x as f32, position.y as f32);
                if self.mode == AppMode::Playable {
                    if let Some(ref mut vn) = self.vn {
                        if self.flowchart_drag.is_active()
                            && vn.core.overlay_mode == PlayerOverlayMode::Flowchart
                        {
                            let scale = vn.core.last_viewport.scale;
                            if let Some((dx_v, dy_v)) = self.flowchart_drag.move_to(
                                self.cursor_physical.0,
                                self.cursor_physical.1,
                                scale,
                            ) {
                                vn.pan_flowchart(dx_v, dy_v);
                            }
                        } else if self.gallery_drag_active
                            && vn.core.overlay_mode == PlayerOverlayMode::Gallery
                        {
                            if !self.gallery_drag_moved {
                                let total_dx =
                                    self.cursor_physical.0 - self.gallery_drag_start_px.0;
                                let total_dy =
                                    self.cursor_physical.1 - self.gallery_drag_start_px.1;
                                if total_dx.hypot(total_dy) >= 5.0 {
                                    self.gallery_drag_moved = true;
                                }
                            }
                            if self.gallery_drag_moved {
                                let dx = self.cursor_physical.0 - self.gallery_drag_last_px.0;
                                let dy = self.cursor_physical.1 - self.gallery_drag_last_px.1;
                                self.gallery_drag_last_px = self.cursor_physical;
                                let _ = vn.handle_pointer_drag(dx, dy, self.gallery_drag_is_pan);
                            }
                        } else if !egui_wants_ptr {
                            vn.handle_cursor_moved(self.cursor_physical.0, self.cursor_physical.1);
                        }
                    }
                }
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if self.mode == AppMode::Playable {
                    match (button, state) {
                        (MouseButton::Left, ElementState::Pressed) => {
                            if !egui_consumed && !egui_wants_ptr {
                                if let Some(ref mut vn) = self.vn {
                                    if vn.core.overlay_mode == PlayerOverlayMode::Flowchart {
                                        self.flowchart_drag
                                            .begin(self.cursor_physical.0, self.cursor_physical.1);
                                    } else if vn.core.overlay_mode == PlayerOverlayMode::Gallery
                                        && matches!(
                                            vn.core.active_gallery_tab(),
                                            GalleryTab::FreePhoto
                                                | GalleryTab::Sns
                                                | GalleryTab::ToradoraExtras
                                        )
                                    {
                                        self.gallery_drag_active = true;
                                        self.gallery_drag_is_pan = false;
                                        self.gallery_drag_moved = false;
                                        self.gallery_drag_start_px = self.cursor_physical;
                                        self.gallery_drag_last_px = self.cursor_physical;
                                    } else {
                                        vn.handle_left_click(
                                            self.cursor_physical.0,
                                            self.cursor_physical.1,
                                            &mut self.audio,
                                        );
                                    }
                                }
                            }
                        }
                        (MouseButton::Left, ElementState::Released) => {
                            if let Some((px, py)) = self
                                .flowchart_drag
                                .end(self.cursor_physical.0, self.cursor_physical.1)
                            {
                                if let Some(ref mut vn) = self.vn {
                                    vn.handle_left_click(px, py, &mut self.audio);
                                }
                            } else if self.gallery_drag_active && !self.gallery_drag_is_pan {
                                let was_moved = self.gallery_drag_moved;
                                self.gallery_drag_active = false;
                                self.gallery_drag_moved = false;
                                if !was_moved {
                                    if let Some(ref mut vn) = self.vn {
                                        vn.handle_left_click(
                                            self.cursor_physical.0,
                                            self.cursor_physical.1,
                                            &mut self.audio,
                                        );
                                    }
                                }
                            }
                        }
                        (MouseButton::Middle, ElementState::Pressed)
                            if !egui_consumed && !egui_wants_ptr =>
                        {
                            if let Some(ref vn) = self.vn {
                                if vn.core.overlay_mode == PlayerOverlayMode::Gallery
                                    && vn.core.active_gallery_tab() == GalleryTab::FreePhoto
                                {
                                    self.gallery_drag_active = true;
                                    self.gallery_drag_is_pan = true;
                                    self.gallery_drag_moved = false;
                                    self.gallery_drag_start_px = self.cursor_physical;
                                    self.gallery_drag_last_px = self.cursor_physical;
                                }
                            }
                        }
                        (MouseButton::Middle, ElementState::Released) => {
                            if self.gallery_drag_active && self.gallery_drag_is_pan {
                                self.gallery_drag_active = false;
                                self.gallery_drag_moved = false;
                            }
                        }
                        (MouseButton::Right, ElementState::Pressed)
                            if !egui_consumed && !egui_wants_ptr =>
                        {
                            self.flowchart_drag.cancel();
                            let start_pan = self.vn.as_ref().is_some_and(|vn| {
                                vn.core.overlay_mode == PlayerOverlayMode::Gallery
                                    && vn.core.active_gallery_tab() == GalleryTab::FreePhoto
                            });
                            if start_pan {
                                self.gallery_drag_active = true;
                                self.gallery_drag_is_pan = true;
                                self.gallery_drag_moved = false;
                                self.gallery_drag_start_px = self.cursor_physical;
                                self.gallery_drag_last_px = self.cursor_physical;
                            } else if let Some(ref mut vn) = self.vn {
                                vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                            }
                        }
                        (MouseButton::Right, ElementState::Released)
                            if self.gallery_drag_active && self.gallery_drag_is_pan =>
                        {
                            let was_moved = self.gallery_drag_moved;
                            self.gallery_drag_active = false;
                            self.gallery_drag_moved = false;
                            if !was_moved {
                                if let Some(ref mut vn) = self.vn {
                                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.mode == AppMode::Playable && !egui_consumed && !egui_wants_ptr {
                    let dy_lines = match delta {
                        MouseScrollDelta::LineDelta(_, dy) => dy,
                        MouseScrollDelta::PixelDelta(p) => (p.y as f32) / 30.0,
                    };
                    let steps = self.wheel_accum.accumulate(dy_lines);
                    if steps != 0 {
                        if let Some(ref mut vn) = self.vn {
                            vn.handle_mouse_wheel(steps, &mut self.audio);
                        }
                    }
                }
            }
            WindowEvent::KeyboardInput { event: key_ev, .. }
                if key_ev.state == ElementState::Pressed =>
            {
                if let PhysicalKey::Code(code) = key_ev.physical_key {
                    let alt_enter = code == KeyCode::Enter && self.modifiers.alt_key();
                    if (alt_enter || code == KeyCode::F12) && !key_ev.repeat {
                        self.toggle_fullscreen();
                    } else if self.mode == AppMode::Library && !egui_wants_kb {
                        self.handle_library_key(code);
                    } else if self.mode == AppMode::Explorer
                        && code == KeyCode::F1
                        && !egui_wants_kb
                    {
                        self.switch_mode(AppMode::Playable);
                    } else if self.mode == AppMode::Playable {
                        let diagnostic_key = matches!(code, KeyCode::F10 | KeyCode::F11);
                        let modal_open =
                            self.vn.as_ref().is_some_and(|vn| vn.human_flag_modal.open);
                        let free_photo_snap = code == KeyCode::KeyP
                            && !key_ev.repeat
                            && !egui_wants_kb
                            && !modal_open
                            && self.vn.as_ref().is_some_and(|vn| {
                                vn.core.overlay_mode == PlayerOverlayMode::Gallery
                                    && vn.core.active_gallery_tab() == GalleryTab::FreePhoto
                            });
                        if free_photo_snap {
                            if let Some(ref mut vn) = self.vn {
                                vn.handle_action(PlayerAction::SnapFreePhoto, &mut self.audio);
                            }
                        } else if (diagnostic_key && !key_ev.repeat)
                            || (!diagnostic_key && !egui_wants_kb && !modal_open)
                        {
                            self.handle_playable_key(code);
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                let live2d_animating = self.explorer.tab == SidebarTab::Live2d
                    && self.explorer.live2d_preview.is_some();
                let mp_animating = self.explorer.tab == SidebarTab::MotionPortrait
                    && self.explorer.mp_preview.is_some();
                if self.mode == AppMode::Playable
                    || self.audio.is_playing()
                    || live2d_animating
                    || mp_animating
                {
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
