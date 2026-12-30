use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use ogw_audio::DecodedAudio;
use ogw_gfx::{
    DecodedRgbaImage, FontStylePreference, GlyphAtlas, JapaneseFont, SceneCompositor,
    TouchHudHitRect, UiHitRect, ViewportRect,
};
use ogw_motionportrait::{Fgeo2Geometry, MotionPortraitInstance};
use ogw_vfs::MultiDiscMount;

use crate::assets::{DecodedTextureMap, ResolvedGimAsset, UiSfxKind};
use crate::fingerprint::Result;
use crate::flowchart::FlowchartGraph;
use crate::gallery::GalleryCatalog;
use crate::gen3_catalog::{Gen3FreePhotoCatalog, Gen3SnsCatalog};
use crate::portrait::MotionPortraitActor;
use crate::save::{SaveManager, SaveSlotInfo, SystemSave, SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH};
use crate::scene::SceneRuntime;
use crate::settings::UserSettings;

mod gallery_ui;
mod gen3_extras;
mod gen3_hub;
mod human_flag;
mod input;
mod overlays;
mod render;
mod session;

#[cfg(test)]
mod tests;

pub use human_flag::{
    attach_ppsspp_reference_to_bundle, attach_reference_to_bundle,
    compose_side_by_side_comparison_png, compose_side_by_side_comparison_png_labeled,
    compute_human_flag_bug_key, default_human_flags_dir, delete_human_flag_bundle,
    format_human_flag_issue_body, format_human_flag_issue_title, list_human_flag_bundles,
    normalize_reference_emulator_label, reference_emulator_header_label, update_human_flag_bundle,
    write_human_flag_bundle, write_human_flag_bundle_with_reference, HumanBugFlag,
    HumanFlagBundleRecord, HumanFlagCategory, HumanFlagSeverity,
};
pub use session::{dispatch_audio_cues, AudioOutputBackend, NullAudioBackend};

/// Platform-independent player action shared across keyboard, gamepad, and mobile touch gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerAction {
    ToggleDebugOverlay,
    ToggleVisualDebugBounds,
    DumpDiagnosticSnapshot,
    Advance,
    CancelOrHideUi,
    NavigateUp,
    NavigateDown,
    NavigateLeft,
    NavigateRight,
    ChooseIndex(usize),
    ToggleAuto,
    ToggleSkipRead,
    ToggleBacklog,
    ScrollBacklog(isize),
    ToggleUiHidden,
    ToggleInventory,
    QuickSave,
    QuickLoad,
    SwitchDisc,
    ToggleSaveModal,
    OpenTitleMenu,
    OpenFlowchart,
    OpenGallery,
    OpenSettings,
    SnapFreePhoto,
}

/// Total numbered save slots (`slot_00.json`..`slot_10.json`) alongside Quick Save (row `0`).
pub const SAVE_SLOT_COUNT: usize = 11;
/// Total Save/Load overlay rows (`0` = Quick Save, `1..=11` = numbered slots `1..=11`).
pub const SAVE_TOTAL_ROWS: usize = SAVE_SLOT_COUNT + 1;

const SETTINGS_ROW_COUNT: usize = 20;

/// Destructive or session-switching action awaiting user confirmation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PendingConfirmAction {
    OverwriteSave(usize),
    DeleteSave(usize),
    NewGame,
    ReturnToTitle,
    ReturnToLibrary,
    FlowchartJump(usize),
}

impl PendingConfirmAction {
    pub fn title(self) -> &'static str {
        match self {
            Self::OverwriteSave(0) => "Overwrite Quick Save?",
            Self::OverwriteSave(_) => "Overwrite Save Slot?",
            Self::DeleteSave(_) => "Delete Save Slot?",
            Self::NewGame => "Start New Game?",
            Self::ReturnToTitle => "Return to Title Screen?",
            Self::ReturnToLibrary => "Return to Game Library?",
            Self::FlowchartJump(_) => "Jump to Flowchart Node?",
        }
    }

    pub fn message(self) -> &'static str {
        match self {
            Self::OverwriteSave(0) => "Replace the existing Quick Save with current progress?",
            Self::OverwriteSave(_) => "Replace the existing save data in this slot?",
            Self::DeleteSave(_) => "Permanently remove this save slot and its thumbnail?",
            Self::NewGame => "Start from the beginning? Unsaved progress will be lost.",
            Self::ReturnToTitle => "Return to the Title Screen? Unsaved progress will be lost.",
            Self::ReturnToLibrary => "Return to the Game Library? Unsaved progress will be lost.",
            Self::FlowchartJump(_) => {
                "Jump directly to the selected flowchart node? Unsaved progress will be lost."
            }
        }
    }

    pub fn confirm_label(self) -> &'static str {
        match self {
            Self::OverwriteSave(_) => "Overwrite",
            Self::DeleteSave(_) => "Delete",
            Self::NewGame => "Start",
            Self::ReturnToTitle => "Title",
            Self::ReturnToLibrary => "Library",
            Self::FlowchartJump(_) => "Jump",
        }
    }

    pub fn is_destructive(self) -> bool {
        matches!(
            self,
            Self::OverwriteSave(_)
                | Self::DeleteSave(_)
                | Self::NewGame
                | Self::ReturnToTitle
                | Self::ReturnToLibrary
        )
    }
}

/// Active top-level presentation screen managed by [`VnPlayerCore`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerOverlayMode {
    InGame,
    Gen3Hub,
    TitleMenu,
    SaveSlot,
    LoadSlot,
    Flowchart,
    Gallery,
    Settings,
}

/// Main Menu items on the native Title Screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TitleMenuItem {
    NewGame,
    Continue,
    LoadSlot,
    Flowchart,
    Gallery,
    Settings,
    DiscSwitch,
    GameLibrary,
}

impl TitleMenuItem {
    pub const ALL: [Self; 8] = [
        Self::NewGame,
        Self::Continue,
        Self::LoadSlot,
        Self::Flowchart,
        Self::Gallery,
        Self::Settings,
        Self::DiscSwitch,
        Self::GameLibrary,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::NewGame => "New Game",
            Self::Continue => "Continue",
            Self::LoadSlot => "Load Slot",
            Self::Flowchart => "Flowchart",
            Self::Gallery => "Gallery / Extras",
            Self::Settings => "Settings",
            Self::DiscSwitch => "Disc Switch",
            Self::GameLibrary => "Game Library",
        }
    }
}

/// Active tab inside the Extras / Gallery Hub.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GalleryTab {
    Cg,
    Music,
    Movies,
    ToradoraExtras,
    FreePhoto,
    Sns,
}

/// Active sub-tab inside the Toradora Extras tab (`card.dat`, `albumvoice.dat`, `clock.dat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToradoraExtraTab {
    CardAlbum,
    VoiceGallery,
    MpClock,
}

struct GalleryUiState {
    tab: GalleryTab,
    cg_selected: usize,
    cg_fullscreen: Option<(usize, usize)>,
    cg_loaded_full: Option<(usize, usize, ResolvedGimAsset)>,
    cg_thumbs: HashMap<String, Option<ResolvedGimAsset>>,
    music_commentary_mode: bool,
    music_selected: usize,
    music_now_playing: Option<(bool, usize, String, String)>,
    movie_selected: usize,
    return_to_movie_theater: bool,
    toradora_tab: ToradoraExtraTab,
    card_selected: usize,
    card_tex_preview: Option<(usize, ResolvedGimAsset)>,
    card_rig_preview: Option<(usize, MotionPortraitInstance, DecodedTextureMap)>,
    card_yaw_deg: f32,
    card_auto_spin: bool,
    card_zoom_distance: f32,
    card_motion_index: usize,
    card_active_motion: Option<String>,
    card_geo2_index: usize,
    card_stage_geo2: Option<(String, Arc<Fgeo2Geometry>)>,
    voice_selected: usize,
    voice_playing_idx: Option<usize>,
    clock_char_index: usize,
    clock_voice_index: usize,
    clock_bg: Option<ResolvedGimAsset>,
    clock_actor: Option<MotionPortraitActor>,
    clock_last_voice_label: Option<String>,
    free_photo: gen3_extras::Gen3FreePhotoState,
    sns: gen3_extras::Gen3SnsUiState,
}

impl Default for GalleryUiState {
    fn default() -> Self {
        Self {
            tab: GalleryTab::Cg,
            cg_selected: 0,
            cg_fullscreen: None,
            cg_loaded_full: None,
            cg_thumbs: HashMap::new(),
            music_commentary_mode: false,
            music_selected: 0,
            music_now_playing: None,
            movie_selected: 0,
            return_to_movie_theater: false,
            toradora_tab: ToradoraExtraTab::CardAlbum,
            card_selected: 0,
            card_tex_preview: None,
            card_rig_preview: None,
            card_yaw_deg: 0.0,
            card_auto_spin: true,
            card_zoom_distance: 3.0,
            card_motion_index: 0,
            card_active_motion: None,
            card_geo2_index: 0,
            card_stage_geo2: None,
            voice_selected: 0,
            voice_playing_idx: None,
            clock_char_index: 0,
            clock_voice_index: 0,
            clock_bg: None,
            clock_actor: None,
            clock_last_voice_label: None,
            free_photo: gen3_extras::Gen3FreePhotoState::default(),
            sns: gen3_extras::Gen3SnsUiState::default(),
        }
    }
}

struct FlowchartEdgesCache {
    node_count: usize,
    edge_count: usize,
    edges: Vec<(usize, usize)>,
}

/// Reusable Visual Novel player core shared identically by `ogw-desktop` and `ogw-android`:
/// combines `SceneRuntime`, `SaveManager` + shared `SystemSave` + `UserSettings`,
/// native Title Screen / Route Flowchart / Extras Gallery Hub / Settings overlays,
/// HiDPI `GlyphAtlas` (with English word-boundary wrapping & custom font loading),
/// `wgpu` `SceneCompositor` command builder, virtual `480×272` touch/pointer hit-testing,
/// and multi-channel audio cue dispatching with zero platform duplication.
pub struct VnPlayerCore {
    pub debug_overlay_visible: bool,
    pub visual_debug_bounds_visible: bool,
    last_visual_qa_flag_codes: Vec<String>,
    diagnostic_dump_requested: bool,
    frame_ms: f32,
    pub runtime: SceneRuntime,
    pub save_manager: SaveManager,
    pub system_save: SystemSave,
    pub settings: UserSettings,
    pub glyph_atlas: GlyphAtlas,
    pub overlay_mode: PlayerOverlayMode,
    return_mode: PlayerOverlayMode,
    pub title_selected: usize,
    pub load_slot_selected: usize,
    pub settings_selected: usize,
    pub flowchart: Option<FlowchartGraph>,
    pub flowchart_selected: usize,
    pub flowchart_scroll: (f32, f32),
    pub flowchart_search_query: String,
    pub gallery_catalog: Option<GalleryCatalog>,
    pub gen3_free_photo_catalog: Option<Gen3FreePhotoCatalog>,
    pub gen3_sns_catalog: Option<Gen3SnsCatalog>,
    gallery_ui: GalleryUiState,
    gen3_hub_ui: gen3_hub::Gen3HubUiState,
    title_backdrop: Option<ResolvedGimAsset>,
    title_logo: Option<ResolvedGimAsset>,
    pub(crate) resolved_ui_skin: Option<crate::ui_skin::ResolvedUiSkin>,
    pub(crate) ui_skin_textures_uploaded: bool,
    ui_sfx_cache: HashMap<UiSfxKind, Option<DecodedAudio>>,
    audio_volumes_synced: bool,
    pub elapsed_secs: f32,
    pub choice_hit_rects: Vec<UiHitRect>,
    pub backlog_hit_rects: Vec<UiHitRect>,
    pub hud_hit_rects: Vec<TouchHudHitRect>,
    pub last_viewport: ViewportRect,
    pub toast_message: Option<(String, f32)>,
    pub show_touch_hud: bool,
    /// Optional safe-area top inset in physical pixels forwarded to `push_mobile_touch_hud_ui_with_inset`.
    pub touch_hud_top_inset_px: f32,
    pub inventory_open: bool,
    /// Optional GPU texture key rendered full-bleed inside `480×272` when an external
    /// PMF video bridge is actively presenting decoded cutscene frames.
    pub active_video_frame_key: Option<String>,
    /// True while an active external cutscene decoder is buffering before frame 0 arrives.
    pub movie_loading: bool,
    compositor_cache_dirty: bool,
    ui_skin_cache_dirty: bool,
    /// Set `true` across hard scene resets (`NewGame`, `Load`, `FlowchartJump`, disc swap, title)
    /// so `ogw-gfx` invalidates any cached previous-scene transition snapshot.
    pub transition_snapshot_dirty: bool,
    /// Active confirmation dialog `(action, selected_confirm)`.
    pub pending_confirm: Option<(PendingConfirmAction, bool)>,
    /// Backlog entry index whose voice clip is currently replaying, if any.
    pub backlog_playing_entry: Option<usize>,
    /// Tracks whether Gallery Music/Movie playback replaced story BGM while opened from `InGame`.
    gallery_bgm_override_active: bool,
    /// Last uploaded `(asset_path, key_suffix)` for each pre-composited multi-layer portrait slot.
    portrait_gpu_keys: HashMap<u16, (String, String)>,
    /// Cached resolved Flowchart `(node_count, edge_count, edges)` indices.
    flowchart_edges_cache: Option<FlowchartEdgesCache>,
    /// Monotonic generation bumped on save/overwrite/delete/disc-swap so same-second saves refresh thumbnails.
    slot_thumb_cache_gen: u64,
    /// Cached Save/Load slot metadata lists invalidated on save/delete/open/disc-switch.
    cached_save_slots: Option<Vec<SaveSlotInfo>>,
    /// Cached Quick Save metadata (`None` = dirty, `Some(None)` = empty, `Some(Some(info))` = present).
    cached_quicksave_info: Option<Option<SaveSlotInfo>>,
    /// Cached result of `save_manager.has_any_save(SAVE_SLOT_COUNT)`.
    cached_has_any_save: Option<bool>,
    /// Cached decoded `160×90` PNG thumbnails keyed by UI slot row (`0` = quicksave, `1..=11` = slots).
    /// `None` negative-caches missing or unreadable PNGs so disk I/O isn't retried every frame.
    slot_thumb_cache: HashMap<usize, (u64, u64, Option<DecodedRgbaImage>)>,
    /// Tracks which `(saved_at_unix, cache_gen)` thumbnail is currently uploaded at `save_thumb_{row_idx}`.
    slot_thumb_gpu_uploaded: HashMap<usize, (u64, u64)>,
    /// Pending debounced `settings.json` write countdown in seconds.
    settings_save_dirty_secs: Option<f32>,
    /// Most recently captured `160×90` in-game RGBA frame (updated from GPU when available).
    last_ingame_thumb: Option<Vec<u8>>,
    /// True when `last_ingame_thumb` came from live GPU readback rather than software fallback.
    last_ingame_thumb_from_gpu: bool,
    /// Set to `true` when the user selects "Game Library" from the native Title Screen.
    return_to_library_requested: bool,
    /// Pending HUD-free Free Photo Studio PNG capture request (consumed by platform renderer).
    free_photo_snap_requested: bool,
    /// Saved `free_photo.hud_hidden` state restored after capturing a HUD-free photo snap.
    free_photo_snap_prev_hud_hidden: Option<bool>,
}

impl VnPlayerCore {
    /// Opens a shared VN player core over a [`MultiDiscMount`] (1 or more discs),
    /// loading and applying shared `system.json` and `settings.json` automatically.
    pub fn open(
        mount: MultiDiscMount,
        start_script: Option<&str>,
        save_dir: Option<&PathBuf>,
        show_touch_hud: bool,
    ) -> Result<Self> {
        Self::open_with_diagnostics(
            mount,
            start_script,
            save_dir,
            show_touch_hud,
            crate::DiagnosticConfig::from_env(),
        )
    }

    /// Applies the platform's log configuration before loading the entry script.
    pub fn open_with_diagnostics(
        mount: MultiDiscMount,
        start_script: Option<&str>,
        save_dir: Option<&PathBuf>,
        show_touch_hud: bool,
        config: crate::DiagnosticConfig,
    ) -> Result<Self> {
        let series_id = mount.logical_series_id().to_string();
        let mut runtime =
            SceneRuntime::open_multi_disc_with_diagnostics(mount, start_script, config)?;
        let save_manager = match save_dir {
            Some(dir) => SaveManager::new(dir),
            None => SaveManager::default_for_series(&series_id),
        };
        let system_save = save_manager
            .load_or_init_system_save(&series_id)
            .unwrap_or_else(|_| SystemSave::new(&series_id));
        let settings = save_manager.load_or_default_settings();
        runtime.apply_system_save(&system_save);
        runtime.apply_settings(&settings);
        runtime.set_allow_png_overrides(settings.allow_loose_hd_packs);

        let font = JapaneseFont::load_preferred_with_style(
            settings.custom_font_path.as_deref().map(Path::new),
            settings.font_style,
        );
        let glyph_atlas = GlyphAtlas::new(font);

        let mut core = Self {
            debug_overlay_visible: false,
            visual_debug_bounds_visible: false,
            last_visual_qa_flag_codes: Vec::new(),
            diagnostic_dump_requested: false,
            frame_ms: 0.0,
            runtime,
            save_manager,
            system_save,
            settings,
            glyph_atlas,
            overlay_mode: PlayerOverlayMode::InGame,
            return_mode: PlayerOverlayMode::TitleMenu,
            title_selected: 0,
            load_slot_selected: 0,
            settings_selected: 0,
            flowchart: None,
            flowchart_selected: 0,
            flowchart_scroll: (0.0, 0.0),
            flowchart_search_query: String::new(),
            gallery_catalog: None,
            gen3_free_photo_catalog: None,
            gen3_sns_catalog: None,
            gallery_ui: GalleryUiState::default(),
            gen3_hub_ui: gen3_hub::Gen3HubUiState::default(),
            title_backdrop: None,
            title_logo: None,
            resolved_ui_skin: None,
            ui_skin_textures_uploaded: false,
            ui_sfx_cache: HashMap::new(),
            audio_volumes_synced: false,
            elapsed_secs: 0.0,
            choice_hit_rects: Vec::new(),
            backlog_hit_rects: Vec::new(),
            hud_hit_rects: Vec::new(),
            last_viewport: ViewportRect::fit_aspect(1280, 720),
            toast_message: None,
            show_touch_hud,
            touch_hud_top_inset_px: 0.0,
            inventory_open: false,
            active_video_frame_key: None,
            movie_loading: false,
            compositor_cache_dirty: false,
            ui_skin_cache_dirty: false,
            transition_snapshot_dirty: false,
            pending_confirm: None,
            backlog_playing_entry: None,
            gallery_bgm_override_active: false,
            portrait_gpu_keys: HashMap::new(),
            flowchart_edges_cache: None,
            slot_thumb_cache_gen: 0,
            cached_save_slots: None,
            cached_quicksave_info: None,
            cached_has_any_save: None,
            slot_thumb_cache: HashMap::new(),
            slot_thumb_gpu_uploaded: HashMap::new(),
            settings_save_dirty_secs: None,
            last_ingame_thumb: None,
            last_ingame_thumb_from_gpu: false,
            return_to_library_requested: false,
            free_photo_snap_requested: false,
            free_photo_snap_prev_hud_hidden: None,
        };
        core.reload_title_assets();
        Ok(core)
    }

    /// The platform consumes the request after rendering so it can attach a GPU capture.
    pub fn take_diagnostic_dump_request(&mut self) -> bool {
        std::mem::take(&mut self.diagnostic_dump_requested)
    }

    /// Returns `true` once if the user chose "Game Library" on the native Title Screen.
    pub fn take_return_to_library_request(&mut self) -> bool {
        std::mem::take(&mut self.return_to_library_requested)
    }

    /// Captures the most recently rendered post-effect GPU frame into a `160×90` RGBA thumbnail
    /// for crisp Save Slot PNG persistence, falling back to `scene_rt` if unavailable.
    pub fn refresh_gpu_thumbnail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &SceneCompositor,
    ) {
        let captured = compositor
            .capture_post_effect_thumbnail_rgba(device, queue, SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT)
            .or_else(|| {
                compositor.capture_last_scene_thumbnail_rgba(
                    device,
                    queue,
                    self.last_viewport,
                    SAVE_THUMB_WIDTH,
                    SAVE_THUMB_HEIGHT,
                )
            });
        if let Some(rgba) = captured {
            self.last_ingame_thumb = Some(rgba);
            self.last_ingame_thumb_from_gpu = true;
        }
    }

    /// Updates the cached `160×90` live in-game RGBA thumbnail (e.g. from GPU offscreen capture).
    pub fn set_captured_ingame_thumbnail(&mut self, rgba_160x90: Vec<u8>) {
        if rgba_160x90.len() == (SAVE_THUMB_WIDTH as usize * SAVE_THUMB_HEIGHT as usize * 4) {
            self.last_ingame_thumb = Some(rgba_160x90);
            self.last_ingame_thumb_from_gpu = true;
        }
    }

    fn reset_player_transient_visual_state(&mut self) {
        self.active_video_frame_key = None;
        self.movie_loading = false;
        self.gallery_ui.return_to_movie_theater = false;
        self.gallery_bgm_override_active = false;
        self.backlog_playing_entry = None;
        self.pending_confirm = None;
        self.inventory_open = false;
        self.portrait_gpu_keys.clear();
        self.choice_hit_rects.clear();
        self.backlog_hit_rects.clear();
        self.hud_hit_rects.clear();
        self.last_ingame_thumb = None;
        self.last_ingame_thumb_from_gpu = false;
        self.transition_snapshot_dirty = true;
        self.gen3_hub_ui.invalidate_cache();
    }

    pub(super) fn invalidate_save_slot_cache(&mut self) {
        self.cached_save_slots = None;
        self.cached_quicksave_info = None;
        self.cached_has_any_save = None;
    }

    pub(super) fn ensure_save_slots_cached(&mut self) {
        if self.cached_save_slots.is_none() {
            self.cached_save_slots = Some(self.save_manager.list_slots(SAVE_SLOT_COUNT));
        }
        if self.cached_quicksave_info.is_none() {
            self.cached_quicksave_info = Some(self.save_manager.quicksave_info());
        }
    }

    pub(super) fn has_any_save_cached(&mut self) -> bool {
        if let Some(cached) = self.cached_has_any_save {
            return cached;
        }
        let has = self.save_manager.has_any_save(SAVE_SLOT_COUNT);
        self.cached_has_any_save = Some(has);
        has
    }

    fn invalidate_slot_thumb_row(&mut self, row_idx: usize) {
        self.slot_thumb_cache_gen = self.slot_thumb_cache_gen.wrapping_add(1);
        self.slot_thumb_cache.remove(&row_idx);
        self.slot_thumb_gpu_uploaded.remove(&row_idx);
        self.invalidate_save_slot_cache();
    }

    fn reload_title_assets(&mut self) {
        let mut backdrop = self.runtime.host_mut().resolve_title_backdrop_asset();
        pre_crop_title_backdrop(&mut backdrop);
        self.title_backdrop = backdrop;
        self.title_logo = self.runtime.host_mut().resolve_title_logo_asset();
        let upscale_cfg = self.settings.ui_upscale_config();
        self.resolved_ui_skin = Some(crate::ui_skin::UiSkinResolver::load_for_host_with_config(
            self.runtime.host_mut(),
            &upscale_cfg,
        ));
        self.ui_skin_textures_uploaded = false;
        self.ui_sfx_cache.clear();
        self.flowchart = None;
        self.flowchart_edges_cache = None;
        self.gallery_catalog = None;
        self.gen3_free_photo_catalog = None;
        self.gen3_sns_catalog = None;
        self.gallery_ui = GalleryUiState::default();
        self.gen3_hub_ui.invalidate_cache();
        self.cached_has_any_save = None;
    }

    /// Reloads the native UI skin using the active `UserSettings::ui_upscale_config()` and marks
    /// only the `ui_skin/` GPU texture cache entries dirty so updated skin textures are
    /// re-uploaded next frame without evicting scene textures, portraits, or render targets.
    pub fn reload_ui_skin(&mut self) {
        let upscale_cfg = self.settings.ui_upscale_config();
        self.resolved_ui_skin = Some(crate::ui_skin::UiSkinResolver::load_for_host_with_config(
            self.runtime.host_mut(),
            &upscale_cfg,
        ));
        self.ui_skin_textures_uploaded = false;
        self.ui_skin_cache_dirty = true;
    }

    /// Returns the active [`ogw_gfx::UiUpscaleConfig`] derived from `self.settings`.
    pub fn ui_upscale_config(&self) -> ogw_gfx::UiUpscaleConfig {
        self.settings.ui_upscale_config()
    }

    /// Returns the active [`ogw_gfx::UiRenderStyle`] based on `settings.modern_ui` and the loaded native UI skin.
    pub fn active_ui_render_style(&self) -> ogw_gfx::UiRenderStyle<'_> {
        ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref())
    }

    /// Returns `true` when OpenGuyzware's opt-in procedural Modern UI is active (`false` = Legacy Native Game UI).
    pub fn is_modern_ui(&self) -> bool {
        self.settings.modern_ui
    }

    /// Switches between Legacy Native Game UI (`false`) and Modern OpenGuyzware UI (`true`), persisting `settings.json`.
    pub fn set_modern_ui(&mut self, enabled: bool) {
        self.settings.modern_ui = enabled;
        self.persist_settings();
    }

    /// Switches the preferred system Japanese font style (`VN Rounded`, `Sharp Gothic`, `Mincho`),
    /// reloading the glyph atlas immediately when no custom font file override is active.
    pub fn set_font_style(&mut self, style: FontStylePreference) {
        self.settings.font_style = style;
        if self.settings.custom_font_path.is_none() {
            self.glyph_atlas
                .set_font(JapaneseFont::discover_system_for_style(style));
        }
        self.persist_settings();
        self.notify(format!("Font style: {}", style.label()));
    }

    /// Enables or disables pure-Rust PC-recomp upscaling for Legacy UI textures.
    pub fn set_recomp_ui_upscale(&mut self, enabled: bool) {
        let method = if enabled {
            ogw_gfx::UiUpscaleMethod::Auto
        } else {
            ogw_gfx::UiUpscaleMethod::None
        };
        self.settings.set_ui_upscale_method(method);
        self.reload_ui_skin();
        self.persist_settings();
        self.notify(if enabled {
            "UI Upscale (2x Recomp): ON"
        } else {
            "UI Upscale (2x Recomp): OFF (Native 1x)"
        });
    }

    /// Switches the Legacy UI texture upscaling method, reloads the UI skin, and persists settings.
    pub fn set_ui_upscale_method(&mut self, method: ogw_gfx::UiUpscaleMethod) {
        self.settings.set_ui_upscale_method(method);
        self.reload_ui_skin();
        self.persist_settings();
        self.notify(format!("UI Texture Upscale: {}", method.label()));
    }

    /// Sets the algorithmic Legacy UI upscale factor (`1..=4`), reloads the UI skin, and persists settings.
    pub fn set_ui_upscale_scale(&mut self, scale: u8) {
        let clamped = scale.clamp(1, 4);
        self.settings.ui_upscale_scale = clamped;
        self.reload_ui_skin();
        self.persist_settings();
        self.notify(if clamped <= 1 {
            "UI Upscale Scale: 1x (Off)".to_string()
        } else {
            format!("UI Upscale Scale: {clamped}x")
        });
    }

    /// Enables or disables loading loose HD UI and scene PNG replacement packs from override dirs,
    /// reloads the UI skin, clears texture caches when toggled, and persists settings.
    pub fn set_allow_loose_hd_packs(&mut self, allow: bool) {
        self.settings.allow_loose_hd_packs = allow;
        self.runtime.set_allow_png_overrides(allow);
        self.reload_ui_skin();
        self.compositor_cache_dirty = true;
        self.persist_settings();
        self.notify(if allow {
            "Loose HD UI Packs: ON"
        } else {
            "Loose HD UI Packs: OFF"
        });
    }

    /// Applies a full [`ogw_gfx::UiUpscaleConfig`] snapshot, syncing loose PNG overrides,
    /// reloading the UI skin, and optionally persisting to `settings.json`.
    pub fn apply_ui_upscale_config(&mut self, cfg: ogw_gfx::UiUpscaleConfig, persist: bool) {
        let sanitized = cfg.sanitized();
        let method = if sanitized.enabled {
            sanitized.method
        } else {
            ogw_gfx::UiUpscaleMethod::None
        };
        self.settings.set_ui_upscale_method(method);
        self.settings.ui_upscale_scale = sanitized.target_scale;
        self.settings.allow_loose_hd_packs = sanitized.allow_loose_hd_packs;
        self.runtime
            .set_allow_png_overrides(sanitized.allow_loose_hd_packs);
        self.reload_ui_skin();
        self.compositor_cache_dirty = true;
        if persist {
            self.persist_settings();
        }
    }

    /// Returns the active GPU scene sharpening / upscaling filter.
    pub fn scene_upscale_filter(&self) -> ogw_gfx::SceneUpscaleFilter {
        self.settings.scene_upscale_filter
    }

    /// Returns the active GPU scene sharpening strength (`0.0..=1.0`).
    pub fn scene_upscale_strength(&self) -> f32 {
        self.settings.scene_upscale_strength
    }

    /// Sets the GPU scene sharpening / upscaling filter, persists settings, and shows a toast.
    pub fn set_scene_upscale_filter(&mut self, filter: ogw_gfx::SceneUpscaleFilter) {
        self.settings.scene_upscale_filter = filter;
        self.persist_settings();
        self.notify(format!("Scene GPU Sharpen: {}", filter.label()));
    }

    /// Sets the GPU scene sharpening strength (clamped to `0.0..=1.0`), persists settings, and shows a toast.
    pub fn set_scene_upscale_strength(&mut self, strength: f32) {
        let clamped = if strength.is_finite() {
            strength.clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.settings.scene_upscale_strength = clamped;
        self.persist_settings();
        self.notify(format!(
            "Scene Sharpen Strength: {}%",
            (clamped * 100.0).round() as u32
        ));
    }

    /// Applies GPU scene sharpening filter & strength (e.g. from CLI launch overrides),
    /// optionally persisting to `settings.json`.
    pub fn apply_scene_upscale_settings(
        &mut self,
        filter: ogw_gfx::SceneUpscaleFilter,
        strength: f32,
        persist: bool,
    ) {
        self.settings.scene_upscale_filter = filter;
        self.settings.scene_upscale_strength = if strength.is_finite() {
            strength.clamp(0.0, 1.0)
        } else {
            0.5
        };
        if persist {
            self.persist_settings();
        }
    }

    /// Loads or resets the active font (e.g. from `--font` CLI flag or Settings).
    pub fn set_custom_font(
        &mut self,
        font_path: Option<&Path>,
        persist: bool,
    ) -> std::result::Result<(), String> {
        match font_path {
            Some(path) => {
                let loaded = JapaneseFont::from_file(path)?;
                self.glyph_atlas.set_font(loaded);
                self.settings.custom_font_path = Some(path.display().to_string());
                if persist {
                    self.persist_settings();
                }
                self.notify(format!(
                    "Loaded font: {}",
                    path.file_name()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.display().to_string())
                ));
                Ok(())
            }
            None => {
                self.glyph_atlas
                    .set_font(JapaneseFont::discover_system_for_style(
                        self.settings.font_style,
                    ));
                self.settings.custom_font_path = None;
                if persist {
                    self.persist_settings();
                }
                self.notify("Font reset to system default");
                Ok(())
            }
        }
    }

    /// Transitions into the native Title Screen & Main Menu overlay.
    pub fn enter_title_screen(&mut self, audio: &mut impl AudioOutputBackend) {
        self.flush_pending_settings_save();
        self.persist_system_save();
        audio.stop_bgm_faded(0, 220);
        audio.stop_bgm_faded(1, 220);
        audio.stop_all_se_faded(120);
        audio.stop_voice();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        if *self.runtime.block() == crate::scene::RuntimeBlock::Halted {
            self.runtime
                .host_mut()
                .state
                .gen3
                .reset_transient_for_script();
        }
        self.reset_player_transient_visual_state();
        self.cached_has_any_save = None;
        self.toast_message = None;
        self.overlay_mode = PlayerOverlayMode::TitleMenu;
        self.title_selected = 0;
        self.runtime.ui_hidden = false;
        self.runtime.backlog_open = false;
    }

    /// Opens the interactive Route Flowchart viewer (extracting the graph lazily on first open).
    pub fn open_flowchart(&mut self, return_mode: PlayerOverlayMode) {
        self.flush_pending_settings_save();
        self.persist_system_save();
        self.ensure_flowchart_loaded();
        self.toast_message = None;
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::Flowchart;
        self.scroll_flowchart_to_selected();
    }

    /// Opens the Extras / Gallery Hub (indexing CGs, BGM, commentary, movies, & Toradora extras lazily).
    pub fn open_gallery(&mut self, return_mode: PlayerOverlayMode) {
        self.flush_pending_settings_save();
        self.persist_system_save();
        self.ensure_gallery_loaded();
        self.toast_message = None;
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::Gallery;
        self.gallery_ui.cg_fullscreen = None;
        self.gallery_ui.return_to_movie_theater = false;
    }

    /// Opens the native Settings overlay (`settings.json`).
    pub fn open_settings(&mut self, return_mode: PlayerOverlayMode) {
        self.toast_message = None;
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::Settings;
        self.settings_selected = 0;
    }

    /// Opens the native Save Slot overlay (`Quick Save` + Slots `1..=11` with live thumbnails).
    pub fn open_save_slot_overlay(&mut self, return_mode: PlayerOverlayMode) {
        self.flush_pending_settings_save();
        self.invalidate_save_slot_cache();
        if self.overlay_mode == PlayerOverlayMode::InGame && !self.last_ingame_thumb_from_gpu {
            self.last_ingame_thumb = Some(self.runtime.capture_thumbnail_rgba());
        }
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::SaveSlot;
        self.load_slot_selected = 1; // Default highlight to Slot 1 for saving
    }

    /// Opens the native Load Slot overlay (`Quick Save` + Slots `1..=11` with live thumbnails).
    pub fn open_load_slot_overlay(&mut self, return_mode: PlayerOverlayMode) {
        self.flush_pending_settings_save();
        self.invalidate_save_slot_cache();
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::LoadSlot;
        self.load_slot_selected = 0;
    }

    pub fn ensure_flowchart_loaded(&mut self) -> &FlowchartGraph {
        if self.flowchart.is_none() {
            let graph = FlowchartGraph::extract_from_host(self.runtime.host_mut());
            self.flowchart_selected = 0;
            self.flowchart_scroll = (0.0, 0.0);
            self.flowchart_edges_cache = None;
            self.flowchart = Some(graph);
        }
        self.flowchart.as_ref().unwrap()
    }

    pub fn ensure_gallery_loaded(&mut self) -> &GalleryCatalog {
        if self.gallery_catalog.is_none() {
            let cat = self.runtime.host_mut().build_gallery_catalog();
            self.gallery_catalog = Some(cat);
        }
        self.ensure_gen3_catalogs_loaded();
        self.gallery_catalog.as_ref().unwrap()
    }

    fn play_ui_sfx(&mut self, kind: UiSfxKind, audio: &mut (impl AudioOutputBackend + ?Sized)) {
        if !self.audio_volumes_synced {
            self.sync_audio_settings(audio);
        }
        if !self.ui_sfx_cache.contains_key(&kind) {
            let decoded = self.runtime.host_mut().decode_ui_sfx_asset(kind);
            self.ui_sfx_cache.insert(kind, decoded);
        }
        if let Some(Some(ref decoded)) = self.ui_sfx_cache.get(&kind) {
            let _ = audio.play_se(decoded.clone(), 0.85);
        }
    }
}

pub(super) fn pre_crop_title_backdrop(backdrop: &mut Option<ResolvedGimAsset>) {
    let Some(ref mut bg) = backdrop else {
        return;
    };
    let Some(img) = bg.layers.first() else {
        return;
    };
    if img.width != 512 || img.height != 272 {
        return;
    }
    const CROP_W: usize = 480;
    const SRC_W: usize = 512;
    const H: usize = 272;
    let mut cropped = Vec::with_capacity(CROP_W * H * 4);
    for y in 0..H {
        let start = y * SRC_W * 4;
        cropped.extend_from_slice(&img.rgba[start..start + CROP_W * 4]);
    }
    let mut layers = (*bg.layers).clone();
    layers[0] = ogw_gfx::DecodedGim {
        width: CROP_W as u32,
        height: H as u32,
        rgba: cropped,
        pixel_format: img.pixel_format,
        swizzled: img.swizzled,
        file_info: img.file_info.clone(),
    };
    bg.layers = Arc::new(layers);
}

pub(super) fn ui_render_style_for<'a>(
    settings: &UserSettings,
    resolved: Option<&'a crate::ui_skin::ResolvedUiSkin>,
) -> ogw_gfx::UiRenderStyle<'a> {
    if settings.modern_ui {
        ogw_gfx::UiRenderStyle::modern()
    } else {
        ogw_gfx::UiRenderStyle::legacy(resolved.map(|r| &r.skin))
    }
}
