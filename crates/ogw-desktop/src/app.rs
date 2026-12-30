use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ogw_engine::{
    canonical_series_save_id, default_patches_root_dir, detect_ppsspp_memstick_dirs,
    detect_rpcs3_data_dirs, detect_vita3k_fs_roots, export_save_bundle, import_native_save_dir,
    import_save_bundle, inspect_native_save_dir, inspect_save_bundle, is_native_save_dir,
    is_save_bundle_path, is_supported_patch_drop_path, ppsspp_savedata_dir,
    push_native_save_to_emulator, rpcs3_savedata_roots, summarize_series_saves,
    vita3k_savedata_roots, GalleryTab, GameLibrary, NativeImportOptions, NativeSavePlatform,
    PatchInstallOutcome, PatchMatchResult, PlayerAction, PlayerOverlayMode,
    SaveBundleExportOptions, SaveBundleImportOptions, SaveImportMode, SaveManager,
    SeriesSaveSummary,
};
use ogw_vfs::is_extracted_umd_dir;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::audio_player::AudioPlayer;
use crate::companion::{sync_dialogue_snapshot, CompanionBackendKind, CompanionUiState};
use crate::diagnostics;
use crate::explorer::{ExplorerState, SidebarTab};
use crate::gamepad::{GamepadController, GamepadInput};
use crate::input::{set_window_fullscreen, FlowchartDragTracker, WheelAccumulator};
use crate::library_ui::{
    render_library_ui, LibraryAction, LibraryCoverTextures, LibraryPlatformFilter,
    LibrarySortOrder, LibraryViewCache,
};
use crate::model::AssetCatalog;
use crate::patch_ui::{
    render_patch_overlays, PatchInspectOutcome, PatchModalAction, PatchNoticeModal, PatchUiState,
    PendingPatchTargetPicker,
};
use crate::renderer::GpuState;
use crate::reports_ui::{render_reports_window, ReportImageView, ReportsUiAction, ReportsUiState};
use crate::save_manager_ui::{render_save_manager_modal, SaveManagerAction, SaveManagerModalState};
use crate::vn_player::VnSession;
use crate::{Args, UiLaunchOverrides};

fn parse_ppsspp_addr(raw: &str, default_port: u16) -> (String, u16) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return ("127.0.0.1".to_string(), default_port);
    }
    if let Ok(port) = trimmed.parse::<u16>() {
        if port > 0 {
            return ("127.0.0.1".to_string(), port);
        }
    }
    if let Some(rest) = trimmed.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once("]:") {
            if let Ok(port) = after.trim().parse::<u16>() {
                if port > 0 && !host.trim().is_empty() {
                    return (host.trim().to_string(), port);
                }
            }
        }
    } else if let Some((host, port_str)) = trimmed.rsplit_once(':') {
        if let Ok(port) = port_str.trim().parse::<u16>() {
            if port > 0 {
                let clean_host = if host.trim().is_empty() {
                    "127.0.0.1"
                } else {
                    host.trim()
                };
                return (clean_host.to_string(), port);
            }
        }
    }
    (trimmed.to_string(), default_port)
}

fn auto_select_companion_for_vn(companion: &mut CompanionUiState, vn: &VnSession) {
    let host = vn.core.runtime.host();
    companion.auto_select_backend_for_game(
        host.generation(),
        host.vfs().features().is_ps3,
        Some(host.disc_id()),
        Some(host.vfs().umd().source_path()),
    );
}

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
    pub(crate) ui_overrides: UiLaunchOverrides,
    pub(crate) diagnostics: diagnostics::DiagnosticArgs,

    pub(crate) mode: AppMode,
    pub(crate) library: GameLibrary,
    pub(crate) library_path: PathBuf,
    pub(crate) cover_cache_dir: PathBuf,
    pub(crate) patches_root_dir: PathBuf,
    pub(crate) playing_series_id: Option<String>,
    pub(crate) patch_ui: PatchUiState,
    pub(crate) companion: CompanionUiState,
    pub(crate) reports_ui: ReportsUiState,
    pub(crate) library_selected: Option<String>,
    pub(crate) library_filter: String,
    pub(crate) library_platform_filter: LibraryPlatformFilter,
    pub(crate) library_sort_order: LibrarySortOrder,
    pub(crate) library_grid_cols: usize,
    pub(crate) saved_series_ids: HashSet<String>,
    pub(crate) library_save_summaries: HashMap<String, SeriesSaveSummary>,
    pub(crate) save_manager_ui: SaveManagerModalState,
    pub(crate) cover_textures: LibraryCoverTextures,
    pub(crate) library_view_cache: LibraryViewCache,
    pub(crate) cached_active_patch_badge: Option<(String, String, String, String, Option<String>)>,
    pub(crate) next_repaint_at: Option<Instant>,

    pub(crate) catalog: Option<AssetCatalog>,
    pub(crate) vn: Option<VnSession>,
    pub(crate) audio: AudioPlayer,
    pub(crate) gamepad: GamepadController,
    pub(crate) pending_gamepad_input: GamepadInput,
    pub(crate) last_gamepad_poll: Instant,
    pub(crate) was_playable_animating: bool,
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
        let patches_root_dir = default_patches_root_dir();
        let mut library = GameLibrary::load_or_default(&library_path);
        library.sort_by_recent_then_title();
        let library_selected = library.games.first().map(|g| g.logical_series_id.clone());
        let playing_series_id = vn
            .as_ref()
            .map(|v| v.core.runtime.logical_series_id().to_string());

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

        let mut companion = CompanionUiState::new();
        if let Some(ref bin) = args.ppsspp_bin {
            companion.ppsspp_binary_path = bin.display().to_string();
        }
        if let Some(ref bin) = args.rpcs3_bin {
            companion.rpcs3_binary_path = bin.display().to_string();
        }
        if let Some(ref bin) = args.vita3k_bin {
            companion.vita3k_binary_path = bin.display().to_string();
        }
        if let Some(ref v) = vn {
            auto_select_companion_for_vn(&mut companion, v);
        }
        let initial_source_path = vn
            .as_ref()
            .map(|v| v.core.runtime.host().vfs().umd().source_path())
            .or(args.path.as_deref());
        let initial_disc_id = vn.as_ref().map(|v| v.core.runtime.host().disc_id());
        if let Some(ref addr) = args.ppsspp_addr {
            let (host, port) = parse_ppsspp_addr(addr, companion.parsed_ppsspp_port());
            companion.set_backend(CompanionBackendKind::Ppsspp, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.connect_ppsspp(host, port);
        } else if args.rpcs3 {
            companion.set_backend(CompanionBackendKind::Rpcs3, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.attach_running(initial_source_path, initial_disc_id);
        } else if args.vita3k {
            companion.set_backend(CompanionBackendKind::Vita3k, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.attach_running(initial_source_path, initial_disc_id);
        } else if args.play && args.launch_ppsspp {
            companion.set_backend(CompanionBackendKind::Ppsspp, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.launch_and_connect(initial_source_path, initial_disc_id);
        } else if args.play && args.launch_rpcs3 {
            companion.set_backend(CompanionBackendKind::Rpcs3, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.launch_and_connect(initial_source_path, initial_disc_id);
        } else if args.play && args.launch_vita3k {
            companion.set_backend(CompanionBackendKind::Vita3k, true);
            companion.config.sync_enabled = true;
            companion.panel_open = true;
            companion.launch_and_connect(initial_source_path, initial_disc_id);
        }

        let ui_overrides = UiLaunchOverrides::from_args(&args);
        let mut app = Self {
            umd_path: args.path,
            disc2_path: args.disc2,
            override_dirs: args.override_dirs,
            verify_crc: args.verify_crc,
            initial_script: args.script,
            save_dir: args.save_dir,
            custom_font: args.font,
            ui_overrides,
            diagnostics: args.diagnostics,
            mode,
            library,
            library_path,
            cover_cache_dir,
            patches_root_dir,
            playing_series_id,
            patch_ui: PatchUiState::default(),
            companion,
            reports_ui: ReportsUiState::default(),
            library_selected,
            library_filter: String::new(),
            library_platform_filter: LibraryPlatformFilter::All,
            library_sort_order: LibrarySortOrder::Recent,
            library_grid_cols: 1,
            saved_series_ids: HashSet::new(),
            library_save_summaries: HashMap::new(),
            save_manager_ui: SaveManagerModalState::default(),
            cover_textures: LibraryCoverTextures::default(),
            library_view_cache: LibraryViewCache::default(),
            cached_active_patch_badge: None,
            next_repaint_at: None,
            catalog,
            vn,
            audio: AudioPlayer::new(),
            gamepad: GamepadController::new(),
            pending_gamepad_input: GamepadInput::default(),
            last_gamepad_poll: Instant::now(),
            was_playable_animating: false,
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
        app.refresh_library_status_cache();
        app.refresh_active_patch_badge();
        app.refresh_library_save_summaries();
        app
    }

    pub(crate) fn refresh_library_status_cache(&mut self) {
        self.library_view_cache.refresh_statuses(&self.library);
    }

    pub(crate) fn refresh_active_patch_badge(&mut self) {
        self.cached_active_patch_badge = self
            .playing_series_id
            .as_deref()
            .and_then(|sid| self.library.find_game(sid))
            .and_then(|g| {
                g.active_language_patches().first().map(|p| {
                    (
                        g.logical_series_id.clone(),
                        p.id.clone(),
                        p.language_code.clone(),
                        p.display_name.clone(),
                        p.authors.clone(),
                    )
                })
            });
    }

    /// Returns true when the active frame is genuinely animating at display refresh rate.
    pub(crate) fn should_continuously_redraw(&self) -> bool {
        let live2d_animating = self.mode == AppMode::Explorer
            && self.explorer.tab == SidebarTab::Live2d
            && self.explorer.live2d_preview.is_some();
        let mp_animating = self.mode == AppMode::Explorer
            && self.explorer.tab == SidebarTab::MotionPortrait
            && self.explorer.mp_preview.is_some();
        let playable_animating = match self.mode {
            AppMode::Playable => self.vn.as_ref().is_some_and(|vn| {
                vn.pmf_player.is_decoding_live()
                    || vn.core.needs_continuous_redraw()
                    || self.audio.has_active_fade()
                    || !self.pending_gamepad_input.is_empty()
            }),
            _ => false,
        };
        playable_animating || live2d_animating || mp_animating
    }

    pub(crate) fn poll_gamepad_into_pending(&mut self) -> bool {
        let now = Instant::now();
        let dt = now
            .duration_since(self.last_gamepad_poll)
            .as_secs_f32()
            .min(0.1);
        self.last_gamepad_poll = now;
        let polled = self.gamepad.poll_inputs(dt);
        let had_input = !polled.is_empty();
        if had_input {
            self.pending_gamepad_input.extend(polled);
        }
        had_input
    }

    fn tear_down_vn_session(&mut self) {
        if let Some(ref mut vn) = self.vn {
            vn.stop_movie(&mut self.audio);
            vn.core.flush_pending_settings_save();
            vn.core.persist_system_save();
        }
        self.was_playable_animating = false;
    }

    pub(crate) fn schedule_repaint_after(&mut self, delay: Duration) {
        if delay.is_zero() {
            self.next_repaint_at = None;
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.window.request_redraw();
            }
            return;
        }
        if delay == Duration::MAX {
            return;
        }
        let target = Instant::now() + delay;
        self.next_repaint_at = Some(match self.next_repaint_at {
            Some(prev) => prev.min(target),
            None => target,
        });
    }

    pub(crate) fn refresh_library_save_summaries(&mut self) {
        self.saved_series_ids.clear();
        self.library_save_summaries.clear();
        for game in &self.library.games {
            let mgr = SaveManager::default_for_series(&game.logical_series_id);
            let summary = summarize_series_saves(&game.logical_series_id, &mgr);
            if summary.slot_count > 0 || summary.has_quicksave {
                self.saved_series_ids.insert(game.logical_series_id.clone());
            }
            self.library_save_summaries
                .insert(game.logical_series_id.clone(), summary);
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
            self.ui_overrides,
            &self.diagnostics,
        ) {
            Ok(session) => {
                auto_select_companion_for_vn(&mut self.companion, &session);
                self.vn = Some(session);
                self.refresh_active_patch_badge();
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
        self.tear_down_vn_session();
        self.audio.stop_all();
        self.vn = None;
        self.catalog = None;
        self.explorer.clear_previews();
        if let Some(ref mut gpu) = self.gpu {
            gpu.free_textures(self.explorer.drain_pending_free());
            gpu.compositor.clear_texture_cache();
            gpu.live2d_compositor.clear_texture_cache();
            gpu.mp_compositor.clear_texture_cache();
        }

        self.umd_path = Some(disc1);
        self.disc2_path = disc2;
        self.override_dirs = entry.effective_override_dirs();
        self.custom_font = entry.custom_font_path.clone();
        self.initial_script = None;
        self.playing_series_id = Some(entry.logical_series_id.clone());

        self.library.mark_played(&entry.logical_series_id);
        self.refresh_library_status_cache();
        self.refresh_active_patch_badge();
        self.save_library();

        self.switch_mode(target_mode);
    }

    pub(crate) fn reload_active_session_for_patch(&mut self, series_id: &str) {
        let Some(entry) = self.library.find_game(series_id).cloned() else {
            return;
        };
        let Some(disc1) = entry.primary_disc_path().cloned() else {
            return;
        };
        let disc2 = entry.disc2_path().cloned();

        // Preserve current script if user was mid-game when dropping a patch!
        let resume_script = self.vn.as_ref().and_then(|vn| {
            if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                let sid = vn.core.runtime.vm().state().script_id;
                vn.core
                    .runtime
                    .host()
                    .resolved_scripts()
                    .get(sid)
                    .map(|s| s.stem.clone())
            } else {
                None
            }
        });

        self.tear_down_vn_session();
        self.audio.stop_all();
        self.vn = None;
        self.catalog = None;
        self.explorer.clear_previews();
        if let Some(ref mut gpu) = self.gpu {
            gpu.free_textures(self.explorer.drain_pending_free());
            gpu.compositor.clear_texture_cache();
            gpu.live2d_compositor.clear_texture_cache();
            gpu.mp_compositor.clear_texture_cache();
        }

        self.umd_path = Some(disc1);
        self.disc2_path = disc2;
        self.override_dirs = entry.effective_override_dirs();
        self.custom_font = entry.custom_font_path.clone();
        self.initial_script = resume_script;
        self.playing_series_id = Some(entry.logical_series_id.clone());
        self.refresh_active_patch_badge();

        if self.ensure_vn_session() {
            if let Some(ref mut vn) = self.vn {
                let badge = entry
                    .active_language_badge()
                    .unwrap_or_else(|| "Patch".to_string());
                vn.notify(format!("Language patch active ({badge})!"));
            }
            self.mode = AppMode::Playable;
            self.update_window_title();
        }
    }

    pub(crate) fn poll_patch_worker(&mut self) {
        if let Some(outcome) = self.patch_ui.poll_inspect_worker() {
            self.handle_patch_inspect_outcome(outcome);
            if let Some(ref gpu) = self.gpu {
                gpu.window.request_redraw();
            }
        }
        let Some((result, auto_reload_playing)) = self.patch_ui.poll_worker() else {
            return;
        };
        match result {
            Ok(outcome) => self.on_patch_install_succeeded(outcome, auto_reload_playing),
            Err(err) => {
                self.status_message = format!("Patch install failed: {err}");
                self.patch_ui.notice_modal = Some(PatchNoticeModal {
                    title: "Community Patch Could Not Be Applied".to_string(),
                    is_error: true,
                    summary: "The community patch could not be applied to the target disc."
                        .to_string(),
                    detail_lines: vec![
                        err,
                        "Tip: Verify you are using an unmodified clean Japanese ISO dump matching the patch's README requirements. Your original ISO was not modified."
                            .to_string(),
                    ],
                    installed_series_id: None,
                    installed_patch_id: None,
                });
            }
        }
        if let Some(ref gpu) = self.gpu {
            gpu.window.request_redraw();
        }
    }

    fn on_patch_install_succeeded(
        &mut self,
        outcome: PatchInstallOutcome,
        auto_reload_playing: bool,
    ) {
        let sid = outcome.series_id.clone();
        let patch_id = outcome.patch.id.clone();
        let patch_name = outcome.patch.display_name.clone();
        let lang = outcome.patch.language.clone();
        let format_label = outcome.patch.format_label.clone();
        let authors = outcome.patch.authors.clone();
        let summary_excerpt = outcome.patch.attribution_summary.clone();
        let files_count = outcome.patch.files_patched_count;

        if let Err(err) = self.library.upsert_language_patch(&sid, outcome.patch) {
            self.status_message = format!("Installed patch but failed to update library: {err}");
            return;
        }
        self.library_selected = Some(sid.clone());
        self.refresh_library_status_cache();
        self.refresh_active_patch_badge();
        self.save_library();

        let game_title = self
            .library
            .find_game(&sid)
            .map(|g| g.title.clone())
            .unwrap_or_else(|| sid.clone());

        self.status_message = format!(
            "Installed {lang} patch '{patch_name}' for {game_title} ({files_count} patched file(s))"
        );

        let is_currently_playing_this_game = self.mode == AppMode::Playable
            && self
                .playing_series_id
                .as_deref()
                .is_some_and(|p| p.eq_ignore_ascii_case(&sid));

        if auto_reload_playing && is_currently_playing_this_game {
            self.reload_active_session_for_patch(&sid);
            return;
        }

        let mut details = vec![
            format!("Game: {game_title} [{sid}]"),
            format!("Patch: {patch_name} ({format_label}, {files_count} patched file(s))"),
        ];
        if let Some(ref a) = authors {
            details.push(format!("Community Credits: {a}"));
        }
        if let Some(ref ex) = summary_excerpt {
            details.push(ex.clone());
        }
        if outcome.skipped_helpers > 0 {
            details.push(format!(
                "Safely ignored {} bundled helper executable/script file(s) — applied natively.",
                outcome.skipped_helpers
            ));
        }
        for w in outcome.warnings {
            details.push(format!("Note: {w}"));
        }
        details.push(
            "Your original clean disc dump was not modified. Toggle Japanese ↔ translated anytime in the game inspector."
                .to_string(),
        );

        self.patch_ui.notice_modal = Some(PatchNoticeModal {
            title: format!("{lang} Patch Ready!"),
            is_error: false,
            summary: format!("{game_title} is now ready to play in {lang}!"),
            detail_lines: details,
            installed_series_id: Some(sid),
            installed_patch_id: Some(patch_id),
        });
    }

    pub(crate) fn handle_patch_modal_action(&mut self, action: PatchModalAction) {
        match action {
            PatchModalAction::ConfirmTargetGame(series_id) => {
                if let Some(picker) = self.patch_ui.pending_picker.take() {
                    if let Some(game) = self.library.find_game(&series_id).cloned() {
                        self.patch_ui.start_install(
                            picker.inspected,
                            game,
                            self.patches_root_dir.clone(),
                            picker.auto_reload_playing,
                        );
                    }
                }
            }
            PatchModalAction::LaunchInstalledGame(series_id) => {
                self.launch_from_library(&series_id, AppMode::Playable);
            }
            PatchModalAction::OpenPatchCredits(series_id, patch_id) => {
                self.open_patch_credits(&series_id, &patch_id);
            }
        }
    }

    pub(crate) fn open_patch_credits(&mut self, series_id: &str, patch_id: &str) {
        let Some(game) = self.library.find_game(series_id) else {
            return;
        };
        let Some(patch) = game
            .language_patches
            .iter()
            .find(|p| p.id == patch_id)
            .cloned()
        else {
            return;
        };
        self.patch_ui.open_credits(game.title.clone(), patch);
    }

    /// Handles any file or directory dragged and dropped onto the OpenGuyzware desktop window:
    /// - `.iso` or extracted UMD/PS3 disc folder -> adds to Game Library (auto-pairing multi-disc)
    /// - `.ttf` / `.otf` / `.ttc` font -> attaches custom font to active/selected game
    /// - Community language patch (`.zip`, `.xdelta`, `.patch`, `.ppf`, `.bps`, `.ups`, `.ips`,
    ///   `.tar.gz`, `.7z`, `.json`, or folder) -> inspects, auto-matches across library, and installs!
    pub(crate) fn handle_dropped_path(&mut self, path: PathBuf) {
        if self.patch_ui.inspect_job.is_some() || self.patch_ui.active_job.is_some() {
            self.status_message =
                "Wait for the active patch inspection or installation to finish before dropping another file."
                    .to_string();
            return;
        }

        // 0. Portable .ogwsave.zip save bundles and native SAVEDATA folders in Library mode.
        if self.mode == AppMode::Library {
            if is_save_bundle_path(&path) {
                self.handle_dropped_save_bundle(&path);
                return;
            }
            if is_native_save_dir(&path) {
                self.handle_dropped_native_save_dir(&path);
                return;
            }
        }

        // 1. Custom font drop (.ttf / .otf / .ttc)
        if path.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
        {
            let target_sid = if self.mode == AppMode::Playable {
                self.playing_series_id.clone()
            } else {
                self.library_selected.clone()
            };
            if let Some(sid) = target_sid {
                if self
                    .library
                    .set_custom_font(&sid, Some(path.clone()))
                    .is_ok()
                {
                    self.save_library();
                    self.custom_font = Some(path.clone());
                    if let Some(ref mut vn) = self.vn {
                        let _ = vn.core.set_custom_font(Some(path.as_path()), true);
                    }
                    self.status_message = format!("Applied custom font: {}", path.display());
                    return;
                }
            }
        }

        // 2. Game disc drop (.iso or extracted UMD/PS3 directory)
        let is_iso = path.is_file()
            && path
                .extension()
                .and_then(|s| s.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("iso"));
        if is_iso || (path.is_dir() && is_extracted_umd_dir(&path)) {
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
                        "Added {} [{}] ({} disc(s)) to library",
                        entry.title,
                        entry.logical_series_id,
                        entry.discs.len()
                    );
                    self.refresh_library_status_cache();
                    self.refresh_library_save_summaries();
                    self.save_library();
                }
                Err(err) => {
                    self.status_message = format!("Failed to add disc: {err}");
                }
            }
            return;
        }

        // 3. Community language patch drop!
        if !is_supported_patch_drop_path(&path) {
            self.status_message = format!(
                "Unrecognized dropped file: {} (drop a .iso game disc, .ttf/.otf font, or community patch .zip/.xdelta/.patch/.ppf/.bps/.ups/.ips/folder)",
                path.display()
            );
            return;
        }

        // If the user is playing a CLI-launched game that isn't yet in library.json, register it seamlessly
        // so drag-and-drop patching works even when launched via `ogw-desktop game.iso --play`!
        if self.mode == AppMode::Playable {
            if let Some(ref umd_path) = self.umd_path.clone() {
                let already_present = self
                    .playing_series_id
                    .as_deref()
                    .and_then(|sid| self.library.find_game(sid))
                    .is_some();
                if !already_present {
                    if let Ok((entry, _)) =
                        self.library.add_disc(umd_path, Some(&self.cover_cache_dir))
                    {
                        if let Some(ref d2) = self.disc2_path.clone() {
                            let _ = self.library.attach_disc_to_game(
                                &entry.logical_series_id,
                                d2,
                                Some(&self.cover_cache_dir),
                            );
                        }
                        self.playing_series_id = Some(entry.logical_series_id.clone());
                        self.refresh_library_status_cache();
                        self.save_library();
                    }
                }
            }
        }

        let preferred_sid = if self.mode == AppMode::Playable {
            self.playing_series_id.clone()
        } else {
            self.library_selected.clone()
        };
        let auto_reload = self.mode == AppMode::Playable;
        self.begin_patch_install_from_path(path, preferred_sid.as_deref(), None, auto_reload);
    }

    pub(crate) fn begin_patch_install_from_path(
        &mut self,
        path: PathBuf,
        preferred_series_id: Option<&str>,
        explicit_series_id: Option<&str>,
        auto_reload_playing: bool,
    ) {
        self.status_message = format!(
            "Inspecting patch {}...",
            path.file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.display().to_string())
        );
        self.patch_ui.start_inspect(
            path,
            self.library.clone(),
            preferred_series_id.map(str::to_string),
            explicit_series_id.map(str::to_string),
            auto_reload_playing,
        );
    }

    fn handle_patch_inspect_outcome(&mut self, outcome: PatchInspectOutcome) {
        let (inspected, match_res) = match outcome.result {
            Ok(pair) => pair,
            Err(err) => {
                self.status_message = format!("Could not read community patch: {err}");
                self.patch_ui.notice_modal = Some(PatchNoticeModal {
                    title: "Unsupported Community Patch".to_string(),
                    is_error: true,
                    summary: format!(
                        "Could not inspect {}",
                        outcome
                            .path
                            .file_name()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_else(|| outcome.path.display().to_string())
                    ),
                    detail_lines: vec![err],
                    installed_series_id: None,
                    installed_patch_id: None,
                });
                return;
            }
        };

        if let Some(forced_sid) = outcome.explicit_series_id {
            if let Some(game) = self.library.find_game(&forced_sid).cloned() {
                self.patch_ui.start_install(
                    inspected,
                    game,
                    self.patches_root_dir.clone(),
                    outcome.auto_reload_playing,
                );
                return;
            }
        }

        let Some(match_res) = match_res else {
            return;
        };

        match match_res {
            PatchMatchResult::Matched {
                series_id, reason, ..
            } => {
                if let Some(game) = self.library.find_game(&series_id).cloned() {
                    self.status_message = format!("Installing patch ({reason})...");
                    self.patch_ui.start_install(
                        inspected,
                        game,
                        self.patches_root_dir.clone(),
                        outcome.auto_reload_playing,
                    );
                }
            }
            PatchMatchResult::Ambiguous { candidates } => {
                self.patch_ui.pending_picker = Some(PendingPatchTargetPicker {
                    inspected,
                    candidates,
                    auto_reload_playing: outcome.auto_reload_playing,
                });
            }
            PatchMatchResult::NoMatchingGameInLibrary { message, .. } => {
                self.status_message = message.clone();
                self.patch_ui.notice_modal = Some(PatchNoticeModal {
                    title: "Add Clean Game Dump First".to_string(),
                    is_error: false,
                    summary: "No matching game found in your library yet.".to_string(),
                    detail_lines: vec![
                        message,
                        "Community patch rules require your own legally dumped original Japanese ISO or disc folder."
                            .to_string(),
                    ],
                    installed_series_id: None,
                    installed_patch_id: None,
                });
            }
        }
    }

    pub(crate) fn switch_mode(&mut self, target: AppMode) {
        if self.mode == target {
            return;
        }
        match target {
            AppMode::Library => {
                self.companion.clear_pending_text_sync();
                self.tear_down_vn_session();
                self.audio.stop_all();
                self.vn = None;
                self.catalog = None;
                self.flowchart_drag.cancel();
                self.flowchart_search_buf.clear();
                self.last_vn_fullscreen_setting = None;
                self.refresh_library_save_summaries();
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
                self.companion.clear_pending_text_sync();
                self.tear_down_vn_session();
                self.audio.stop_vn_all();
                if self.ensure_catalog() {
                    self.mode = AppMode::Explorer;
                    self.update_window_title();
                }
            }
        }
    }

    pub(crate) fn capture_companion_into_report(&mut self, bundle_dir: &std::path::Path) {
        let emu_label = self
            .companion
            .latest_frame_emulator()
            .unwrap_or_else(|| self.companion.active_backend())
            .display_name();
        let Some(png) = self.companion.latest_frame_png().map(|b| b.to_vec()) else {
            self.reports_ui.status_message = format!("No {emu_label} frame available to capture.");
            return;
        };
        let Some(mut flag) = self
            .reports_ui
            .records
            .iter()
            .find(|r| r.bundle_dir == bundle_dir)
            .map(|r| r.flag.clone())
        else {
            self.reports_ui.status_message = "Report bundle not found.".to_string();
            return;
        };
        match ogw_engine::attach_reference_to_bundle(bundle_dir, &mut flag, &png, emu_label) {
            Ok(()) => {
                self.reports_ui.invalidate_bundle_textures(bundle_dir);
                self.reports_ui.reload();
                self.reports_ui.image_view = ReportImageView::SideBySide;
                self.reports_ui.status_message =
                    format!("Captured live {emu_label} frame and refreshed compare.png.");
            }
            Err(err) => {
                self.reports_ui.status_message =
                    format!("Failed to attach {emu_label} frame: {err}");
            }
        }
    }

    fn render_frame(&mut self) {
        self.poll_patch_worker();
        self.companion.poll_and_update();
        self.reports_ui.poll_background_jobs();
        let _ = self.save_manager_ui.poll_scan();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.free_textures(self.save_manager_ui.drain_pending_free());
        }
        self.next_repaint_at = None;
        let egui_delay = match self.mode {
            AppMode::Library => self.render_library_frame(),
            AppMode::Explorer => self.render_explorer_frame(),
            AppMode::Playable => self.render_playable_frame(),
        };
        if self.should_continuously_redraw() {
            self.was_playable_animating = self.mode == AppMode::Playable;
            self.next_repaint_at = None;
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.window.request_redraw();
            }
            return;
        }
        self.was_playable_animating = false;
        self.schedule_repaint_after(egui_delay);
        if self.mode == AppMode::Playable {
            let toast_rem = self
                .vn
                .as_ref()
                .and_then(|vn| vn.diagnostic_toast_remaining());
            let music_progress_playing = self.audio.is_bgm_playing(0)
                && self.vn.as_ref().is_some_and(|vn| {
                    vn.core.overlay_mode == PlayerOverlayMode::Gallery
                        && vn.core.active_gallery_tab() == GalleryTab::Music
                });
            if let Some(rem) = toast_rem {
                self.schedule_repaint_after(rem);
            }
            if music_progress_playing {
                self.schedule_repaint_after(Duration::from_millis(250));
            }
        }
        if self.patch_ui.active_job.is_some()
            || self.patch_ui.inspect_job.is_some()
            || self.save_manager_ui.is_scanning()
        {
            self.schedule_repaint_after(Duration::from_millis(50));
        }
        if self.companion.is_connected()
            || self.companion.is_connecting()
            || self.companion.has_pending_text_sync()
            || self.reports_ui.has_active_job()
            || self.audio.is_playing()
        {
            self.schedule_repaint_after(Duration::from_millis(100));
        }
    }

    fn render_library_frame(&mut self) -> Duration {
        let Some(gpu) = self.gpu.as_mut() else {
            return Duration::MAX;
        };
        gpu.free_textures(self.cover_textures.drain_pending_free());
        gpu.free_textures(self.reports_ui.textures.drain_pending_free());

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let mut pending_action: Option<LibraryAction> = None;
        let mut save_manager_action: Option<SaveManagerAction> = None;
        let mut patch_modal_action: Option<PatchModalAction> = None;
        let mut reports_action: Option<ReportsUiAction> = None;
        let companion_has_frame = self.companion.latest_frame_png().is_some();
        let active_companion_label = self.companion.active_backend_label();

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
                &self.library_save_summaries,
                &self.status_message,
                &mut self.cover_textures,
                &mut self.library_view_cache,
                |w, h, rgba| {
                    gpu_ref.upload_rgba_texture(w, h, rgba, wgpu::FilterMode::Linear, None)
                },
            );
            save_manager_action =
                render_save_manager_modal(ctx, &mut self.save_manager_ui, |w, h, rgba| {
                    gpu_ref.upload_rgba_texture(w, h, rgba, wgpu::FilterMode::Linear, None)
                });
            reports_action = render_reports_window(
                ctx,
                &mut self.reports_ui,
                None,
                companion_has_frame,
                active_companion_label,
                |w, h, rgba| {
                    gpu_ref.upload_rgba_texture(w, h, rgba, wgpu::FilterMode::Linear, None)
                },
            );
            patch_modal_action = render_patch_overlays(ctx, &mut self.patch_ui, &self.library);
        });

        let egui_repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(Duration::MAX);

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
                return Duration::from_millis(16);
            }
            Err(_) => return Duration::from_millis(16),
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

        let mut had_deferred_action = false;
        if let Some(act) = pending_action {
            had_deferred_action = true;
            self.handle_library_action(act);
        }
        if let Some(sact) = save_manager_action {
            had_deferred_action = true;
            self.handle_save_manager_action(sact);
        }
        if let Some(ReportsUiAction::CaptureCompanionIntoReport { bundle_dir }) = reports_action {
            had_deferred_action = true;
            self.capture_companion_into_report(&bundle_dir);
        }
        if let Some(pact) = patch_modal_action {
            had_deferred_action = true;
            self.handle_patch_modal_action(pact);
        }
        if had_deferred_action {
            Duration::ZERO
        } else {
            egui_repaint_delay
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
                            self.refresh_library_status_cache();
                            self.refresh_library_save_summaries();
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
                            self.refresh_library_status_cache();
                            self.refresh_library_save_summaries();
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
                    self.refresh_library_status_cache();
                    self.refresh_library_save_summaries();
                    self.save_library();
                }
            }
            LibraryAction::RefreshLibrary => {
                self.refresh_library_status_cache();
                self.refresh_active_patch_badge();
                self.refresh_library_save_summaries();
                self.status_message = format!(
                    "Refreshed {} title(s) in library.",
                    self.library.games.len()
                );
            }
            LibraryAction::OpenReports => {
                self.reports_ui.open_and_reload();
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
                            self.refresh_library_status_cache();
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
                            self.refresh_library_status_cache();
                            self.save_library();
                        }
                        Err(err) => {
                            self.status_message = format!("Failed to attach Disc 2: {err}");
                        }
                    }
                }
            }
            LibraryAction::InstallLanguagePatch(sid) => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Install Community Language Patch (.zip, .xdelta, .patch, .ppf, .bps, .ups, .ips, .json)")
                    .add_filter(
                        "Community Language Patches",
                        &[
                            "zip", "xdelta", "xdelta3", "vcdiff", "delta", "patch", "xd", "ppf",
                            "bps", "ups", "ips", "tar", "tgz", "gz", "7z", "rar", "json",
                        ],
                    )
                    .pick_file()
                {
                    self.begin_patch_install_from_path(path, Some(&sid), Some(&sid), false);
                }
            }
            LibraryAction::ToggleLanguagePatch(sid, patch_id, enabled) => {
                if let Err(err) = self
                    .library
                    .set_language_patch_enabled(&sid, &patch_id, enabled)
                {
                    self.status_message = format!("Failed to toggle patch: {err}");
                } else {
                    self.status_message = if enabled {
                        "Enabled language patch (launch to play translated)".to_string()
                    } else {
                        "Disabled language patch (launch to play original Japanese)".to_string()
                    };
                    self.refresh_library_status_cache();
                    self.refresh_active_patch_badge();
                    self.save_library();
                }
            }
            LibraryAction::ViewLanguagePatchCredits(sid, patch_id) => {
                self.open_patch_credits(&sid, &patch_id);
            }
            LibraryAction::RemoveLanguagePatch(sid, patch_id) => {
                match self.library.remove_language_patch(&sid, &patch_id, true) {
                    Ok(true) => {
                        self.status_message =
                            "Removed language patch (original disc dump untouched)".to_string();
                        self.refresh_library_status_cache();
                        self.refresh_active_patch_badge();
                        self.save_library();
                    }
                    Ok(false) => {}
                    Err(err) => {
                        self.status_message = format!("Failed to remove patch: {err}");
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
                        self.refresh_library_status_cache();
                        self.save_library();
                    }
                }
            }
            LibraryAction::RemoveOverrideDir(sid, idx) => {
                if self.library.remove_override_dir(&sid, idx).is_ok() {
                    self.status_message = "Removed override folder".to_string();
                    self.refresh_library_status_cache();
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
                        self.refresh_library_status_cache();
                        self.save_library();
                    }
                }
            }
            LibraryAction::ClearCustomFont(sid) => {
                if self.library.set_custom_font(&sid, None).is_ok() {
                    self.status_message = "Reset custom font to system default".to_string();
                    self.refresh_library_status_cache();
                    self.save_library();
                }
            }
            LibraryAction::ExportSaveBundle(sid) => {
                self.export_save_bundle_dialog(&sid, false);
            }
            LibraryAction::ImportSaveBundle(sid) => {
                self.import_save_bundle_dialog(&sid, SaveImportMode::Merge);
            }
            LibraryAction::ImportNativeSaveFolder(sid) => {
                self.import_native_folder_dialog(Some(&sid), SaveImportMode::Merge);
            }
            LibraryAction::OpenSaveManager(sid) => {
                let title = self
                    .library
                    .find_game(&sid)
                    .map(|g| g.title.clone())
                    .unwrap_or_else(|| sid.clone());
                self.save_manager_ui.open_for_series(sid, title);
            }
            LibraryAction::RemoveGame(sid) => {
                if self.library.remove_game(&sid) {
                    self.library_selected = self
                        .library
                        .games
                        .first()
                        .map(|g| g.logical_series_id.clone());
                    self.saved_series_ids.remove(&sid);
                    self.library_save_summaries.remove(&sid);
                    if self.save_manager_ui.open
                        && self.save_manager_ui.series_id.eq_ignore_ascii_case(&sid)
                    {
                        self.save_manager_ui.close();
                    }
                    self.status_message = format!("Removed {sid} from library");
                    self.refresh_library_status_cache();
                    self.refresh_active_patch_badge();
                    self.save_library();
                }
            }
        }
    }

    fn handle_save_manager_action(&mut self, action: SaveManagerAction) {
        match action {
            SaveManagerAction::RescanEmulators => {
                self.save_manager_ui
                    .set_status("Scanning emulator saves...");
                self.save_manager_ui.start_refresh_async(true);
            }
            SaveManagerAction::ExportBundle {
                series_id,
                include_settings,
            } => {
                self.export_save_bundle_dialog(&series_id, include_settings);
            }
            SaveManagerAction::ImportBundleFile { series_id, mode } => {
                self.import_save_bundle_dialog(&series_id, mode);
            }
            SaveManagerAction::ImportNativeFolder { series_id, mode } => {
                self.import_native_folder_dialog(Some(&series_id), mode);
            }
            SaveManagerAction::ImportDetectedNative {
                series_id,
                dir_path,
                mode,
            } => {
                self.import_native_save_from_path(&dir_path, Some(&series_id), mode);
            }
            SaveManagerAction::PushVaultToEmulator {
                series_id,
                platform,
                folder_name,
            } => {
                self.push_vault_to_emulator_action(&series_id, platform, &folder_name);
            }
        }
    }

    fn resolve_target_series_for_bundle(
        &self,
        manifest_series_id: &str,
        disc_ids: &[String],
    ) -> String {
        let canonical = canonical_series_save_id(manifest_series_id);
        if let Some(game) = self.library.games.iter().find(|g| {
            canonical_series_save_id(&g.logical_series_id) == canonical
                || g.discs
                    .iter()
                    .any(|d| canonical_series_save_id(&d.disc_id) == canonical)
        }) {
            return game.logical_series_id.clone();
        }
        for disc_id in disc_ids {
            let disc_canon = canonical_series_save_id(disc_id);
            if let Some(game) = self.library.games.iter().find(|g| {
                canonical_series_save_id(&g.logical_series_id) == disc_canon
                    || g.discs
                        .iter()
                        .any(|d| canonical_series_save_id(&d.disc_id) == disc_canon)
            }) {
                return game.logical_series_id.clone();
            }
        }
        canonical
    }

    fn resolve_target_series_for_native(&self, series_id: &str, disc_id: &str) -> String {
        let canonical = canonical_series_save_id(series_id);
        let disc_canon = canonical_series_save_id(disc_id);
        if let Some(game) = self.library.games.iter().find(|g| {
            let g_canon = canonical_series_save_id(&g.logical_series_id);
            g_canon == canonical
                || g_canon == disc_canon
                || g.discs.iter().any(|d| {
                    let d_canon = canonical_series_save_id(&d.disc_id);
                    d_canon == canonical || d_canon == disc_canon
                })
        }) {
            return game.logical_series_id.clone();
        }
        canonical
    }

    fn handle_dropped_save_bundle(&mut self, path: &Path) {
        let manifest = match inspect_save_bundle(path) {
            Ok(m) => m,
            Err(err) => {
                let msg = format!("Invalid save bundle {}: {err}", path.display());
                self.status_message = msg.clone();
                if self.save_manager_ui.open {
                    self.save_manager_ui.set_error(msg);
                }
                return;
            }
        };
        let target_sid =
            self.resolve_target_series_for_bundle(&manifest.series_id, &manifest.disc_ids);
        self.import_save_bundle_from_path(path, &target_sid, SaveImportMode::Merge);
    }

    fn handle_dropped_native_save_dir(&mut self, path: &Path) {
        let entry = match inspect_native_save_dir(path) {
            Ok(e) => e,
            Err(err) => {
                let msg = format!(
                    "Could not inspect native save folder {}: {err}",
                    path.display()
                );
                self.status_message = msg.clone();
                if self.save_manager_ui.open {
                    self.save_manager_ui.set_error(msg);
                }
                return;
            }
        };
        let target_sid = self.resolve_target_series_for_native(&entry.series_id, &entry.disc_id);
        self.import_native_save_from_path(path, Some(&target_sid), SaveImportMode::Merge);
    }

    fn export_save_bundle_dialog(&mut self, series_id: &str, include_settings: bool) {
        let default_name = format!("{series_id}.ogwsave.zip");
        let Some(out_path) = rfd::FileDialog::new()
            .set_title("Export OpenGuyzware Save Bundle")
            .set_file_name(&default_name)
            .add_filter("OpenGuyzware Save Bundle", &["zip"])
            .save_file()
        else {
            return;
        };
        let mgr = SaveManager::default_for_series(series_id);
        let opts = SaveBundleExportOptions {
            include_settings,
            include_native_vault: true,
        };
        match export_save_bundle(series_id, &mgr, &out_path, &opts) {
            Ok(res) => {
                let msg = format!(
                    "Exported {} file(s) ({} slot(s), {} native vault file(s)) to {}",
                    res.file_count,
                    res.slot_count,
                    res.native_file_count,
                    res.output_path.display()
                );
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(series_id)
                {
                    self.save_manager_ui.set_status(msg);
                }
                self.refresh_library_save_summaries();
            }
            Err(err) => {
                let msg = format!("Save export failed: {err}");
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(series_id)
                {
                    self.save_manager_ui.set_error(msg);
                }
            }
        }
    }

    fn import_save_bundle_dialog(&mut self, series_id: &str, mode: SaveImportMode) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import OpenGuyzware Save Bundle (.ogwsave.zip)")
            .add_filter("OpenGuyzware Save Bundle", &["zip"])
            .pick_file()
        else {
            return;
        };
        self.import_save_bundle_from_path(&path, series_id, mode);
    }

    fn import_save_bundle_from_path(&mut self, path: &Path, series_id: &str, mode: SaveImportMode) {
        let mgr = SaveManager::default_for_series(series_id);
        let opts = SaveBundleImportOptions {
            target_series_id: Some(series_id.to_string()),
            mode,
            import_settings: false,
            import_native_vault: true,
            dry_run: false,
        };
        match import_save_bundle(path, &mgr, &opts) {
            Ok(res) => {
                let backup_note = res
                    .backup_dir
                    .as_ref()
                    .map(|b| format!(" (backup: {})", b.display()))
                    .unwrap_or_default();
                let mode_label = match mode {
                    SaveImportMode::Merge => "Merged",
                    SaveImportMode::Replace => "Replaced",
                };
                let msg = format!(
                    "{mode_label} bundle for {}: {} slot(s), quicksave={}, system={}, {} native file(s){backup_note}",
                    res.series_id,
                    res.imported_slots.len(),
                    if res.imported_quicksave { "yes" } else { "no" },
                    if res.merged_system_save { "yes" } else { "no" },
                    res.imported_native_files
                );
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(&res.series_id)
                {
                    self.save_manager_ui.start_refresh_async(false);
                    self.save_manager_ui.set_status(msg);
                }
                self.refresh_library_save_summaries();
            }
            Err(err) => {
                let msg = format!("Save bundle import failed: {err}");
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(series_id)
                {
                    self.save_manager_ui.set_error(msg);
                }
            }
        }
    }

    fn import_native_folder_dialog(
        &mut self,
        target_series_id: Option<&str>,
        mode: SaveImportMode,
    ) {
        let Some(dir) = rfd::FileDialog::new()
            .set_title("Import Native Emulator Save Folder (SAVEDATA)")
            .pick_folder()
        else {
            return;
        };
        self.import_native_save_from_path(&dir, target_series_id, mode);
    }

    fn import_native_save_from_path(
        &mut self,
        dir: &Path,
        target_series_id: Option<&str>,
        mode: SaveImportMode,
    ) {
        let resolved_sid = match target_series_id {
            Some(sid) => sid.to_string(),
            None => match inspect_native_save_dir(dir) {
                Ok(entry) => {
                    self.resolve_target_series_for_native(&entry.series_id, &entry.disc_id)
                }
                Err(err) => {
                    let msg = format!("Native save import failed: {err}");
                    self.status_message = msg.clone();
                    if self.save_manager_ui.open {
                        self.save_manager_ui.set_error(msg);
                    }
                    return;
                }
            },
        };
        let mgr = SaveManager::default_for_series(&resolved_sid);
        let opts = NativeImportOptions {
            target_series_id: Some(resolved_sid.clone()),
            mode,
            dry_run: false,
        };
        match import_native_save_dir(dir, &mgr, &opts) {
            Ok(res) => {
                let backup_note = res
                    .backup_dir
                    .as_ref()
                    .map(|b| format!("; backup: {}", b.display()))
                    .unwrap_or_default();
                let mut msg = format!(
                    "Imported {} save {} for {} ({}, {}{backup_note})",
                    res.entry.platform.emulator_name(),
                    res.entry.folder_name,
                    res.series_id,
                    res.entry.encryption.label(),
                    res.entry.adapter_fidelity.label()
                );
                if !res.converted_slots.is_empty() || res.merged_system_save {
                    msg.push_str(&format!(
                        " — converted {} slot(s), system={}",
                        res.converted_slots.len(),
                        if res.merged_system_save { "yes" } else { "no" }
                    ));
                }
                if let Some(first_warn) = res.warnings.first() {
                    msg.push_str(&format!(" • Note: {first_warn}"));
                }
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(&res.series_id)
                {
                    self.save_manager_ui.start_refresh_async(false);
                    self.save_manager_ui.set_status(msg);
                }
                self.refresh_library_save_summaries();
            }
            Err(err) => {
                let msg = format!("Native save import failed: {err}");
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(&resolved_sid)
                {
                    self.save_manager_ui.set_error(msg);
                }
            }
        }
    }

    fn has_detected_emulator_savedata(platform: NativeSavePlatform) -> bool {
        match platform {
            NativeSavePlatform::Psp => detect_ppsspp_memstick_dirs()
                .into_iter()
                .map(|d| ppsspp_savedata_dir(&d))
                .any(|p| p.is_dir()),
            NativeSavePlatform::Ps3 => detect_rpcs3_data_dirs()
                .into_iter()
                .any(|d| !rpcs3_savedata_roots(&d).is_empty()),
            NativeSavePlatform::Vita => detect_vita3k_fs_roots()
                .into_iter()
                .any(|d| !vita3k_savedata_roots(&d).is_empty()),
        }
    }

    fn push_vault_to_emulator_action(
        &mut self,
        series_id: &str,
        platform: NativeSavePlatform,
        folder_name: &str,
    ) {
        let dest_override = if Self::has_detected_emulator_savedata(platform) {
            None
        } else {
            let Some(chosen) = rfd::FileDialog::new()
                .set_title(format!(
                    "Choose {} SAVEDATA Folder",
                    platform.emulator_name()
                ))
                .pick_folder()
            else {
                self.save_manager_ui
                    .set_status("Emulator push cancelled — no destination folder selected.");
                return;
            };
            Some(chosen)
        };
        let mgr = SaveManager::default_for_series(series_id);
        match push_native_save_to_emulator(
            &mgr,
            platform,
            dest_override.as_deref(),
            Some(folder_name),
            false,
        ) {
            Ok(res) => {
                let backup_note = if res.backup_dirs.is_empty() {
                    String::new()
                } else {
                    format!(" (backed up {} existing folder(s))", res.backup_dirs.len())
                };
                let msg = format!(
                    "Pushed {folder_name} to {} ({}){backup_note}",
                    res.platform.emulator_name(),
                    res.destination_root.display()
                );
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(series_id)
                {
                    self.save_manager_ui.start_refresh_async(false);
                    self.save_manager_ui.set_status(msg);
                }
                self.refresh_library_save_summaries();
            }
            Err(err) => {
                let msg = format!("Push to {} failed: {err}", platform.emulator_name());
                self.status_message = msg.clone();
                if self.save_manager_ui.open
                    && self
                        .save_manager_ui
                        .series_id
                        .eq_ignore_ascii_case(series_id)
                {
                    self.save_manager_ui.set_error(msg);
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

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        if let Some(t) = self.next_repaint_at {
            if now >= t {
                self.next_repaint_at = None;
                if let Some(gpu) = self.gpu.as_ref() {
                    gpu.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
                return;
            }
        }

        // Poll `gilrs` lightly while Playable mode sleeps on a static screen (zero GPU work
        // unless a gamepad event arrives; 33ms when connected, 250ms for hotplug detection).
        let mut wake_at = self.next_repaint_at;
        if self.mode == AppMode::Playable
            && self.vn.is_some()
            && self.gamepad.is_available()
            && !self.should_continuously_redraw()
        {
            if self.poll_gamepad_into_pending() {
                self.next_repaint_at = None;
                if let Some(gpu) = self.gpu.as_ref() {
                    gpu.window.request_redraw();
                }
                event_loop.set_control_flow(ControlFlow::Wait);
                return;
            }
            let poll_interval = if self.gamepad.has_connected_gamepad() {
                Duration::from_millis(33)
            } else {
                Duration::from_millis(250)
            };
            let poll_at = now + poll_interval;
            wake_at = Some(match wake_at {
                Some(prev) => prev.min(poll_at),
                None => poll_at,
            });
        }

        if let Some(t) = wake_at {
            event_loop.set_control_flow(ControlFlow::WaitUntil(t));
        } else {
            event_loop.set_control_flow(ControlFlow::Wait);
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        let mut needs_redraw = false;
        let mut egui_consumed = false;
        let mut egui_wants_kb = false;
        let mut egui_wants_ptr = false;

        if let Some(gpu) = self.gpu.as_mut() {
            let resp = gpu.egui_state.on_window_event(&gpu.window, &event);
            needs_redraw = resp.repaint;
            egui_consumed = resp.consumed;
            egui_wants_kb = gpu.egui_ctx.wants_keyboard_input();
            egui_wants_ptr = gpu.egui_ctx.wants_pointer_input();
        }

        match event {
            WindowEvent::CloseRequested => {
                self.tear_down_vn_session();
                self.audio.stop_all();
                event_loop.exit();
                return;
            }
            WindowEvent::HoveredFile(path) => {
                if !self.patch_ui.hovered_files.iter().any(|p| p == &path) {
                    self.patch_ui.hovered_files.push(path);
                }
                needs_redraw = true;
            }
            WindowEvent::HoveredFileCancelled => {
                self.patch_ui.hovered_files.clear();
                needs_redraw = true;
            }
            WindowEvent::DroppedFile(path) => {
                self.patch_ui.hovered_files.clear();
                self.handle_dropped_path(path);
                needs_redraw = true;
            }
            WindowEvent::ModifiersChanged(new_mods) => {
                self.modifiers = new_mods.state();
            }
            WindowEvent::Resized(new_size) => {
                if let Some(gpu) = self.gpu.as_mut() {
                    gpu.resize(new_size.width, new_size.height);
                }
                needs_redraw = true;
            }
            WindowEvent::Focused(_) | WindowEvent::ScaleFactorChanged { .. } => {
                needs_redraw = true;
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
                                needs_redraw = true;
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
                                needs_redraw = true;
                            }
                        } else if !egui_wants_ptr {
                            vn.handle_cursor_moved(self.cursor_physical.0, self.cursor_physical.1);
                            needs_redraw = true;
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
                                        let was_in_game =
                                            vn.core.overlay_mode == PlayerOverlayMode::InGame;
                                        let companion_syncing = was_in_game
                                            && self.companion.is_connected()
                                            && self.companion.config.sync_enabled;
                                        let before =
                                            companion_syncing.then(|| sync_dialogue_snapshot(vn));
                                        vn.handle_left_click(
                                            self.cursor_physical.0,
                                            self.cursor_physical.1,
                                            &mut self.audio,
                                        );
                                        if let Some(before) = before {
                                            let after = sync_dialogue_snapshot(vn);
                                            self.companion.on_synced_advance(before, after, false);
                                        }
                                        needs_redraw = true;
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
                                    let prev_mode = vn.core.overlay_mode;
                                    vn.handle_left_click(px, py, &mut self.audio);
                                    if prev_mode == PlayerOverlayMode::Flowchart
                                        && vn.core.overlay_mode == PlayerOverlayMode::InGame
                                    {
                                        self.companion.clear_pending_text_sync();
                                        let disc_id = vn.core.runtime.host().disc_id().to_string();
                                        let sid = vn.core.runtime.vm().state().script_id;
                                        let script_stem = vn
                                            .core
                                            .runtime
                                            .host()
                                            .resolved_scripts()
                                            .get(sid)
                                            .map(|r| r.stem.clone())
                                            .unwrap_or_default();
                                        let source_path =
                                            vn.core.runtime.host().vfs().umd().source_path();
                                        self.companion.teleport_for_script(
                                            &disc_id,
                                            &script_stem,
                                            Some(source_path),
                                        );
                                    }
                                    needs_redraw = true;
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
                                        needs_redraw = true;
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
                                self.companion
                                    .mirror_player_action(PlayerAction::CancelOrHideUi);
                                needs_redraw = true;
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
                                    self.companion
                                        .mirror_player_action(PlayerAction::CancelOrHideUi);
                                    needs_redraw = true;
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
                            needs_redraw = true;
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
                        needs_redraw = true;
                    } else if self.patch_ui.has_blocking_modal() {
                        if code == KeyCode::Escape
                            && self.patch_ui.active_job.is_none()
                            && self.patch_ui.inspect_job.is_none()
                        {
                            self.patch_ui.pending_picker = None;
                            self.patch_ui.credits_modal = None;
                            self.patch_ui.notice_modal = None;
                            needs_redraw = true;
                        }
                    } else if self.mode == AppMode::Library && self.save_manager_ui.open {
                        if code == KeyCode::Escape && !key_ev.repeat {
                            self.save_manager_ui.close();
                            needs_redraw = true;
                        }
                    } else if self.mode == AppMode::Library && !egui_wants_kb {
                        self.handle_library_key(code);
                        needs_redraw = true;
                    } else if self.mode == AppMode::Explorer
                        && code == KeyCode::F1
                        && !egui_wants_kb
                    {
                        self.switch_mode(AppMode::Playable);
                        needs_redraw = true;
                    } else if self.mode == AppMode::Playable {
                        let panel_toggle_key =
                            self.modifiers.shift_key() && matches!(code, KeyCode::F8 | KeyCode::F9);
                        let diagnostic_key =
                            matches!(code, KeyCode::F10 | KeyCode::F11) || panel_toggle_key;
                        let modal_open = self.reports_ui.open
                            || self.vn.as_ref().is_some_and(|vn| vn.human_flag_modal.open);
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
                                needs_redraw = true;
                            }
                        } else if (diagnostic_key && !key_ev.repeat)
                            || (!diagnostic_key && !egui_wants_kb && !modal_open)
                        {
                            self.handle_playable_key(code);
                            needs_redraw = true;
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                return;
            }
            _ => {}
        }

        if needs_redraw {
            if let Some(gpu) = self.gpu.as_ref() {
                gpu.window.request_redraw();
            }
        }
    }
}
