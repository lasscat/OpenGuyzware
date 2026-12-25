mod audio_player;
mod diagnostics;
mod gamepad;
mod library_ui;
mod model;
mod pmf_player;
mod vn_player;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use clap::Parser;
use egui::{Color32, RichText, TextureId, Vec2};
use ogw_engine::{
    GameLibrary, PlayerAction, PlayerOverlayMode, RuntimeBlock, SaveManager, SAVE_SLOT_COUNT,
};
use ogw_gfx::{
    compose_phyre_scene_commands, BlendMode, CameraTransform, DrawCommand, MeshCommand,
    MeshTransform, PhyreAnimationSet, PhyreMesh, PhyreRenderOptions, PhyreScenePart,
    SceneCompositor, TextureRef, ViewportRect,
};
use ogw_live2d::{BlendMode as Live2dBlendMode, Live2dModelInstance};
use ogw_motionportrait::{AimScene, Fgeo2Geometry, MotionPortraitInstance, MotionPortraitSource};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, ModifiersState, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

use crate::audio_player::AudioPlayer;
use crate::gamepad::GamepadController;
use crate::library_ui::{
    filter_and_sort_games, move_library_selection, render_library_ui, truncate_with_ellipsis,
    LibraryAction, LibraryCoverTextures, LibraryPlatformFilter, LibrarySortOrder,
};
use crate::model::{
    auto_frame_phyre_camera, filter_seekmap_entries, is_previewable_asset_name,
    resolve_phyre_submesh_texture_key, AssetCatalog, DecodedLayer,
};
use crate::vn_player::VnSession;

#[derive(Parser)]
#[command(
    name = "ogw-desktop",
    version,
    about = "OpenGuyzware cross-platform wgpu + winit Visual Novel player, Game Library launcher, & UMD asset explorer"
)]
struct Args {
    /// Optional path to a PSP UMD .iso file or extracted UMD directory (omit to open the native Game Library Launcher)
    path: Option<PathBuf>,

    /// Optional path to Disc 2 .iso or extracted UMD directory for seamless multi-disc switching
    #[arg(long = "disc2")]
    disc2: Option<PathBuf>,

    /// Launch directly in playable Visual Novel mode instead of Asset Explorer
    #[arg(long)]
    play: bool,

    /// Optional starting script stem, filename, or numeric script_id for playable mode (e.g. 1, AKYO_0000A, _0000ESS1)
    #[arg(long)]
    script: Option<String>,

    /// Optional local directory for JSON save-state slots & shared system.json (defaults to platform user data dir)
    #[arg(long = "save-dir")]
    save_dir: Option<PathBuf>,

    /// Optional loose-file mod/translation override directory (can be passed multiple times)
    #[arg(long = "override-dir")]
    override_dirs: Vec<PathBuf>,

    /// Optional custom .ttf / .otf / .ttc font file for HiDPI dialogue & UI rendering
    #[arg(long = "font")]
    font: Option<PathBuf>,

    /// Enable seekmap CRC-32/MPEG-2 verification on archive reads
    #[arg(long)]
    verify_crc: bool,

    #[command(flatten)]
    diagnostics: diagnostics::DiagnosticArgs,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AppMode {
    Library,
    Explorer,
    Playable,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SidebarTab {
    Seekmap,
    Live2d,
    MotionPortrait,
    Audio,
    FirstDat,
    Pmf,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MpSidebarSubtab {
    Mp25d,
    Rig3d,
    Fmot,
    Aim,
    Fgeo2,
    Fmdl,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MpPreviewKind {
    Mp25d {
        bundle_idx: usize,
        preset_count: usize,
    },
    Rig3d {
        char_idx: usize,
        face_idx: usize,
        face_count: usize,
        hand_idx: usize,
        hand_count: usize,
    },
    StandaloneFmdl {
        fmdl_idx: usize,
    },
}

struct MotionPortraitPreviewState {
    label: String,
    kind: MpPreviewKind,
    instance: MotionPortraitInstance,
    playing_fmot: Option<String>,
    fmot_looping: bool,
    active_aim: Option<(String, Arc<AimScene>)>,
    inspected_fgeo2: Option<(String, Arc<Fgeo2Geometry>)>,
    head_pitch: f32,
    head_yaw: f32,
    head_roll: f32,
    gaze_x: f32,
    gaze_y: f32,
    auto_blink: bool,
    manual_blink: bool,
    blink_slider: f32,
    mouth_slider: f32,
    sync_mouth_to_audio: bool,
    preset_id: usize,
    orbit_yaw: f32,
    orbit_pitch: f32,
    cam_distance: f32,
    zoom: f32,
    emotion_row: usize,
    last_tick: Instant,
    last_mesh_count: usize,
    last_tri_count: usize,
    desired_px: (u32, u32),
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

const PHYRE_WHITE_TEXTURE_KEY: &str = "__ogw_phyre_white__";

struct PhyreMeshPreviewState {
    source_path: String,
    from_override: bool,
    mesh: Arc<PhyreMesh>,
    texture_keys: Vec<String>,
    orbit_yaw_deg: f32,
    orbit_pitch_deg: f32,
    zoom: f32,
    desired_px: (u32, u32),
    last_cmd_count: usize,
}

struct PhyreAnimPreviewState {
    source_path: String,
    from_override: bool,
    anim: PhyreAnimationSet,
    clip_filter: String,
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
    mp_compositor: SceneCompositor,
    mp_target: Option<OffscreenTarget>,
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
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                | (caps.usages & wgpu::TextureUsages::COPY_SRC),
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

    fn ensure_mp_target(&mut self, width: u32, height: u32) -> TextureId {
        let w = width.clamp(64, 2048);
        let h = height.clamp(64, 2048);
        let needs_recreate = self
            .mp_target
            .as_ref()
            .is_none_or(|t| t.width != w || t.height != h);
        if needs_recreate {
            if let Some(old) = self.mp_target.take() {
                self.egui_renderer.free_texture(&old.egui_id);
            }
            let texture = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("ogw-mp-explorer-rt"),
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
            self.mp_target = Some(OffscreenTarget {
                _texture: texture,
                view,
                egui_id,
                width: w,
                height: h,
            });
        }
        self.mp_target.as_ref().unwrap().egui_id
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

const FLOWCHART_DRAG_THRESHOLD_PX: f32 = 6.0;

/// Distinguishes short clicks (node selection/jump) from left-drag panning on the Flowchart overlay.
#[derive(Debug, Default, Clone, Copy)]
struct FlowchartDragTracker {
    active: bool,
    dragging: bool,
    start_px: (f32, f32),
    last_px: (f32, f32),
}

impl FlowchartDragTracker {
    fn begin(&mut self, px: f32, py: f32) {
        self.active = true;
        self.dragging = false;
        self.start_px = (px, py);
        self.last_px = (px, py);
    }

    /// Updates drag position and returns `(dx_virtual, dy_virtual)` for `pan_flowchart`
    /// once pointer displacement exceeds [`FLOWCHART_DRAG_THRESHOLD_PX`].
    fn move_to(&mut self, px: f32, py: f32, viewport_scale: f32) -> Option<(f32, f32)> {
        if !self.active {
            return None;
        }
        if !self.dragging {
            let total_dx = px - self.start_px.0;
            let total_dy = py - self.start_px.1;
            if total_dx.hypot(total_dy) < FLOWCHART_DRAG_THRESHOLD_PX {
                return None;
            }
            self.dragging = true;
        }
        let dx = px - self.last_px.0;
        let dy = py - self.last_px.1;
        self.last_px = (px, py);
        let scale = viewport_scale.max(0.01);
        Some((-dx / scale, -dy / scale))
    }

    /// Finishes the pointer gesture. Returns `Some((px, py))` if it was a short click,
    /// or `None` if it was consumed as a drag pan or no gesture was active.
    fn end(&mut self, px: f32, py: f32) -> Option<(f32, f32)> {
        if !self.active {
            return None;
        }
        let was_dragging = self.dragging;
        self.cancel();
        if was_dragging {
            None
        } else {
            Some((px, py))
        }
    }

    fn cancel(&mut self) {
        self.active = false;
        self.dragging = false;
    }

    fn is_active(&self) -> bool {
        self.active
    }
}

/// Accumulates fractional trackpad/wheel scroll deltas into crisp integer line steps.
#[derive(Debug, Default, Clone, Copy)]
struct WheelAccumulator {
    pending: f32,
}

impl WheelAccumulator {
    fn accumulate(&mut self, delta_lines: f32) -> i32 {
        if delta_lines.abs() < f32::EPSILON {
            return 0;
        }
        // Reset residual when scroll direction reverses for snappy response.
        if (self.pending > 0.0 && delta_lines < 0.0) || (self.pending < 0.0 && delta_lines > 0.0) {
            self.pending = 0.0;
        }
        self.pending += delta_lines;
        let steps = self.pending.trunc() as i32;
        self.pending -= steps as f32;
        steps
    }
}

fn set_window_fullscreen(window: &Window, fullscreen: bool) {
    let target = if fullscreen {
        Some(Fullscreen::Borderless(None))
    } else {
        None
    };
    if window.fullscreen().is_some() != fullscreen {
        window.set_fullscreen(target);
    }
}

struct DesktopApp {
    umd_path: Option<PathBuf>,
    disc2_path: Option<PathBuf>,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    initial_script: Option<String>,
    save_dir: Option<PathBuf>,
    custom_font: Option<PathBuf>,
    diagnostics: diagnostics::DiagnosticArgs,

    mode: AppMode,
    library: GameLibrary,
    library_path: PathBuf,
    cover_cache_dir: PathBuf,
    library_selected: Option<String>,
    library_filter: String,
    library_platform_filter: LibraryPlatformFilter,
    library_sort_order: LibrarySortOrder,
    library_grid_cols: usize,
    saved_series_ids: HashSet<String>,
    cover_textures: LibraryCoverTextures,

    catalog: Option<AssetCatalog>,
    vn: Option<VnSession>,
    audio: AudioPlayer,
    gamepad: GamepadController,
    last_gamepad_poll: Instant,
    gpu: Option<GpuState>,

    // Playable UI & window coordination state
    flowchart_search_buf: String,
    flowchart_drag: FlowchartDragTracker,
    wheel_accum: WheelAccumulator,
    modifiers: ModifiersState,
    last_vn_fullscreen_setting: Option<bool>,
    vn_hud_height_logical: f32,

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
    phyre_mesh_preview: Option<PhyreMeshPreviewState>,
    phyre_anim_preview: Option<PhyreAnimPreviewState>,
    live2d_preview: Option<Live2dPreviewState>,
    mp_preview: Option<MotionPortraitPreviewState>,
    mp_subtab: MpSidebarSubtab,
    mp_filter: String,
    status_message: String,

    // Pointer tracking in physical pixels
    cursor_physical: (f32, f32),
}

impl DesktopApp {
    fn new(args: Args, catalog: Option<AssetCatalog>, vn: Option<VnSession>) -> Self {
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
            tab: SidebarTab::Seekmap,
            search_query: String::new(),
            gim_only: true,
            selected_bank: 0,
            audio_search: String::new(),
            zoom_scale: 2.0,
            fit_to_window: true,
            nearest_filter: false,
            preview: None,
            phyre_mesh_preview: None,
            phyre_anim_preview: None,
            live2d_preview: None,
            mp_preview: None,
            mp_subtab: MpSidebarSubtab::Mp25d,
            mp_filter: String::new(),
            status_message: status,
            cursor_physical: (0.0, 0.0),
        };
        app.refresh_saved_series_ids();
        app
    }

    fn refresh_saved_series_ids(&mut self) {
        self.saved_series_ids.clear();
        for game in &self.library.games {
            let mgr = SaveManager::default_for_series(&game.logical_series_id);
            if mgr.has_any_save(SAVE_SLOT_COUNT) {
                self.saved_series_ids.insert(game.logical_series_id.clone());
            }
        }
    }

    fn sync_window_fullscreen_from_vn(&mut self) {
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

    fn toggle_fullscreen(&mut self) {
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

    fn handle_library_key(&mut self, code: KeyCode) {
        let visible_ids: Vec<String> = filter_and_sort_games(
            &self.library.games,
            &self.library_filter,
            self.library_platform_filter,
            self.library_sort_order,
        )
        .into_iter()
        .map(|g| g.logical_series_id.clone())
        .collect();
        let cols = self.library_grid_cols.max(1) as isize;
        match code {
            KeyCode::ArrowLeft => {
                if let Some(next) =
                    move_library_selection(&visible_ids, self.library_selected.as_deref(), -1)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowRight => {
                if let Some(next) =
                    move_library_selection(&visible_ids, self.library_selected.as_deref(), 1)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowUp => {
                if let Some(next) =
                    move_library_selection(&visible_ids, self.library_selected.as_deref(), -cols)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::ArrowDown => {
                if let Some(next) =
                    move_library_selection(&visible_ids, self.library_selected.as_deref(), cols)
                {
                    self.library_selected = Some(next);
                }
            }
            KeyCode::Enter => {
                if let Some(sel) = self.library_selected.clone() {
                    if self
                        .library
                        .find_game(&sel)
                        .is_some_and(ogw_engine::GameLibraryEntry::has_available_disc)
                    {
                        self.launch_from_library(&sel, AppMode::Playable);
                    }
                }
            }
            _ => {}
        }
    }

    fn save_library(&mut self) {
        if let Err(err) = self.library.save(&self.library_path) {
            self.status_message = format!("Failed to save library.json: {err}");
        }
    }

    fn update_window_title(&self) {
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

    fn ensure_catalog(&mut self) -> bool {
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

    fn ensure_vn_session(&mut self) -> bool {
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

    fn launch_from_library(&mut self, series_id: &str, target_mode: AppMode) {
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
        self.preview = None;
        self.live2d_preview = None;
        self.mp_preview = None;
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

    fn switch_mode(&mut self, target: AppMode) {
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

    fn render_playable_frame(&mut self) {
        if !self.ensure_vn_session() {
            self.mode = AppMode::Library;
            self.update_window_title();
            return;
        }

        // Check if the user selected "Game Library" on the native Title Screen
        if self
            .vn
            .as_mut()
            .is_some_and(|v| v.core.take_return_to_library_request())
        {
            self.switch_mode(AppMode::Library);
            return;
        }

        // Keep window fullscreen synchronized with persisted `settings.fullscreen` (including in-game Settings toggles)
        self.sync_window_fullscreen_from_vn();

        // Poll standard gamepad input (buttons, left-stick nav, right-stick overlay scroll)
        let gp_now = Instant::now();
        let gp_dt = gp_now
            .duration_since(self.last_gamepad_poll)
            .as_secs_f32()
            .min(0.1);
        self.last_gamepad_poll = gp_now;
        let gp_input = self.gamepad.poll_inputs(gp_dt);
        if !gp_input.actions.is_empty() || gp_input.scroll_lines != 0 {
            if let Some(ref mut vn) = self.vn {
                for act in gp_input.actions {
                    vn.handle_action(act, &mut self.audio);
                }
                if gp_input.scroll_lines != 0 {
                    vn.handle_mouse_wheel(gp_input.scroll_lines, &mut self.audio);
                }
            }
        }
        self.sync_window_fullscreen_from_vn();

        let Some(gpu) = self.gpu.as_mut() else {
            return;
        };

        if let Some(ref mut vn) = self.vn {
            if let Err(err) = vn.tick(
                &mut self.audio,
                &gpu.device,
                &gpu.queue,
                &mut gpu.compositor,
            ) {
                self.status_message = format!("VN runtime error: {err}");
            }
        }

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let ppp = gpu.window.scale_factor() as f32;
        let is_fullscreen = gpu.window.fullscreen().is_some();

        let mut switch_to_library = false;
        let mut switch_to_explorer = false;
        let mut req_quick_save = false;
        let mut req_quick_load = false;
        let mut req_open_save_slots = false;
        let mut req_open_load_slots = false;
        let mut req_toggle_movie_pause = false;
        let mut req_toggle_fullscreen = false;
        let mut req_jump_script: Option<usize> = None;
        let mut req_switch_disc = false;
        let mut req_overlay_action: Option<PlayerAction> = None;

        let ui_hidden = self.vn.as_ref().is_some_and(|v| {
            v.core.overlay_mode == PlayerOverlayMode::InGame && v.core.runtime.ui_hidden
        });
        let mut measured_hud_h = if ui_hidden {
            0.0
        } else {
            self.vn_hud_height_logical.max(28.0)
        };

        let full_output = ctx.run(raw_input, |ctx| {
            let Some(ref mut vn) = self.vn else {
                return;
            };
            vn.show_diagnostic_toast(ctx);
            if vn.core.overlay_mode == PlayerOverlayMode::InGame && vn.core.runtime.ui_hidden {
                return;
            }

            if vn.core.overlay_mode == PlayerOverlayMode::Flowchart
                && self.flowchart_search_buf != vn.core.flowchart_search_query
                && !ctx.wants_keyboard_input()
            {
                self.flowchart_search_buf = vn.core.flowchart_search_query.clone();
            }

            let panel_resp = egui::TopBottomPanel::top("vn_hud_bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let mode = vn.core.overlay_mode;

                    // Primary playback & overlay controls
                    if ui
                        .selectable_label(vn.core.runtime.auto_mode, "Auto")
                        .on_hover_text("Toggle Auto-Advance (A)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_auto();
                    }
                    if ui
                        .selectable_label(vn.core.runtime.skip_read_mode, "Skip")
                        .on_hover_text("Toggle Skip-Read (S / Tab)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_skip_read();
                    }
                    if ui
                        .selectable_label(vn.core.runtime.backlog_open, "Log")
                        .on_hover_text("Toggle Backlog (B / L)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_backlog();
                    }
                    let save_open = mode == PlayerOverlayMode::SaveSlot;
                    let load_open = mode == PlayerOverlayMode::LoadSlot;
                    if ui
                        .selectable_label(save_open, "Save")
                        .on_hover_text("Open Save Slots (F6) • Quick Save (F5)")
                        .clicked()
                    {
                        req_open_save_slots = true;
                    }
                    if ui
                        .selectable_label(load_open, "Load")
                        .on_hover_text("Open Load Slots • Quick Load (F9)")
                        .clicked()
                    {
                        req_open_load_slots = true;
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Flowchart, "Flow")
                        .on_hover_text("Open Route Flowchart (F)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenFlowchart);
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Gallery, "Gallery")
                        .on_hover_text("Open CG / Music / Movie Gallery (G)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenGallery);
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Settings, "Settings")
                        .on_hover_text("Open Settings (O / F7)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenSettings);
                    }
                    if ui
                        .button("Hide")
                        .on_hover_text("Hide HUD & dialogue window (H)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_ui_hidden();
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::TitleMenu, "Title")
                        .on_hover_text("Open Title Menu (F4)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenTitleMenu);
                    }
                    if ui
                        .selectable_label(is_fullscreen, "Full")
                        .on_hover_text("Toggle Fullscreen (Alt+Enter / F12)")
                        .clicked()
                    {
                        req_toggle_fullscreen = true;
                    }

                    ui.separator();

                    // Live Flowchart search input when Flowchart overlay is active
                    if mode == PlayerOverlayMode::Flowchart {
                        ui.label(RichText::new("Search:").size(11.5).weak());
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.flowchart_search_buf)
                                .desired_width(135.0)
                                .hint_text("Node / script..."),
                        );
                        if resp.changed() {
                            vn.core.set_flowchart_search(&self.flowchart_search_buf);
                        }
                        if (!self.flowchart_search_buf.is_empty()
                            || !vn.core.flowchart_search_query.is_empty())
                            && ui
                                .small_button("×")
                                .on_hover_text("Clear flowchart search")
                                .clicked()
                        {
                            self.flowchart_search_buf.clear();
                            vn.core.clear_flowchart_search();
                        }
                        if !vn.core.flowchart_search_query.is_empty() {
                            let matches = vn.core.matching_flowchart_indices().len();
                            ui.label(
                                RichText::new(format!("{matches} match"))
                                    .size(11.0)
                                    .color(Color32::from_rgb(135, 225, 195)),
                            );
                        }
                        ui.separator();
                    }

                    // Secondary quick utilities
                    if ui
                        .button("Q.Save")
                        .on_hover_text("Quick Save (F5)")
                        .clicked()
                    {
                        req_quick_save = true;
                    }
                    if ui
                        .button("Q.Load")
                        .on_hover_text("Quick Load (F9)")
                        .clicked()
                    {
                        req_quick_load = true;
                    }
                    if !vn.core.runtime.state().inventory.is_empty()
                        && ui
                            .selectable_label(vn.core.inventory_open, "Items")
                            .on_hover_text("Toggle Inventory (I)")
                            .clicked()
                    {
                        vn.core.inventory_open = !vn.core.inventory_open;
                    }
                    if vn.core.runtime.can_switch_disc() {
                        let dnum = vn.core.runtime.active_disc_index() + 1;
                        let total = vn.core.runtime.disc_count();
                        if ui
                            .button(format!("D{dnum}/{total}"))
                            .on_hover_text("Hot-swap Disc 1 ↔ Disc 2 (F8)")
                            .clicked()
                        {
                            req_switch_disc = true;
                        }
                    }
                    if ui
                        .selectable_label(vn.chapter_picker_open, "Chapters")
                        .on_hover_text("Chapter / Script Jump (F3)")
                        .clicked()
                    {
                        vn.chapter_picker_open = !vn.chapter_picker_open;
                    }
                    if ui
                        .button("Explorer")
                        .on_hover_text("Switch to Asset Explorer (F1)")
                        .clicked()
                    {
                        switch_to_explorer = true;
                    }
                    if ui
                        .button("Lib")
                        .on_hover_text("Return to Game Library")
                        .clicked()
                    {
                        switch_to_library = true;
                    }
                    if vn.pmf_player.is_decoding_live() {
                        let progress_txt = vn
                            .pmf_player
                            .playback_progress(&self.audio)
                            .map(|(e, d)| format!(" {e:.0}/{d:.0}s"))
                            .unwrap_or_default();
                        let mlbl = if vn.pmf_player.is_paused() {
                            format!("▶ Movie{progress_txt}")
                        } else {
                            format!("⏸ Movie{progress_txt}")
                        };
                        if ui
                            .button(mlbl)
                            .on_hover_text("Pause / Resume Cutscene (P)")
                            .clicked()
                        {
                            req_toggle_movie_pause = true;
                        }
                    }

                    // Concise chapter & BGM pills
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(ref bgm) = vn.core.runtime.state().active_bgm_label[0] {
                            let bgm_short = truncate_with_ellipsis(bgm, 20);
                            ui.colored_label(
                                Color32::from_rgb(135, 210, 255),
                                format!("♪ {bgm_short}"),
                            )
                            .on_hover_text(bgm);
                        }
                        if let Some(ref ch) = vn.core.runtime.state().chapter_title {
                            let ch_short = truncate_with_ellipsis(ch, 24);
                            ui.label(RichText::new(ch_short).weak().size(11.5))
                                .on_hover_text(ch);
                        } else {
                            let sid = vn.core.runtime.vm().state().script_id;
                            let sname = vn
                                .core
                                .runtime
                                .host()
                                .resolved_scripts()
                                .get(sid)
                                .map(|r| r.stem.as_str())
                                .unwrap_or("?");
                            let pill = truncate_with_ellipsis(&format!("#{sid} {sname}"), 22);
                            ui.label(RichText::new(pill).weak().size(11.5));
                        }
                    });
                });
            });
            measured_hud_h = panel_resp.response.rect.height();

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
                            for entry in vn.core.runtime.host().resolved_scripts() {
                                if !q.is_empty()
                                    && !entry.stem.to_ascii_lowercase().contains(&q)
                                    && !entry.script_id.to_string().contains(&q)
                                {
                                    continue;
                                }
                                let active =
                                    vn.core.runtime.vm().state().script_id == entry.script_id;
                                let label = format!("[{:03}] {}", entry.script_id, entry.stem);
                                if ui.selectable_label(active, label).clicked() {
                                    req_jump_script = Some(entry.script_id);
                                }
                            }
                        });
                    });
                vn.chapter_picker_open = open;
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

        // Consume F11 only after acquiring a valid frame, so resize/loss can retry.
        let dump = self
            .vn
            .as_mut()
            .is_some_and(|vn| vn.core.take_diagnostic_dump_request());
        let offscreen = if dump {
            diagnostics::capture_target(&gpu.device, &output_frame.texture)
        } else {
            None
        };
        let view = offscreen
            .as_ref()
            .unwrap_or(&output_frame.texture)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-desktop-vn-encoder"),
            });

        if !ui_hidden {
            self.vn_hud_height_logical = measured_hud_h;
        }
        let top_bar_logical_h = if ui_hidden { 0.0 } else { measured_hud_h };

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
                &self.audio,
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

        let readback = dump.then(|| {
            diagnostics::Readback::record(
                &gpu.device,
                &mut encoder,
                &output_frame.texture,
                offscreen.as_ref(),
            )
        });
        gpu.queue.submit(Some(encoder.finish()));
        output_frame.present();

        if let (Some(vn), Some(readback)) = (&mut self.vn, readback) {
            let dir = self.library_path.with_file_name("diagnostics");
            vn.dump_diagnostics(&dir, readback.png(&gpu.device));
        }

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        // Process deferred VN actions
        if switch_to_library {
            self.switch_mode(AppMode::Library);
            return;
        }
        if switch_to_explorer {
            self.switch_mode(AppMode::Explorer);
            return;
        }
        if req_toggle_fullscreen {
            self.toggle_fullscreen();
        }
        if let Some(ref mut vn) = self.vn {
            if req_quick_save {
                if let Some(ref gpu) = self.gpu {
                    if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                        vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                    }
                }
                vn.quick_save();
            }
            if req_quick_load {
                vn.quick_load(&mut self.audio);
            }
            if req_open_save_slots {
                if vn.core.overlay_mode == PlayerOverlayMode::SaveSlot {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    if let Some(ref gpu) = self.gpu {
                        if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                            vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                        }
                    }
                    vn.core.open_save_slot_overlay(PlayerOverlayMode::InGame);
                }
            }
            if req_open_load_slots {
                if vn.core.overlay_mode == PlayerOverlayMode::LoadSlot {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    vn.core.open_load_slot_overlay(PlayerOverlayMode::InGame);
                }
            }
            if req_toggle_movie_pause {
                vn.toggle_movie_pause(&self.audio);
            }
            if let Some(sid) = req_jump_script {
                vn.stop_movie(&mut self.audio);
                self.audio.stop_vn_all();
                match vn.core.runtime.start_script_id(sid) {
                    Ok(()) => {
                        vn.core.overlay_mode = PlayerOverlayMode::InGame;
                        vn.chapter_picker_open = false;
                        vn.notify(format!("Jumped to script #{sid}"));
                    }
                    Err(err) => vn.notify(format!("Jump failed: {err}")),
                }
            }
            if req_switch_disc {
                vn.switch_next_disc(&mut self.audio);
            }
            if let Some(act) = req_overlay_action {
                vn.stop_movie(&mut self.audio);
                vn.handle_action(act, &mut self.audio);
            }
            if vn.core.take_return_to_library_request() {
                self.switch_mode(AppMode::Library);
            }
        }
    }

    fn render_explorer_frame(&mut self) {
        if !self.ensure_catalog() {
            self.mode = AppMode::Library;
            self.update_window_title();
            return;
        }
        let Some(mut catalog) = self.catalog.take() else {
            return;
        };
        let Some(gpu) = self.gpu.as_mut() else {
            self.catalog = Some(catalog);
            return;
        };

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();

        let mut switch_to_library = false;
        let mut switch_to_playable = false;
        let mut pending_seekmap_gim: Option<ogw_vfs::SeekmapEntry> = None;
        let mut pending_resident_gim: Option<model::ResidentAsset> = None;
        let mut pending_resident_audio: Option<model::ResidentAsset> = None;
        let mut pending_bank_track: Option<(usize, usize)> = None;
        let mut pending_live2d_model: Option<usize> = None;
        let mut pending_live2d_motion: Option<usize> = None;
        let mut pending_mp_bundle: Option<usize> = None;
        let mut pending_rig_char: Option<(usize, usize, usize)> = None;
        let mut pending_standalone_fmdl: Option<usize> = None;
        let mut pending_fmot: Option<usize> = None;
        let mut pending_aim: Option<usize> = None;
        let mut pending_fgeo2: Option<usize> = None;
        let mut layer_changed = false;
        let mut filter_changed = false;

        // Tick active Live2D / MotionPortrait previewers and prepare offscreen HiDPI texture IDs before egui layout.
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
        let phyre_tex_id = if self.tab == SidebarTab::Seekmap {
            if let Some(ref pmesh) = self.phyre_mesh_preview {
                let (rw, rh) = pmesh.desired_px;
                Some(gpu.ensure_mp_target(rw, rh))
            } else {
                None
            }
        } else {
            None
        };
        let audio_rms = self.audio.current_rms();
        let mp_tex_id = if self.tab == SidebarTab::MotionPortrait {
            if let Some(ref mut mp) = self.mp_preview {
                let now = Instant::now();
                let dt = now.duration_since(mp.last_tick).as_secs_f32().min(0.1);
                mp.last_tick = now;

                mp.instance
                    .set_head_pose(mp.head_pitch, mp.head_yaw, mp.head_roll, 0);
                mp.instance
                    .set_gaze_target(mp.gaze_x, mp.gaze_y, mp.gaze_x, mp.gaze_y, 0);
                mp.instance.auto_blink = mp.auto_blink;
                mp.instance.set_manual_blink(if mp.manual_blink {
                    Some(mp.blink_slider)
                } else {
                    None
                });
                let mouth = if mp.sync_mouth_to_audio && self.audio.is_playing() {
                    (audio_rms * 3.0).clamp(0.0, 1.0)
                } else {
                    mp.mouth_slider
                };
                mp.instance.set_mouth_open(mouth);
                mp.instance.set_preset(mp.preset_id);
                mp.instance.camera.orbit_yaw_deg = mp.orbit_yaw;
                mp.instance.camera.orbit_pitch_deg = mp.orbit_pitch;
                mp.instance.camera.distance = mp.cam_distance;

                let z = mp.zoom.clamp(0.4, 3.0);
                match mp.kind {
                    MpPreviewKind::Mp25d { .. } => {
                        let s = 264.0 * z;
                        mp.instance
                            .set_viewport(240.0 - s * 0.5, 136.0 - s * 0.5, s, s);
                    }
                    MpPreviewKind::Rig3d { .. } | MpPreviewKind::StandaloneFmdl { .. } => {
                        let w = 440.0 * z;
                        let h = 268.0 * z;
                        mp.instance
                            .set_viewport(240.0 - w * 0.5, 136.0 - h * 0.5, w, h);
                    }
                }
                mp.instance.update(dt);

                let (rw, rh) = mp.desired_px;
                Some(gpu.ensure_mp_target(rw, rh))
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
                        .button("Library")
                        .on_hover_text("Return to Game Library Launcher")
                        .clicked()
                    {
                        switch_to_library = true;
                    }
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
                            catalog.disc_title, catalog.disc_id
                        ))
                        .strong(),
                    );
                    ui.separator();
                    let f = catalog.vfs.features();
                    ui.label(format!(
                        "{:?} | {:?} | {:?}",
                        f.generation, f.audio_middleware, f.portrait_backend
                    ));
                    ui.separator();
                    let mut crc = catalog.vfs.verify_crc();
                    if ui.checkbox(&mut crc, "Verify CRC32").changed() {
                        catalog.vfs.set_verify_crc(crc);
                    }
                    if !catalog.vfs.override_dirs().is_empty() {
                        ui.separator();
                        ui.colored_label(
                            Color32::from_rgb(120, 220, 140),
                            format!("Overrides: {}", catalog.vfs.override_dirs().len()),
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
                    ui.horizontal_wrapped(|ui| {
                        ui.selectable_value(&mut self.tab, SidebarTab::Seekmap, "Seekmap");
                        if !catalog.live2d_models.is_empty() {
                            ui.selectable_value(
                                &mut self.tab,
                                SidebarTab::Live2d,
                                format!("Live2D ({})", catalog.live2d_models.len()),
                            );
                        }
                        if catalog.has_motionportrait_assets() {
                            ui.selectable_value(
                                &mut self.tab,
                                SidebarTab::MotionPortrait,
                                "MP / 3D Rig",
                            );
                        }
                        ui.selectable_value(&mut self.tab, SidebarTab::Audio, "Audio");
                        ui.selectable_value(&mut self.tab, SidebarTab::FirstDat, "first.dat");
                        ui.selectable_value(&mut self.tab, SidebarTab::Pmf, "PMF");
                    });
                    ui.separator();

                    match self.tab {
                        SidebarTab::MotionPortrait => {
                            ui.horizontal_wrapped(|ui| {
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Mp25d,
                                    format!("MP 2.5D ({})", catalog.mp_bundles().len()),
                                );
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Rig3d,
                                    format!("3D Rigs ({})", catalog.rig_characters.len()),
                                );
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Fmot,
                                    format!(".fmot ({})", catalog.fmot_entries.len()),
                                );
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Aim,
                                    format!(".aim ({})", catalog.aim_entries.len()),
                                );
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Fgeo2,
                                    format!(".fgeo2 ({})", catalog.fgeo2_entries.len()),
                                );
                                ui.selectable_value(
                                    &mut self.mp_subtab,
                                    MpSidebarSubtab::Fmdl,
                                    format!(".fmdl ({})", catalog.fmdl_entries.len()),
                                );
                            });
                            ui.horizontal(|ui| {
                                ui.label("Filter:");
                                ui.text_edit_singleline(&mut self.mp_filter);
                            });
                            if self.mp_subtab == MpSidebarSubtab::Fmot {
                                if let Some(ref mut mp) = self.mp_preview {
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut mp.fmot_looping, "Loop");
                                        if ui.button("Stop Motion").clicked() {
                                            mp.instance.stop_fmot();
                                            mp.playing_fmot = None;
                                        }
                                    });
                                }
                            }
                            ui.separator();

                            let q = self.mp_filter.trim().to_ascii_lowercase();
                            egui::ScrollArea::vertical()
                                .id_salt("mp_sidebar_scroll")
                                .show(ui, |ui| match self.mp_subtab {
                                    MpSidebarSubtab::Mp25d => {
                                        for (idx, b) in catalog.mp_bundles().iter().enumerate()
                                        {
                                            let label = match &b.script_stem {
                                                Some(st) => format!(
                                                    "[{idx:02}] {} ({st})",
                                                    b.bundle_name
                                                ),
                                                None => format!("[{idx:02}] {}", b.bundle_name),
                                            };
                                            if !q.is_empty()
                                                && !label.to_ascii_lowercase().contains(&q)
                                            {
                                                continue;
                                            }
                                            let selected = self.mp_preview.as_ref().is_some_and(
                                                |p| {
                                                    matches!(
                                                        p.kind,
                                                        MpPreviewKind::Mp25d { bundle_idx, .. }
                                                            if bundle_idx == idx
                                                    )
                                                },
                                            );
                                            if ui.selectable_label(selected, label).clicked() {
                                                pending_mp_bundle = Some(idx);
                                            }
                                        }
                                    }
                                    MpSidebarSubtab::Rig3d => {
                                        for (idx, ch) in
                                            catalog.rig_characters.iter().enumerate()
                                        {
                                            let label = format!(
                                                "[{idx:02}] {} ({}, {}, {} faces, {} parts)",
                                                ch.char_id,
                                                ch.manifest_source,
                                                ch.skeleton,
                                                ch.face_count,
                                                ch.part_count
                                            );
                                            if !q.is_empty()
                                                && !label.to_ascii_lowercase().contains(&q)
                                            {
                                                continue;
                                            }
                                            let selected = self.mp_preview.as_ref().is_some_and(
                                                |p| {
                                                    matches!(
                                                        p.kind,
                                                        MpPreviewKind::Rig3d { char_idx, .. }
                                                            if char_idx == idx
                                                    )
                                                },
                                            );
                                            if ui.selectable_label(selected, label).clicked() {
                                                pending_rig_char = Some((idx, 0, 0));
                                            }
                                        }
                                    }
                                    MpSidebarSubtab::Fmot => {
                                        let mut shown = 0usize;
                                        for (idx, entry) in
                                            catalog.fmot_entries.iter().enumerate()
                                        {
                                            if !q.is_empty()
                                                && !entry
                                                    .name
                                                    .to_ascii_lowercase()
                                                    .contains(&q)
                                            {
                                                continue;
                                            }
                                            if shown >= 400 {
                                                ui.label(
                                                    RichText::new("... narrow filter to see more")
                                                        .weak(),
                                                );
                                                break;
                                            }
                                            shown += 1;
                                            let active = self.mp_preview.as_ref().is_some_and(
                                                |p| p.playing_fmot.as_deref() == Some(&entry.name),
                                            );
                                            if ui
                                                .selectable_label(
                                                    active,
                                                    format!("[{idx:04}] {}", entry.name),
                                                )
                                                .clicked()
                                            {
                                                pending_fmot = Some(idx);
                                            }
                                        }
                                    }
                                    MpSidebarSubtab::Aim => {
                                        for (idx, entry) in
                                            catalog.aim_entries.iter().enumerate()
                                        {
                                            if !q.is_empty()
                                                && !entry
                                                    .name
                                                    .to_ascii_lowercase()
                                                    .contains(&q)
                                            {
                                                continue;
                                            }
                                            let active = self.mp_preview.as_ref().is_some_and(
                                                |p| {
                                                    p.active_aim
                                                        .as_ref()
                                                        .is_some_and(|(n, _)| n == &entry.name)
                                                },
                                            );
                                            if ui
                                                .selectable_label(
                                                    active,
                                                    format!("[{idx:03}] {}", entry.name),
                                                )
                                                .clicked()
                                            {
                                                pending_aim = Some(idx);
                                            }
                                        }
                                    }
                                    MpSidebarSubtab::Fgeo2 => {
                                        for (idx, entry) in
                                            catalog.fgeo2_entries.iter().enumerate()
                                        {
                                            if !q.is_empty()
                                                && !entry
                                                    .name
                                                    .to_ascii_lowercase()
                                                    .contains(&q)
                                            {
                                                continue;
                                            }
                                            let active = self.mp_preview.as_ref().is_some_and(
                                                |p| {
                                                    p.inspected_fgeo2
                                                        .as_ref()
                                                        .is_some_and(|(n, _)| n == &entry.name)
                                                },
                                            );
                                            if ui
                                                .selectable_label(
                                                    active,
                                                    format!("[{idx:03}] {}", entry.name),
                                                )
                                                .clicked()
                                            {
                                                pending_fgeo2 = Some(idx);
                                            }
                                        }
                                    }
                                    MpSidebarSubtab::Fmdl => {
                                        let mut shown = 0usize;
                                        for (idx, entry) in
                                            catalog.fmdl_entries.iter().enumerate()
                                        {
                                            if !q.is_empty()
                                                && !entry
                                                    .name
                                                    .to_ascii_lowercase()
                                                    .contains(&q)
                                            {
                                                continue;
                                            }
                                            if shown >= 400 {
                                                ui.label(
                                                    RichText::new("... narrow filter to see more")
                                                        .weak(),
                                                );
                                                break;
                                            }
                                            shown += 1;
                                            let selected = self.mp_preview.as_ref().is_some_and(
                                                |p| {
                                                    matches!(
                                                        p.kind,
                                                        MpPreviewKind::StandaloneFmdl { fmdl_idx }
                                                            if fmdl_idx == idx
                                                    )
                                                },
                                            );
                                            if ui
                                                .selectable_label(
                                                    selected,
                                                    format!("[{idx:04}] {}", entry.name),
                                                )
                                                .clicked()
                                            {
                                                pending_standalone_fmdl = Some(idx);
                                            }
                                        }
                                    }
                                });
                        }
                        SidebarTab::Live2d => {
                            ui.label(
                                RichText::new(format!(
                                    "Models ({} .moc)",
                                    catalog.live2d_models.len()
                                ))
                                .strong(),
                            );
                            egui::ScrollArea::vertical()
                                .id_salt("live2d_models_scroll")
                                .max_height(240.0)
                                .show(ui, |ui| {
                                    for (idx, entry) in catalog.live2d_models.iter().enumerate()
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
                                        catalog.live2d_motions.len()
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
                                        catalog.live2d_motions.iter().enumerate()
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
                            ui.checkbox(&mut self.gim_only, "Previewable textures / models only");
                            ui.separator();

                            egui::ScrollArea::vertical().show(ui, |ui| {
                                for group in &catalog.seekmap_groups {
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
                                                    .is_some_and(|p| p.source_path == entry.path)
                                                    || self
                                                        .phyre_mesh_preview
                                                        .as_ref()
                                                        .is_some_and(|p| {
                                                            p.source_path == entry.path
                                                        })
                                                    || self
                                                        .phyre_anim_preview
                                                        .as_ref()
                                                        .is_some_and(|p| {
                                                            p.source_path == entry.path
                                                        });
                                                let is_previewable =
                                                    is_previewable_asset_name(&entry.name);
                                                let label =
                                                    format!("{} ({} B)", entry.name, entry.size);
                                                if ui.selectable_label(selected, label).clicked()
                                                    && is_previewable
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
                            if catalog.audio_banks.is_empty() {
                                ui.label("No .afs or .awb audio banks found on disc.");
                            } else {
                                ui.horizontal_wrapped(|ui| {
                                    for (idx, bank) in catalog.audio_banks.iter().enumerate() {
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

                                if let Some(bank) = catalog.audio_banks.get(self.selected_bank) {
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
                                for asset in &catalog.resident_assets {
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
                                for pmf in &catalog.pmf_entries {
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
                                        } else if let Some(ref u) = pmf.usm_info {
                                            let fps = if u.fps_den > 0 {
                                                f64::from(u.fps_num) / f64::from(u.fps_den)
                                            } else {
                                                0.0
                                            };
                                            ui.label(format!(
                                                "USM | {}x{} @ {:.2} fps | {:?} / {:?} | {}ch {} Hz | {:.1}s",
                                                u.width,
                                                u.height,
                                                fps,
                                                u.video_codec,
                                                u.audio_codec,
                                                u.audio_channels,
                                                u.audio_sample_rate,
                                                u.duration_secs
                                            ));
                                            if let Some(ref alp) = u.alpha_info {
                                                ui.colored_label(
                                                    Color32::from_rgb(130, 215, 255),
                                                    format!(
                                                        "@ALP matte: {}x{} ({} frames, alpha_type={}, color_space={})",
                                                        alp.width,
                                                        alp.height,
                                                        alp.total_frames,
                                                        alp.alpha_type,
                                                        alp.color_space
                                                    ),
                                                );
                                            } else if u.has_alpha {
                                                ui.colored_label(
                                                    Color32::from_rgb(130, 215, 255),
                                                    "@ALP alpha stream present",
                                                );
                                            }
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

            // Optional right-hand MotionPortrait / 3D Rig controls panel
            if self.tab == SidebarTab::MotionPortrait {
                if let Some(ref mut mp) = self.mp_preview {
                    let mp_table = catalog.resolver.mp_emotion_table().cloned();
                    egui::SidePanel::right("mp_controls_panel")
                        .default_width(300.0)
                        .min_width(230.0)
                        .show(ctx, |ui| {
                            egui::ScrollArea::vertical()
                                .id_salt("mp_controls_scroll")
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(RichText::new("Pose & Rig Controls").strong());
                                        if ui.button("Reset Pose").clicked() {
                                            mp.head_pitch = 0.0;
                                            mp.head_yaw = 0.0;
                                            mp.head_roll = 0.0;
                                            mp.gaze_x = 0.0;
                                            mp.gaze_y = 0.0;
                                            mp.mouth_slider = 0.0;
                                            mp.manual_blink = false;
                                            mp.blink_slider = 0.0;
                                            mp.orbit_yaw = 0.0;
                                            mp.orbit_pitch = 2.0;
                                            mp.cam_distance = match mp.kind {
                                                MpPreviewKind::Mp25d { .. } => 2.0,
                                                _ => 3.1,
                                            };
                                            mp.zoom = 1.0;
                                        }
                                    });
                                    ui.separator();

                                    ui.label(RichText::new("Head Orientation (OP 813)").strong());
                                    ui.add(
                                        egui::Slider::new(&mut mp.head_pitch, -4.0..=4.0)
                                            .text("Pitch"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut mp.head_yaw, -4.0..=4.0)
                                            .text("Yaw"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut mp.head_roll, -6.0..=6.0)
                                            .text("Roll"),
                                    );
                                    ui.separator();

                                    ui.label(RichText::new("Eye Gaze & Blink (OP 811/816)").strong());
                                    ui.add(
                                        egui::Slider::new(&mut mp.gaze_x, -0.08..=0.08)
                                            .text("Gaze X"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut mp.gaze_y, -0.08..=0.08)
                                            .text("Gaze Y"),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.checkbox(&mut mp.auto_blink, "Auto Blink");
                                        ui.checkbox(&mut mp.manual_blink, "Manual");
                                    });
                                    if mp.manual_blink {
                                        ui.add(
                                            egui::Slider::new(&mut mp.blink_slider, 0.0..=1.0)
                                                .text("Blink Closed"),
                                        );
                                    } else {
                                        ui.add(
                                            egui::ProgressBar::new(mp.instance.blink_closed())
                                                .text("Blink State"),
                                        );
                                    }
                                    ui.separator();

                                    ui.label(RichText::new("Lip-Sync").strong());
                                    ui.add(
                                        egui::Slider::new(&mut mp.mouth_slider, 0.0..=1.0)
                                            .text("Mouth Open"),
                                    );
                                    ui.checkbox(&mut mp.sync_mouth_to_audio, "Sync to Audio RMS");
                                    ui.separator();

                                    match mp.kind {
                                        MpPreviewKind::Mp25d { preset_count, .. } => {
                                            ui.label(
                                                RichText::new(format!(
                                                    "Expression Preset (OP 807, {} total)",
                                                    preset_count
                                                ))
                                                .strong(),
                                            );
                                            if preset_count > 1 {
                                                ui.add(
                                                    egui::Slider::new(
                                                        &mut mp.preset_id,
                                                        0..=(preset_count - 1),
                                                    )
                                                    .text("Preset"),
                                                );
                                            }
                                            if let Some(ref tbl) = mp_table {
                                                ui.separator();
                                                ui.label(
                                                    RichText::new(format!(
                                                        "mptable.dat ({} tables)",
                                                        tbl.characters.len()
                                                    ))
                                                    .strong(),
                                                );
                                                if let Some(first_t) = tbl.characters.first() {
                                                    if !first_t.entries.is_empty() {
                                                        let max_r = first_t.entries.len() - 1;
                                                        mp.emotion_row = mp.emotion_row.min(max_r);
                                                        ui.add(
                                                            egui::Slider::new(
                                                                &mut mp.emotion_row,
                                                                0..=max_r,
                                                            )
                                                            .text("Emotion Row"),
                                                        );
                                                        let level = first_t.entries[mp.emotion_row];
                                                        ui.label(
                                                            RichText::new(format!(
                                                                "{} — {} (slot {})",
                                                                first_t.character_key,
                                                                level.label(),
                                                                level.as_slot_index()
                                                            ))
                                                            .weak(),
                                                        );
                                                    }
                                                }
                                            }
                                        }
                                        MpPreviewKind::Rig3d {
                                            char_idx,
                                            face_idx,
                                            face_count,
                                            hand_idx,
                                            hand_count,
                                        } => {
                                            ui.label(RichText::new("3D Rig Face & Hands").strong());
                                            if face_count > 1 {
                                                let mut next_face = face_idx;
                                                if ui
                                                    .add(
                                                        egui::Slider::new(
                                                            &mut next_face,
                                                            0..=(face_count - 1),
                                                        )
                                                        .text("FACE Texture"),
                                                    )
                                                    .changed()
                                                {
                                                    pending_rig_char =
                                                        Some((char_idx, next_face, hand_idx));
                                                }
                                            }
                                            if hand_count > 1 {
                                                let mut next_hand = hand_idx;
                                                if ui
                                                    .add(
                                                        egui::Slider::new(
                                                            &mut next_hand,
                                                            0..=(hand_count - 1),
                                                        )
                                                        .text("Hand Pose"),
                                                    )
                                                    .changed()
                                                {
                                                    pending_rig_char =
                                                        Some((char_idx, face_idx, next_hand));
                                                }
                                            }
                                        }
                                        MpPreviewKind::StandaloneFmdl { .. } => {}
                                    }

                                    ui.separator();
                                    ui.label(RichText::new("Camera / Viewport").strong());
                                    ui.add(
                                        egui::Slider::new(&mut mp.orbit_yaw, -180.0..=180.0)
                                            .text("Orbit Yaw°"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut mp.orbit_pitch, -60.0..=60.0)
                                            .text("Orbit Pitch°"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut mp.cam_distance, 0.8..=6.0)
                                            .text("Distance"),
                                    );

                                    if let Some((ref name, ref scene)) = mp.active_aim {
                                        ui.separator();
                                        ui.label(
                                            RichText::new(format!(
                                                ".aim {name} ({} nodes, {} links)",
                                                scene.nodes.len(),
                                                scene.links.len()
                                            ))
                                            .strong(),
                                        );
                                        for node in scene.nodes.iter().take(4) {
                                            ui.label(
                                                RichText::new(format!(
                                                    "• {} ({} directives)",
                                                    node.name,
                                                    node.directives.len()
                                                ))
                                                .weak(),
                                            );
                                        }
                                    }

                                    if let Some((ref name, ref geo)) = mp.inspected_fgeo2 {
                                        ui.separator();
                                        ui.label(
                                            RichText::new(format!(
                                                ".fgeo2 {name} ({} segments, crc=0x{:08X})",
                                                geo.segments.len(),
                                                geo.crc32
                                            ))
                                            .strong(),
                                        );
                                    }
                                });
                        });
                }
            }

            // Central live wgpu preview pane (Live2D / MotionPortrait / GIM previewer)
            egui::CentralPanel::default().show(ctx, |ui| {
                if self.tab == SidebarTab::MotionPortrait {
                    if let Some(ref mut mp) = self.mp_preview {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(&mp.label).strong());
                            ui.separator();
                            let kind_summary = match mp.instance.source() {
                                MotionPortraitSource::MotionPortrait25d(b) => format!(
                                    "2.5D MP | {} presets | {} contours",
                                    b.change_list.presets.len(),
                                    b.face.contours.len()
                                ),
                                MotionPortraitSource::SkinnedRig3d {
                                    skeleton, parts, ..
                                } => format!(
                                    "3D Rig | {} bones | {} parts",
                                    skeleton.bones.len(),
                                    parts.len()
                                ),
                            };
                            ui.label(format!(
                                "{kind_summary} | {} meshes ({} tris)",
                                mp.last_mesh_count, mp.last_tri_count
                            ));
                            ui.separator();
                            ui.add(egui::Slider::new(&mut mp.zoom, 0.4..=2.5).text("Zoom"));
                            if let Some(ref mname) = mp.playing_fmot {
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
                        mp.desired_px = (px_w, px_h);

                        if let Some(tex_id) = mp_tex_id {
                            ui.centered_and_justified(|ui| {
                                ui.image(egui::load::SizedTexture::new(tex_id, avail));
                            });
                        }
                    } else {
                        ui.centered_and_justified(|ui| {
                            ui.label(
                                RichText::new(
                                    "Select a 2.5D MotionPortrait bundle (MP_*.dat) or 3D Character Rig on the left\n\
                                     to inspect skeletal meshes, play .fmot/.aim animations, and scrub head angle,\n\
                                     eye gaze, blink, expression presets, and lip-sync in real time at native HiDPI.",
                                )
                                .weak(),
                            );
                        });
                    }
                } else if self.tab == SidebarTab::Live2d {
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
                } else if let Some(ref mut pmesh) = self.phyre_mesh_preview {
                    let mesh = &pmesh.mesh;
                    let total_verts: usize = mesh.submeshes.iter().map(|s| s.positions.len()).sum();
                    let total_tris: usize = mesh.submeshes.iter().map(|s| s.indices.len() / 3).sum();
                    let bone_count = mesh
                        .skeleton
                        .as_ref()
                        .map_or(0, |s| s.default_pose.len());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&pmesh.source_path).strong());
                        if pmesh.from_override {
                            ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                        }
                        ui.separator();
                        ui.label(format!(
                            "{} submeshes | {} verts | {} tris | {} bones | {} nodes | {} mats | {} tex",
                            mesh.submeshes.len(),
                            total_verts,
                            total_tris,
                            bone_count,
                            mesh.nodes.len(),
                            mesh.materials.len(),
                            pmesh.texture_keys.len()
                        ));
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!(
                            "BBox [{:.2}, {:.2}, {:.2}] .. [{:.2}, {:.2}, {:.2}]",
                            mesh.bounds_min[0],
                            mesh.bounds_min[1],
                            mesh.bounds_min[2],
                            mesh.bounds_max[0],
                            mesh.bounds_max[1],
                            mesh.bounds_max[2]
                        ));
                        ui.separator();
                        ui.add(
                            egui::Slider::new(&mut pmesh.orbit_yaw_deg, -180.0..=180.0)
                                .text("Yaw"),
                        );
                        ui.add(
                            egui::Slider::new(&mut pmesh.orbit_pitch_deg, -75.0..=75.0)
                                .text("Pitch"),
                        );
                        ui.add(egui::Slider::new(&mut pmesh.zoom, 0.35..=4.0).text("Zoom"));
                        if ui.button("Reset").clicked() {
                            pmesh.orbit_yaw_deg = 0.0;
                            pmesh.orbit_pitch_deg = 8.0;
                            pmesh.zoom = 1.0;
                        }
                    });
                    if !mesh.texture_refs.is_empty() {
                        egui::CollapsingHeader::new(format!(
                            "Texture references ({}) | {} draw cmds",
                            mesh.texture_refs.len(),
                            pmesh.last_cmd_count
                        ))
                        .default_open(false)
                        .show(ui, |ui| {
                            for tref in mesh.texture_refs.iter().take(48) {
                                ui.label(RichText::new(tref).monospace().small());
                            }
                        });
                    }
                    ui.separator();

                    let avail = ui.available_size();
                    let px_w = ((avail.x * ppp).round() as u32).clamp(256, 2048);
                    let px_h = ((avail.y * ppp).round() as u32).clamp(256, 2048);
                    pmesh.desired_px = (px_w, px_h);

                    if let Some(tex_id) = phyre_tex_id {
                        ui.centered_and_justified(|ui| {
                            ui.image(egui::load::SizedTexture::new(tex_id, avail));
                        });
                    }
                } else if let Some(ref mut panim) = self.phyre_anim_preview {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(&panim.source_path).strong());
                        if panim.from_override {
                            ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                        }
                        ui.separator();
                        ui.label(format!(
                            "{} clips | {} target bones",
                            panim.anim.clips.len(),
                            panim.anim.targets.len()
                        ));
                    });
                    ui.horizontal(|ui| {
                        ui.label("Clip filter:");
                        ui.text_edit_singleline(&mut panim.clip_filter);
                    });
                    ui.separator();
                    let q = panim.clip_filter.trim().to_ascii_lowercase();
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        egui::Grid::new("phyre_anim_clip_grid")
                            .striped(true)
                            .min_col_width(60.0)
                            .show(ui, |ui| {
                                ui.strong("Clip");
                                ui.strong("Duration");
                                ui.strong("Anim Ch");
                                ui.strong("Const Ch");
                                ui.strong("Bone Range");
                                ui.end_row();
                                for clip in &panim.anim.clips {
                                    let short = clip.short_name();
                                    if !q.is_empty()
                                        && !clip.name.to_ascii_lowercase().contains(&q)
                                        && !short.to_ascii_lowercase().contains(&q)
                                    {
                                        continue;
                                    }
                                    let mut min_b = u32::MAX;
                                    let mut max_b = 0u32;
                                    for ch in &clip.channels {
                                        min_b = min_b.min(ch.target_bone_index);
                                        max_b = max_b.max(ch.target_bone_index);
                                    }
                                    for cc in &clip.constant_channels {
                                        min_b = min_b.min(cc.target_bone_index);
                                        max_b = max_b.max(cc.target_bone_index);
                                    }
                                    let bone_range = if min_b <= max_b {
                                        format!("{min_b}..={max_b}")
                                    } else {
                                        "-".to_string()
                                    };
                                    ui.label(short).on_hover_text(&clip.name);
                                    ui.label(format!("{:.3}s", clip.duration()));
                                    ui.label(clip.channels.len().to_string());
                                    ui.label(clip.constant_channels.len().to_string());
                                    ui.label(bone_range);
                                    ui.end_row();
                                }
                            });
                    });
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
                self.catalog = Some(catalog);
                return;
            }
            Err(_) => {
                self.catalog = Some(catalog);
                return;
            }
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
                        depths: None,
                        uvs: mesh.uvs,
                        indices: mesh.indices,
                        color: [1.0, 1.0, 1.0, mesh.opacity],
                        blend_mode: blend,
                        transform,
                        apply_camera: false,
                        depth_test: false,
                        depth_write: false,
                        cull_backface: false,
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

        // Pass 0b (when MotionPortrait / 3D Rig tab has an active rig): render HiDPI projected 3D/2.5D meshes
        if self.tab == SidebarTab::MotionPortrait {
            if let (Some(ref mut mp), Some(ref rt)) = (&mut self.mp_preview, &gpu.mp_target) {
                let vp = ViewportRect::fit_aspect(rt.width, rt.height);
                let mut meshes = mp.instance.evaluate_meshes();
                meshes.sort_by_key(|m| m.draw_order);
                mp.last_mesh_count = meshes.len();
                mp.last_tri_count = meshes.iter().map(|m| m.indices.len() / 3).sum();

                let mut cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                for mesh in meshes {
                    cmds.push(DrawCommand::Mesh(MeshCommand::projected_3d(
                        mesh.texture_key,
                        mesh.positions,
                        mesh.depths,
                        mesh.uvs,
                        mesh.indices,
                        [1.0, 1.0, 1.0, mesh.opacity.clamp(0.0, 1.0)],
                        mesh.depth_test,
                        mesh.depth_write,
                        mesh.cull_backface,
                        false,
                    )));
                }

                gpu.mp_compositor.render_commands(
                    &gpu.device,
                    &gpu.queue,
                    &mut encoder,
                    &rt.view,
                    vp,
                    CameraTransform::default(),
                    &cmds,
                    wgpu::Color {
                        r: 0.10,
                        g: 0.11,
                        b: 0.15,
                        a: 1.0,
                    },
                );
            }
        }

        // Pass 0c (when Seekmap tab previews a `.dae.phyre` 3D mesh): render via PhyreRenderOptions::character()
        if self.tab == SidebarTab::Seekmap {
            if let (Some(ref mut pmesh), Some(ref rt)) =
                (&mut self.phyre_mesh_preview, &gpu.mp_target)
            {
                let vp = ViewportRect::fit_aspect(rt.width, rt.height);
                let cam = auto_frame_phyre_camera(
                    &pmesh.mesh,
                    pmesh.orbit_yaw_deg.to_radians(),
                    pmesh.orbit_pitch_deg.to_radians(),
                    pmesh.zoom,
                );
                let opts = PhyreRenderOptions::character();
                let mesh_ref = &*pmesh.mesh;
                let tex_keys = &pmesh.texture_keys;
                let resolve_tex = |sub: &ogw_gfx::PhyreSubmesh| {
                    let key = resolve_phyre_submesh_texture_key(sub, mesh_ref, tex_keys)
                        .unwrap_or(PHYRE_WHITE_TEXTURE_KEY);
                    Some(key.to_string())
                };
                let part = PhyreScenePart {
                    mesh: mesh_ref,
                    world_mats: None,
                    options: opts,
                    resolve_texture: &resolve_tex,
                };
                let cmds = compose_phyre_scene_commands(&[part], &cam);
                pmesh.last_cmd_count = cmds.len();
                gpu.mp_compositor.render_commands(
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
                        b: 0.16,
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

        if switch_to_library {
            self.catalog = Some(catalog);
            self.switch_mode(AppMode::Library);
            return;
        }
        if switch_to_playable {
            self.catalog = Some(catalog);
            self.switch_mode(AppMode::Playable);
            return;
        }
        if let Some(entry) = pending_seekmap_gim {
            let low = entry.name.to_ascii_lowercase();
            if low.ends_with(".dae.phyre") {
                match catalog.load_phyre_mesh_with_textures(&entry) {
                    Ok(loaded) => {
                        let mesh = loaded.mesh;
                        let textures = loaded.textures;
                        let from_ov = loaded.from_override;
                        let mut texture_keys = Vec::with_capacity(textures.len());
                        if let Some(ref mut gpu) = self.gpu {
                            let white = [235u8, 235u8, 240u8, 255u8];
                            gpu.mp_compositor.upsert_texture(
                                &gpu.device,
                                &gpu.queue,
                                PHYRE_WHITE_TEXTURE_KEY,
                                1,
                                1,
                                &white,
                            );
                            for (key, img) in textures {
                                gpu.mp_compositor.upsert_texture(
                                    &gpu.device,
                                    &gpu.queue,
                                    &key,
                                    img.width,
                                    img.height,
                                    &img.rgba,
                                );
                                texture_keys.push(key);
                            }
                        }
                        self.status_message = format!(
                            "Loaded 3D mesh {} ({} submesh(es), {} sibling tex)",
                            entry.path,
                            mesh.submeshes.len(),
                            texture_keys.len()
                        );
                        self.preview = None;
                        self.phyre_anim_preview = None;
                        self.phyre_mesh_preview = Some(PhyreMeshPreviewState {
                            source_path: entry.path,
                            from_override: from_ov,
                            mesh: Arc::new(mesh),
                            texture_keys,
                            orbit_yaw_deg: 0.0,
                            orbit_pitch_deg: 8.0,
                            zoom: 1.0,
                            desired_px: (960, 544),
                            last_cmd_count: 0,
                        });
                    }
                    Err(err) => self.status_message = format!("Phyre mesh error: {err}"),
                }
            } else if low.ends_with(".ags.phyre") {
                match catalog.load_phyre_anim(&entry) {
                    Ok((anim, from_ov)) => {
                        self.status_message = format!(
                            "Loaded animation {} ({} clip(s), {} target bone(s))",
                            entry.path,
                            anim.clips.len(),
                            anim.targets.len()
                        );
                        self.preview = None;
                        self.phyre_mesh_preview = None;
                        self.phyre_anim_preview = Some(PhyreAnimPreviewState {
                            source_path: entry.path,
                            from_override: from_ov,
                            anim,
                            clip_filter: String::new(),
                        });
                    }
                    Err(err) => self.status_message = format!("Phyre anim error: {err}"),
                }
            } else {
                match catalog.load_seekmap_gim(&entry) {
                    Ok((layers, from_ov)) => {
                        self.status_message =
                            format!("Decoded {} ({} layer(s))", entry.path, layers.len());
                        self.phyre_mesh_preview = None;
                        self.phyre_anim_preview = None;
                        self.set_preview(entry.path, from_ov, layers);
                    }
                    Err(err) => self.status_message = format!("GIM error: {err}"),
                }
            }
        }
        if let Some(asset) = pending_resident_gim {
            match catalog.load_resident_gim(&asset) {
                Ok(layers) => {
                    let path = format!("first.dat/{}/{}", asset.container, asset.name);
                    self.status_message = format!("Decoded {path}");
                    self.phyre_mesh_preview = None;
                    self.phyre_anim_preview = None;
                    self.set_preview(path, false, layers);
                }
                Err(err) => self.status_message = format!("GIM error: {err}"),
            }
        }
        if let Some(asset) = pending_resident_audio {
            match catalog.load_resident_audio(&asset) {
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
            if let Some(bank) = catalog.audio_banks.get(bank_idx).cloned() {
                let name = bank
                    .track_names
                    .get(track_idx)
                    .cloned()
                    .unwrap_or_else(|| format!("track_{track_idx}"));
                match catalog.load_bank_track(&bank, track_idx) {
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
            match catalog.load_live2d_model(model_idx) {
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
            match catalog.load_live2d_motion(motion_idx) {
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
        if let Some(bundle_idx) = pending_mp_bundle {
            match catalog.load_mp_bundle(bundle_idx) {
                Ok((bundle, textures)) => {
                    if let Some(ref mut gpu) = self.gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    let label = bundle.bundle_name.clone();
                    let preset_count = bundle.change_list.presets.len();
                    let instance = MotionPortraitInstance::from_mp_bundle(bundle);
                    self.status_message = format!(
                        "Loaded 2.5D MotionPortrait {label} ({} textures, {preset_count} presets)",
                        textures.len()
                    );
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::Mp25d {
                            bundle_idx,
                            preset_count,
                        },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: 0.0,
                        head_yaw: 0.0,
                        head_roll: 0.0,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: 0.0,
                        orbit_pitch: 0.0,
                        cam_distance: 2.0,
                        zoom: 1.0,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => self.status_message = format!("MP bundle load error: {err}"),
            }
        }
        if let Some((char_idx, face_idx, hand_idx)) = pending_rig_char {
            match catalog.load_3d_character_rig(char_idx, face_idx, hand_idx) {
                Ok((label, instance, textures)) => {
                    if let Some(ref mut gpu) = self.gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    let (face_count, hand_count) = catalog
                        .rig_characters
                        .get(char_idx)
                        .map_or((0, 0), |c| (c.face_count, c.hand_count));
                    let prev_cam = self.mp_preview.as_ref().map(|p| {
                        (
                            p.orbit_yaw,
                            p.orbit_pitch,
                            p.cam_distance,
                            p.zoom,
                            p.head_pitch,
                            p.head_yaw,
                            p.head_roll,
                        )
                    });
                    self.status_message =
                        format!("Loaded 3D rig {label} ({} textures)", textures.len());
                    let (oy, op, dist, zoom, hp, hy, hr) =
                        prev_cam.unwrap_or((0.0, 2.0, 3.1, 1.0, 0.0, 0.0, 0.0));
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::Rig3d {
                            char_idx,
                            face_idx,
                            face_count,
                            hand_idx,
                            hand_count,
                        },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: hp,
                        head_yaw: hy,
                        head_roll: hr,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: oy,
                        orbit_pitch: op,
                        cam_distance: dist,
                        zoom,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => self.status_message = format!("3D rig load error: {err}"),
            }
        }
        if let Some(fmdl_idx) = pending_standalone_fmdl {
            match catalog.load_standalone_fmdl(fmdl_idx) {
                Ok((label, instance, textures)) => {
                    if let Some(ref mut gpu) = self.gpu {
                        for (key, gim) in &textures {
                            gpu.mp_compositor.ensure_texture(
                                &gpu.device,
                                &gpu.queue,
                                key,
                                gim.width,
                                gim.height,
                                &gim.rgba,
                            );
                        }
                    }
                    self.status_message = format!(
                        "Loaded standalone .fmdl {label} ({} textures)",
                        textures.len()
                    );
                    self.mp_preview = Some(MotionPortraitPreviewState {
                        label,
                        kind: MpPreviewKind::StandaloneFmdl { fmdl_idx },
                        instance,
                        playing_fmot: None,
                        fmot_looping: true,
                        active_aim: None,
                        inspected_fgeo2: None,
                        head_pitch: 0.0,
                        head_yaw: 0.0,
                        head_roll: 0.0,
                        gaze_x: 0.0,
                        gaze_y: 0.0,
                        auto_blink: true,
                        manual_blink: false,
                        blink_slider: 0.0,
                        mouth_slider: 0.0,
                        sync_mouth_to_audio: true,
                        preset_id: 0,
                        orbit_yaw: 0.0,
                        orbit_pitch: 2.0,
                        cam_distance: 2.8,
                        zoom: 1.0,
                        emotion_row: 0,
                        last_tick: Instant::now(),
                        last_mesh_count: 0,
                        last_tri_count: 0,
                        desired_px: (960, 544),
                    });
                }
                Err(err) => self.status_message = format!(".fmdl load error: {err}"),
            }
        }
        if let Some(fmot_idx) = pending_fmot {
            match catalog.load_fmot(fmot_idx) {
                Ok((mname, clip)) => {
                    if let Some(ref mut mp) = self.mp_preview {
                        let looping = mp.fmot_looping;
                        mp.instance.play_fmot(clip, looping);
                        mp.playing_fmot = Some(mname.clone());
                        self.status_message = format!("Playing .fmot motion {mname}");
                    } else {
                        self.status_message =
                            format!("Parsed {mname} — select a 3D rig first to play");
                    }
                }
                Err(err) => self.status_message = format!(".fmot load error: {err}"),
            }
        }
        if let Some(aim_idx) = pending_aim {
            match catalog.load_aim(aim_idx) {
                Ok((aname, scene)) => {
                    if let Some(ref mut mp) = self.mp_preview {
                        mp.instance.apply_aim_scene(Arc::clone(&scene));
                        mp.orbit_pitch = mp.instance.camera.orbit_pitch_deg;
                        mp.cam_distance = mp.instance.camera.distance;
                        mp.active_aim = Some((aname.clone(), scene));
                        self.status_message = format!("Applied .aim scene {aname}");
                    } else {
                        self.status_message = format!(
                            "Parsed .aim {aname} ({} nodes, {} links)",
                            scene.nodes.len(),
                            scene.links.len()
                        );
                    }
                }
                Err(err) => self.status_message = format!(".aim load error: {err}"),
            }
        }
        if let Some(fgeo2_idx) = pending_fgeo2 {
            match catalog.load_fgeo2(fgeo2_idx) {
                Ok((gname, geo)) => {
                    let segs = geo.segments.len();
                    if let Some(ref mut mp) = self.mp_preview {
                        mp.inspected_fgeo2 = Some((gname.clone(), geo));
                    }
                    self.status_message = format!("Parsed .fgeo2 {gname} ({segs} segments)");
                }
                Err(err) => self.status_message = format!(".fgeo2 load error: {err}"),
            }
        }
        self.catalog = Some(catalog);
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
                vn.handle_action(PlayerAction::Advance, &mut self.audio);
            }
            KeyCode::KeyP => {
                if *vn.core.runtime.block() == RuntimeBlock::Movie {
                    vn.toggle_movie_pause(&self.audio);
                }
            }
            KeyCode::ArrowUp => {
                vn.handle_action(PlayerAction::NavigateUp, &mut self.audio);
            }
            KeyCode::ArrowDown => {
                vn.handle_action(PlayerAction::NavigateDown, &mut self.audio);
            }
            KeyCode::ArrowLeft => {
                vn.handle_action(PlayerAction::NavigateLeft, &mut self.audio);
            }
            KeyCode::ArrowRight => {
                vn.handle_action(PlayerAction::NavigateRight, &mut self.audio);
            }
            KeyCode::KeyA => {
                vn.handle_action(PlayerAction::ToggleAuto, &mut self.audio);
            }
            KeyCode::KeyS | KeyCode::Tab => {
                vn.handle_action(PlayerAction::ToggleSkipRead, &mut self.audio);
            }
            KeyCode::KeyB | KeyCode::KeyL => {
                vn.handle_action(PlayerAction::ToggleBacklog, &mut self.audio);
            }
            KeyCode::KeyH => {
                vn.handle_action(PlayerAction::ToggleUiHidden, &mut self.audio);
            }
            KeyCode::KeyI => {
                vn.handle_action(PlayerAction::ToggleInventory, &mut self.audio);
            }
            KeyCode::KeyF => {
                if vn.core.overlay_mode == PlayerOverlayMode::Flowchart {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    vn.stop_movie(&mut self.audio);
                    vn.handle_action(PlayerAction::OpenFlowchart, &mut self.audio);
                }
            }
            KeyCode::KeyG => {
                if vn.core.overlay_mode == PlayerOverlayMode::Gallery {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    vn.stop_movie(&mut self.audio);
                    vn.handle_action(PlayerAction::OpenGallery, &mut self.audio);
                }
            }
            KeyCode::KeyO => {
                if vn.core.overlay_mode == PlayerOverlayMode::Settings {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    vn.handle_action(PlayerAction::OpenSettings, &mut self.audio);
                }
            }
            KeyCode::Escape => {
                if vn.core.overlay_mode != PlayerOverlayMode::InGame {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else if vn.chapter_picker_open {
                    vn.chapter_picker_open = false;
                } else if vn.core.inventory_open {
                    vn.core.inventory_open = false;
                } else if vn.core.runtime.backlog_open {
                    vn.core.runtime.backlog_open = false;
                } else if vn.core.runtime.collapse_mp_topic() {
                    // Closed OP 803 intensity submenu
                } else if vn.core.runtime.ui_hidden {
                    vn.core.runtime.ui_hidden = false;
                } else {
                    vn.handle_action(PlayerAction::OpenTitleMenu, &mut self.audio);
                }
            }
            KeyCode::F2 => {
                vn.stop_movie(&mut self.audio);
                self.audio.stop_vn_all();
                if vn.core.runtime.host().resolved_scripts().len() > 1 {
                    let _ = vn.core.runtime.start_script_id(1);
                    vn.core.overlay_mode = PlayerOverlayMode::InGame;
                    vn.notify("Jumped to Script #1");
                }
            }
            KeyCode::F3 => {
                vn.chapter_picker_open = !vn.chapter_picker_open;
            }
            KeyCode::F4 => {
                vn.stop_movie(&mut self.audio);
                vn.handle_action(PlayerAction::OpenTitleMenu, &mut self.audio);
            }
            KeyCode::F5 => {
                if let Some(ref gpu) = self.gpu {
                    if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                        vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                    }
                }
                vn.quick_save();
            }
            KeyCode::F6 => {
                if matches!(
                    vn.core.overlay_mode,
                    PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot
                ) {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    if let Some(ref gpu) = self.gpu {
                        if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                            vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                        }
                    }
                    vn.core.open_save_slot_overlay(PlayerOverlayMode::InGame);
                }
            }
            KeyCode::F7 => {
                vn.handle_action(PlayerAction::OpenSettings, &mut self.audio);
            }
            KeyCode::F8 => {
                vn.switch_next_disc(&mut self.audio);
            }
            KeyCode::F9 => {
                vn.quick_load(&mut self.audio);
            }
            KeyCode::F10 => vn.handle_action(PlayerAction::ToggleDebugOverlay, &mut self.audio),
            KeyCode::F11 => vn.handle_action(PlayerAction::DumpDiagnosticSnapshot, &mut self.audio),
            KeyCode::F12 => {
                self.toggle_fullscreen();
                return;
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
                vn.handle_action(PlayerAction::ChooseIndex(idx), &mut self.audio);
            }
            _ => {}
        }
        if vn.core.take_return_to_library_request() {
            self.switch_mode(AppMode::Library);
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
                            }
                        }
                        (MouseButton::Right, ElementState::Pressed)
                            if !egui_consumed && !egui_wants_ptr =>
                        {
                            self.flowchart_drag.cancel();
                            if let Some(ref mut vn) = self.vn {
                                vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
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
                        if (diagnostic_key && !key_ev.repeat) || (!diagnostic_key && !egui_wants_kb)
                        {
                            self.handle_playable_key(code);
                        }
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.render_frame();
                let live2d_animating =
                    self.tab == SidebarTab::Live2d && self.live2d_preview.is_some();
                let mp_animating =
                    self.tab == SidebarTab::MotionPortrait && self.mp_preview.is_some();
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

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let (catalog, vn) = if let Some(ref path) = args.path {
        if args.play {
            let vn = VnSession::open(
                path,
                args.disc2.as_ref(),
                &args.override_dirs,
                args.verify_crc,
                args.script.as_deref(),
                args.save_dir.as_ref(),
                args.font.as_deref(),
                &args.diagnostics,
            )?;
            (None, Some(vn))
        } else {
            let cat = AssetCatalog::open(path.clone(), &args.override_dirs, args.verify_crc)?;
            (Some(cat), None)
        }
    } else {
        (None, None)
    };

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = DesktopApp::new(args, catalog, vn);
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flowchart_drag_tracker_separates_click_from_pan() {
        let mut tracker = FlowchartDragTracker::default();
        tracker.begin(100.0, 100.0);
        // Sub-threshold jitter should not trigger pan and should still emit a click.
        assert_eq!(tracker.move_to(102.0, 103.0, 2.0), None);
        assert_eq!(tracker.end(102.0, 103.0), Some((102.0, 103.0)));

        // Larger movement triggers drag panning scaled by viewport scale and suppresses click.
        tracker.begin(200.0, 200.0);
        assert_eq!(tracker.move_to(220.0, 210.0, 2.0), Some((-10.0, -5.0)));
        assert_eq!(tracker.move_to(216.0, 218.0, 2.0), Some((2.0, -4.0)));
        assert_eq!(tracker.end(216.0, 218.0), None);
    }

    #[test]
    fn wheel_accumulator_emits_smooth_integer_steps_and_resets_on_reversal() {
        let mut acc = WheelAccumulator::default();
        assert_eq!(acc.accumulate(0.4), 0);
        assert_eq!(acc.accumulate(0.4), 0);
        assert_eq!(acc.accumulate(0.4), 1);
        assert_eq!(acc.accumulate(-0.5), 0);
        assert_eq!(acc.accumulate(-0.6), -1);
    }
}
