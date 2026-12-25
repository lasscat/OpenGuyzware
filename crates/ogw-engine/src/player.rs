use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_audio::DecodedAudio;
use ogw_gfx::{
    compose_phyre_scene_commands, mat4_from_offset_yaw_scale, mat4_mul,
    push_backlog_overlay_interactive, push_banner_ui, push_banner_ui_at, push_cg_fullscreen_ui,
    push_cg_gallery_grid_ui, push_choice_menu_ui, push_confirm_dialog_ui,
    push_dialogue_box_ui_with_options, push_flowchart_overlay_ui, push_gallery_header_ui,
    push_mobile_touch_hud_ui_with_inset, push_movie_handoff_ui, push_movie_theater_ui,
    push_mp_topic_menu_ui, push_music_gallery_ui, push_ois_choice_ui, push_ois_hit_indicator_ui,
    push_oreimo_document_ui, push_panel_box, push_save_load_slot_overlay_v2,
    push_settings_overlay_ui, push_title_screen_ui, push_toradora_clock_hud_ui,
    push_toradora_extras_list_ui, push_toradora_hud_ui, push_tsukkomi_hud, BacklogEntryView,
    BlendMode, CameraTransform, CgCardView, CgFullscreenView, ChoiceButtonView, ConfirmDialogView,
    DecodedRgbaImage, DialogueBoxView, DrawCommand, FlowchartEdgeView, FlowchartNodeView,
    FlowchartOverlayView, GalleryListItemView, GlyphAtlas, InventoryItemView, JapaneseFont,
    LoadSlotRowView, MeshCommand, MobileTouchHudView, MpTopicItemView, MpTopicMenuView,
    MpTopicOptionView, MusicDeckView, OisChoiceButtonView, OreimoDocumentView, PhyreRenderOptions,
    PhyreScenePart, PhyreSubmesh, QuadCommand, SaveSlotCardExtras, SceneCompositor,
    SettingsRowView, TextRenderOptions, TextureRef, TitleMenuItemView, TitleScreenView,
    ToradoraClockView, ToradoraHudView, TouchHudButton, TouchHudHitRect, TownMapPinView,
    TsukkomiHudView, UiHitRect, ViewportRect, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C,
    HIT_ACTION_D, HIT_ACTION_E, HIT_ACTION_F, HIT_BACK, HIT_CONFIRM_CANCEL, HIT_CONFIRM_OK,
    HIT_DELETE_BASE, HIT_SUBTAB_BASE, HIT_TAB_BASE, SETTINGS_SLIDER_W, SETTINGS_SLIDER_X,
    VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_live2d::BlendMode as Live2dBlendMode;
use ogw_motionportrait::{Fgeo2Geometry, MotionPortraitInstance, FGEO2_SOLID_TEXTURE_KEY};
use ogw_script::LayerSlot;
use ogw_vfs::MultiDiscMount;

use crate::assets::{DecodedTextureMap, Gen3PhyrePartRole, ResolvedGimAsset, UiSfxKind};
use crate::fingerprint::Result;
use crate::flowchart::{FlowchartGraph, FlowchartNodeKind};
use crate::gallery::GalleryCatalog;
use crate::portrait::MotionPortraitActor;
use crate::profile::{lookup_known_game, PortraitActor};
use crate::save::{
    format_play_time, format_saved_timestamp, OreimoDocumentKind, SaveManager, SystemSave,
    SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH,
};
use crate::scene::{
    background_layer_slots, foreground_layer_slots, layer_renders_behind_portraits,
    layer_source_uv, AudioCue, RuntimeBlock, SceneRuntime,
};
use crate::settings::UserSettings;

/// Platform-agnostic multi-channel VN audio output backend implemented by
/// `ogw-desktop` (`rodio`) and `ogw-android` (NDK AAudio / software mixer).
pub trait AudioOutputBackend {
    fn play_bgm(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
    ) -> std::result::Result<(), String>;
    fn stop_bgm(&mut self, channel: u8);
    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> std::result::Result<(), String>;
    fn stop_all_se(&mut self);
    fn play_voice(&mut self, decoded: DecodedAudio) -> std::result::Result<(), String>;
    fn stop_voice(&mut self);
    fn stop_vn_all(&mut self);
    fn current_voice_rms(&self) -> f32;
    fn is_voice_playing(&self) -> bool;

    /// Updates independent channel volume multipliers (`0.0..=1.0`) from `settings.json`.
    fn set_channel_volumes(&mut self, _master: f32, _bgm: f32, _se: f32, _voice: f32) {}

    /// Starts BGM with an optional fade-in duration (defaults to immediate [`Self::play_bgm`]).
    fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        _fade_in_ms: u32,
    ) -> std::result::Result<(), String> {
        self.play_bgm(channel, decoded, volume)
    }

    /// Stops BGM with an optional fade-out duration (defaults to immediate [`Self::stop_bgm`]).
    fn stop_bgm_faded(&mut self, channel: u8, _fade_out_ms: u32) {
        self.stop_bgm(channel);
    }

    /// Stops all active sound effects with an optional fade-out (defaults to [`Self::stop_all_se`]).
    fn stop_all_se_faded(&mut self, _fade_out_ms: u32) {
        self.stop_all_se();
    }

    /// Plays a voice clip with a per-clip volume multiplier (defaults to [`Self::play_voice`]).
    fn play_voice_with_volume(
        &mut self,
        decoded: DecodedAudio,
        _volume: f32,
    ) -> std::result::Result<(), String> {
        self.play_voice(decoded)
    }

    /// Advances backend-managed audio fades each frame.
    fn tick_audio(&mut self, _dt_seconds: f32) {}

    /// Toggles loop mode on a BGM channel (used by the Gallery Music & Commentary Player).
    fn set_bgm_looping(&mut self, _channel: u8, _looping: bool) {}
    fn is_bgm_looping(&self, _channel: u8) -> bool {
        true
    }
    fn is_bgm_playing(&self, _channel: u8) -> bool {
        false
    }
    fn is_bgm_paused(&self, _channel: u8) -> bool {
        false
    }
    fn toggle_bgm_pause(&mut self, _channel: u8) {}
    /// Returns `(elapsed_seconds, total_duration_seconds)` for the active BGM channel, if any.
    fn bgm_playback_progress(&self, _channel: u8) -> Option<(f64, f64)> {
        None
    }
}

/// Null audio backend useful for headless tests and platforms without audio output.
#[derive(Debug)]
pub struct NullAudioBackend {
    pub bgm_started: usize,
    pub se_started: usize,
    pub voice_started: usize,
    pub stopped_all: usize,
    pub master_volume: f32,
    pub bgm_volume: f32,
    pub se_volume: f32,
    pub voice_volume: f32,
    pub bgm_looping: [bool; 2],
    pub bgm_playing: [bool; 2],
    pub bgm_paused: [bool; 2],
    pub bgm_duration_secs: [f64; 2],
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        Self {
            bgm_started: 0,
            se_started: 0,
            voice_started: 0,
            stopped_all: 0,
            master_volume: 0.85,
            bgm_volume: 0.80,
            se_volume: 0.90,
            voice_volume: 1.0,
            bgm_looping: [true, true],
            bgm_playing: [false, false],
            bgm_paused: [false, false],
            bgm_duration_secs: [0.0, 0.0],
        }
    }
}

impl AudioOutputBackend for NullAudioBackend {
    fn play_bgm(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        _volume: f32,
    ) -> std::result::Result<(), String> {
        let idx = usize::from(channel.min(1));
        self.bgm_started += 1;
        self.bgm_playing[idx] = true;
        self.bgm_paused[idx] = false;
        self.bgm_duration_secs[idx] = decoded.info.duration_seconds();
        Ok(())
    }

    fn stop_bgm(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] = false;
        self.bgm_paused[idx] = false;
    }

    fn play_se(&mut self, _decoded: DecodedAudio, _volume: f32) -> std::result::Result<(), String> {
        self.se_started += 1;
        Ok(())
    }

    fn stop_all_se(&mut self) {}

    fn play_voice(&mut self, _decoded: DecodedAudio) -> std::result::Result<(), String> {
        self.voice_started += 1;
        Ok(())
    }

    fn stop_voice(&mut self) {}

    fn stop_vn_all(&mut self) {
        self.stopped_all += 1;
        self.bgm_playing = [false, false];
        self.bgm_paused = [false, false];
    }

    fn current_voice_rms(&self) -> f32 {
        0.0
    }

    fn is_voice_playing(&self) -> bool {
        false
    }

    fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        self.master_volume = master;
        self.bgm_volume = bgm;
        self.se_volume = se;
        self.voice_volume = voice;
    }

    fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        self.bgm_looping[usize::from(channel.min(1))] = looping;
    }

    fn is_bgm_looping(&self, channel: u8) -> bool {
        self.bgm_looping[usize::from(channel.min(1))]
    }

    fn is_bgm_playing(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] && !self.bgm_paused[idx]
    }

    fn is_bgm_paused(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] && self.bgm_paused[idx]
    }

    fn toggle_bgm_pause(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if self.bgm_playing[idx] {
            self.bgm_paused[idx] = !self.bgm_paused[idx];
        }
    }

    fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        let idx = usize::from(channel.min(1));
        if self.bgm_playing[idx] {
            Some((0.0, self.bgm_duration_secs[idx]))
        } else {
            None
        }
    }
}

/// Platform-independent player action shared across keyboard, gamepad, and mobile touch gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerAction {
    ToggleDebugOverlay,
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
}

/// Total numbered save slots (`slot_00.json`..`slot_10.json`) alongside Quick Save (row `0`).
pub const SAVE_SLOT_COUNT: usize = 11;
/// Total Save/Load overlay rows (`0` = Quick Save, `1..=11` = numbered slots `1..=11`).
pub const SAVE_TOTAL_ROWS: usize = SAVE_SLOT_COUNT + 1;

const SETTINGS_ROW_COUNT: usize = 14;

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
}

/// Active sub-tab inside the Toradora Extras tab (`card.dat`, `albumvoice.dat`, `clock.dat`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToradoraExtraTab {
    CardAlbum,
    VoiceGallery,
    MpClock,
}

/// Dispatches all queued `AudioCue`s from `SceneRuntime` into any [`AudioOutputBackend`].
pub fn dispatch_audio_cues(runtime: &mut SceneRuntime, audio: &mut impl AudioOutputBackend) {
    use crate::{DiagnosticCategory::Audio, DiagnosticSeverity};
    for cue in runtime.drain_audio_cues() {
        let result = match &cue {
            AudioCue::PlayBgm {
                channel, track_id, ..
            } => runtime.host().decode_bgm(*channel, *track_id),
            AudioCue::PlaySe { se_id, .. } => runtime.host_mut().decode_se(*se_id),
            AudioCue::PlayVoice { voice_id, .. } => runtime.host().decode_voice(*voice_id),
            AudioCue::PlayNamedBgm { path, .. } => runtime.host_mut().decode_named_bgm(path),
            AudioCue::PlayNamedSe { path, .. } => runtime.host_mut().decode_named_se(path),
            AudioCue::PlayNamedVoice { path, .. } => runtime.host_mut().decode_named_voice(path),
            AudioCue::StopBgm { channel, fade_ms } => {
                if let Some(slot) = runtime
                    .host_mut()
                    .state
                    .active_bgm_label
                    .get_mut(usize::from(*channel))
                {
                    *slot = None;
                }
                audio.stop_bgm_faded(*channel, *fade_ms);
                continue;
            }
            AudioCue::StopSe { fade_ms } => {
                audio.stop_all_se_faded(*fade_ms);
                continue;
            }
            AudioCue::StopVoice => {
                runtime.host_mut().state.active_voice_label = None;
                audio.stop_voice();
                continue;
            }
        };
        // Construct labels only on failure. Debug-printing a full voice cue would
        // include its entire lip-sync envelope.
        let label = || match &cue {
            AudioCue::PlayBgm {
                channel, track_id, ..
            } => format!("BGM ch={channel} track={track_id}"),
            AudioCue::PlaySe { se_id, .. } => format!("SE #{se_id}"),
            AudioCue::PlayVoice { voice_id, .. } => format!("Voice bank clip #{voice_id}"),
            AudioCue::PlayNamedBgm { path, .. } => format!("BGM {path}"),
            AudioCue::PlayNamedSe { path, .. } => format!("SE {path}"),
            AudioCue::PlayNamedVoice { path, .. } => format!("Voice {path}"),
            _ => unreachable!(),
        };
        let track = match result {
            Ok(Some(track)) => track,
            Ok(None) => {
                // On `CpkAno` (*Anohana*), silent ellipsis-only lines (e.g. `"「…………」"`)
                // occasionally carry sequential unrecorded voice tags absent from `VOICE.acb`.
                let silent_ano_voice = runtime.host().generation()
                    == ogw_vfs::EngineGeneration::CpkAno
                    && matches!(cue, AudioCue::PlayNamedVoice { .. })
                    && runtime
                        .state()
                        .dialogue
                        .as_ref()
                        .is_some_and(|d| crate::scene::is_silence_only_dialogue(&d.line));
                if silent_ano_voice {
                    continue;
                }
                let bank = if runtime.host().generation() == ogw_vfs::EngineGeneration::CpkAno
                    && !matches!(cue, AudioCue::PlayNamedSe { .. })
                {
                    " in ACB/AWB"
                } else {
                    ""
                };
                runtime.diagnostics_mut().emit(
                    DiagnosticSeverity::Warn,
                    Audio,
                    "missing_asset",
                    format!("{} not found{bank}", label()),
                );
                continue;
            }
            Err(err) => {
                runtime.diagnostics_mut().emit(
                    DiagnosticSeverity::Error,
                    Audio,
                    "audio_decode",
                    format!("{} decode failed: {err}", label()),
                );
                continue;
            }
        };
        let playback = match &cue {
            AudioCue::PlayNamedBgm {
                volume, fade_ms, ..
            }
            | AudioCue::PlayBgm {
                volume, fade_ms, ..
            } => {
                let channel = if let AudioCue::PlayBgm { channel, .. } = cue {
                    channel
                } else {
                    0
                };
                if let Some(slot) = runtime
                    .host_mut()
                    .state
                    .active_bgm_label
                    .get_mut(usize::from(channel))
                {
                    *slot = Some(track.track_label);
                }
                audio.set_bgm_looping(channel, true);
                audio.play_bgm_faded(channel, track.decoded, *volume, *fade_ms)
            }
            AudioCue::PlaySe { volume, .. } | AudioCue::PlayNamedSe { volume, .. } => {
                runtime.host_mut().state.last_se_label = Some(track.track_label);
                audio.play_se(track.decoded, *volume)
            }
            AudioCue::PlayVoice { .. } | AudioCue::PlayNamedVoice { .. } => {
                let result = audio.play_voice_with_volume(track.decoded, 1.0);
                runtime.host_mut().state.active_voice_label =
                    result.is_ok().then_some(track.track_label);
                result
            }
            _ => unreachable!(),
        };
        if let Err(err) = playback {
            runtime.diagnostics_mut().emit(
                DiagnosticSeverity::Error,
                Audio,
                "audio_output",
                format!("{} playback failed: {err}", label()),
            );
        }
    }
}

struct GalleryUiState {
    tab: GalleryTab,
    cg_selected: usize,
    cg_fullscreen: Option<(usize, usize)>,
    cg_loaded_full: Option<(usize, usize, ResolvedGimAsset)>,
    cg_thumbs: HashMap<String, ResolvedGimAsset>,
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
        }
    }
}

/// Reusable Visual Novel player core shared identically by `ogw-desktop` and `ogw-android`:
/// combines `SceneRuntime`, `SaveManager` + shared `SystemSave` + `UserSettings`,
/// native Title Screen / Route Flowchart / Extras Gallery Hub / Settings overlays,
/// HiDPI `GlyphAtlas` (with English word-boundary wrapping & custom font loading),
/// `wgpu` `SceneCompositor` command builder, virtual `480×272` touch/pointer hit-testing,
/// and multi-channel audio cue dispatching with zero platform duplication.
pub struct VnPlayerCore {
    pub debug_overlay_visible: bool,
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
    gallery_ui: GalleryUiState,
    title_backdrop: Option<ResolvedGimAsset>,
    title_logo: Option<ResolvedGimAsset>,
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
    compositor_cache_dirty: bool,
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
    /// Monotonic generation bumped on save/overwrite/delete/disc-swap so same-second saves refresh thumbnails.
    slot_thumb_cache_gen: u64,
    /// Cached decoded `160×90` PNG thumbnails keyed by UI slot row (`0` = quicksave, `1..=11` = slots).
    slot_thumb_cache: HashMap<usize, (u64, u64, DecodedRgbaImage)>,
    /// Most recently captured `160×90` in-game RGBA frame (updated from GPU when available).
    last_ingame_thumb: Option<Vec<u8>>,
    /// True when `last_ingame_thumb` came from live GPU readback rather than software fallback.
    last_ingame_thumb_from_gpu: bool,
    /// Set to `true` when the user selects "Game Library" from the native Title Screen.
    return_to_library_requested: bool,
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

        let font =
            JapaneseFont::load_preferred(settings.custom_font_path.as_deref().map(Path::new));
        let glyph_atlas = GlyphAtlas::new(font);

        let mut core = Self {
            debug_overlay_visible: false,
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
            gallery_ui: GalleryUiState::default(),
            title_backdrop: None,
            title_logo: None,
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
            compositor_cache_dirty: false,
            transition_snapshot_dirty: false,
            pending_confirm: None,
            backlog_playing_entry: None,
            gallery_bgm_override_active: false,
            portrait_gpu_keys: HashMap::new(),
            slot_thumb_cache_gen: 0,
            slot_thumb_cache: HashMap::new(),
            last_ingame_thumb: None,
            last_ingame_thumb_from_gpu: false,
            return_to_library_requested: false,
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
    }

    fn invalidate_slot_thumb_row(&mut self, row_idx: usize) {
        self.slot_thumb_cache_gen = self.slot_thumb_cache_gen.wrapping_add(1);
        self.slot_thumb_cache.remove(&row_idx);
    }

    fn reload_title_assets(&mut self) {
        self.title_backdrop = self.runtime.host_mut().resolve_title_backdrop_asset();
        self.title_logo = self.runtime.host_mut().resolve_title_logo_asset();
        self.ui_sfx_cache.clear();
        self.flowchart = None;
        self.gallery_catalog = None;
        self.gallery_ui = GalleryUiState::default();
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
                self.glyph_atlas.set_font(JapaneseFont::discover_system());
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
        self.persist_system_save();
        audio.stop_bgm_faded(0, 220);
        audio.stop_bgm_faded(1, 220);
        audio.stop_all_se_faded(120);
        audio.stop_voice();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        self.toast_message = None;
        self.overlay_mode = PlayerOverlayMode::TitleMenu;
        self.title_selected = 0;
        self.runtime.ui_hidden = false;
        self.runtime.backlog_open = false;
    }

    /// Opens the interactive Route Flowchart viewer (extracting the graph lazily on first open).
    pub fn open_flowchart(&mut self, return_mode: PlayerOverlayMode) {
        self.persist_system_save();
        self.ensure_flowchart_loaded();
        self.toast_message = None;
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::Flowchart;
        self.scroll_flowchart_to_selected();
    }

    /// Opens the Extras / Gallery Hub (indexing CGs, BGM, commentary, movies, & Toradora extras lazily).
    pub fn open_gallery(&mut self, return_mode: PlayerOverlayMode) {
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
        if self.overlay_mode == PlayerOverlayMode::InGame && !self.last_ingame_thumb_from_gpu {
            self.last_ingame_thumb = Some(self.runtime.capture_thumbnail_rgba());
        }
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::SaveSlot;
        self.load_slot_selected = 1; // Default highlight to Slot 1 for saving
    }

    /// Opens the native Load Slot overlay (`Quick Save` + Slots `1..=11` with live thumbnails).
    pub fn open_load_slot_overlay(&mut self, return_mode: PlayerOverlayMode) {
        self.return_mode = return_mode;
        self.overlay_mode = PlayerOverlayMode::LoadSlot;
        self.load_slot_selected = 0;
    }

    pub fn ensure_flowchart_loaded(&mut self) -> &FlowchartGraph {
        if self.flowchart.is_none() {
            let graph = FlowchartGraph::extract_from_host(self.runtime.host_mut());
            self.flowchart_selected = 0;
            self.flowchart_scroll = (0.0, 0.0);
            self.flowchart = Some(graph);
        }
        self.flowchart.as_ref().unwrap()
    }

    pub fn ensure_gallery_loaded(&mut self) -> &GalleryCatalog {
        if self.gallery_catalog.is_none() {
            let cat = self.runtime.host_mut().build_gallery_catalog();
            self.gallery_catalog = Some(cat);
        }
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

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast_message = Some((msg.into(), 2.5));
    }

    /// Persists `settings.json` and syncs settings to `SceneRuntime` & `AudioOutputBackend`.
    pub fn persist_settings(&mut self) {
        self.settings = self.settings.clone().sanitized();
        self.runtime.apply_settings(&self.settings);
        self.audio_volumes_synced = false;
        if let Err(err) = self.save_manager.save_settings(&self.settings) {
            self.runtime.diagnostics_mut().emit(
                crate::DiagnosticSeverity::Error,
                crate::DiagnosticCategory::Save,
                "save_settings",
                err.to_string(),
            );
        }
    }

    /// Syncs `UserSettings` channel volumes into `audio` immediately.
    pub fn sync_audio_settings(&mut self, audio: &mut (impl AudioOutputBackend + ?Sized)) {
        audio.set_channel_volumes(
            self.settings.master_volume,
            self.settings.bgm_volume,
            self.settings.se_volume,
            self.settings.voice_volume,
        );
        self.audio_volumes_synced = true;
    }

    /// Advances the scene simulation (or active Gallery 3D / Clock animation) by `dt_seconds`,
    /// feeds live audio lip-sync RMS, and dispatches newly emitted `AudioCue`s to `audio`.
    pub fn tick(
        &mut self,
        dt_seconds: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> std::result::Result<(), String> {
        self.frame_ms = dt_seconds.max(0.0) * 1000.0;
        let dt = dt_seconds.clamp(0.0, 0.1);
        self.elapsed_secs += dt;

        if !self.audio_volumes_synced {
            self.sync_audio_settings(audio);
        }
        audio.tick_audio(dt);
        if self.backlog_playing_entry.is_some() && !audio.is_voice_playing() {
            self.backlog_playing_entry = None;
        }

        if let Some((_, ref mut rem)) = self.toast_message {
            *rem -= dt;
            if *rem <= 0.0 {
                self.toast_message = None;
            }
        }

        // If a Movie Theater .pmf cutscene finished/skipped, return cleanly to Movie Theater!
        if self.gallery_ui.return_to_movie_theater
            && self.overlay_mode == PlayerOverlayMode::InGame
            && *self.runtime.block() != RuntimeBlock::Movie
        {
            self.gallery_ui.return_to_movie_theater = false;
            self.overlay_mode = PlayerOverlayMode::Gallery;
            self.gallery_ui.tab = GalleryTab::Movies;
            return Ok(());
        }

        match self.overlay_mode {
            PlayerOverlayMode::InGame => {
                self.runtime
                    .set_external_voice_rms(audio.current_voice_rms());
                self.runtime
                    .set_voice_playback_active(audio.is_voice_playing());
                self.runtime.update(dt).map_err(|e| e.to_string())?;
                self.dispatch_audio(audio);
            }
            PlayerOverlayMode::Gallery => {
                if self.gallery_ui.tab == GalleryTab::ToradoraExtras {
                    match self.gallery_ui.toradora_tab {
                        ToradoraExtraTab::CardAlbum => {
                            if self.gallery_ui.card_auto_spin {
                                self.gallery_ui.card_yaw_deg =
                                    (self.gallery_ui.card_yaw_deg + dt * 26.0) % 360.0;
                            }
                            if let Some((_, ref mut inst, _)) = self.gallery_ui.card_rig_preview {
                                inst.camera.orbit_yaw_deg = self.gallery_ui.card_yaw_deg;
                                inst.camera.distance = self.gallery_ui.card_zoom_distance;
                                inst.update(dt);
                            }
                        }
                        ToradoraExtraTab::MpClock => {
                            let rms = audio.current_voice_rms();
                            if let Some(ref mut actor) = self.gallery_ui.clock_actor {
                                actor.set_mouth_open((rms * 3.2).clamp(0.0, 1.0));
                                actor.update(dt);
                            }
                        }
                        ToradoraExtraTab::VoiceGallery => {}
                    }
                }
            }
            PlayerOverlayMode::TitleMenu
            | PlayerOverlayMode::SaveSlot
            | PlayerOverlayMode::LoadSlot
            | PlayerOverlayMode::Flowchart
            | PlayerOverlayMode::Settings => {}
        }

        Ok(())
    }

    pub fn dispatch_audio(&mut self, audio: &mut impl AudioOutputBackend) {
        dispatch_audio_cues(&mut self.runtime, audio);
    }

    /// Persists the shared cross-disc `system.json` (global flags, `zz2`, `zz3`, CGs, BGMs, flowchart nodes).
    pub fn persist_system_save(&mut self) {
        self.system_save = self.runtime.export_system_save(Some(&self.system_save));
        if let Err(err) = self.save_manager.save_system_save(&self.system_save) {
            self.runtime.diagnostics_mut().emit(
                crate::DiagnosticSeverity::Error,
                crate::DiagnosticCategory::Save,
                "system_save",
                err.to_string(),
            );
        }
    }

    fn notify_save_failure(&mut self, message: String) {
        self.runtime.diagnostics_mut().emit(
            crate::DiagnosticSeverity::Error,
            crate::DiagnosticCategory::Save,
            "save_failure",
            &message,
        );
        self.notify(message);
    }

    pub fn quick_save(&mut self) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        let thumb_rgba = if self.overlay_mode == PlayerOverlayMode::InGame {
            self.last_ingame_thumb
                .clone()
                .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba())
        } else {
            self.last_ingame_thumb
                .clone()
                .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba())
        };
        match self.save_manager.quick_save_with_thumbnail(
            &snap,
            Some((SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT, &thumb_rgba)),
        ) {
            Ok(_) => {
                self.invalidate_slot_thumb_row(0);
                self.notify("Quick Saved");
            }
            Err(err) => self.notify_save_failure(format!("Quick Save failed: {err}")),
        }
    }

    pub fn quick_load(&mut self, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.quick_load() {
            Ok(snap) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                self.restore_loaded_snapshot(snap, "Quick Loaded", audio);
            }
            Err(err) => self.notify(format!("No Quick Save found: {err}")),
        }
    }

    pub fn save_slot(&mut self, slot: usize) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        let thumb_rgba = self
            .last_ingame_thumb
            .clone()
            .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba());
        match self.save_manager.save_slot_with_thumbnail(
            slot,
            &snap,
            Some((SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT, &thumb_rgba)),
        ) {
            Ok(_) => {
                self.invalidate_slot_thumb_row(slot + 1);
                self.notify(format!("Saved to Slot {}", slot + 1));
            }
            Err(err) => self.notify_save_failure(format!("Save Slot {} failed: {err}", slot + 1)),
        }
    }

    /// Deletes a numbered save slot (`0..SAVE_SLOT_COUNT`), invalidates its thumbnail cache, and shows a toast.
    pub fn delete_save_slot(&mut self, slot: usize) -> bool {
        match self.save_manager.delete_slot(slot) {
            Ok(true) => {
                self.invalidate_slot_thumb_row(slot + 1);
                self.notify(format!("Deleted Slot {}", slot + 1));
                true
            }
            Ok(false) => {
                self.notify(format!("Slot {} is already empty", slot + 1));
                false
            }
            Err(err) => {
                self.notify_save_failure(format!("Delete Slot {} failed: {err}", slot + 1));
                false
            }
        }
    }

    /// Replays the voice line attached to backlog entry `entry_index`.
    pub fn replay_backlog_entry(
        &mut self,
        entry_index: usize,
        audio: &mut impl AudioOutputBackend,
    ) -> bool {
        if self.runtime.replay_backlog_voice(entry_index) {
            self.dispatch_audio(audio);
            self.backlog_playing_entry = Some(entry_index);
            true
        } else {
            false
        }
    }

    pub fn load_slot(&mut self, slot: usize, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.load_slot(slot) {
            Ok(snap) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                self.restore_loaded_snapshot(snap, &format!("Loaded Slot {}", slot + 1), audio);
            }
            Err(err) => self.notify(format!("Slot {} empty: {err}", slot + 1)),
        }
    }

    /// Loads the latest save across `quicksave.json` and `slot_00..slot_10.json` (for Title Screen `Continue`).
    pub fn continue_latest_save(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        if let Some((label, snap)) = self.save_manager.latest_save_snapshot(SAVE_SLOT_COUNT) {
            self.overlay_mode = PlayerOverlayMode::InGame;
            self.restore_loaded_snapshot(snap, &format!("Continued ({label})"), audio);
            true
        } else {
            self.notify("No save file found yet");
            false
        }
    }

    fn restore_loaded_snapshot(
        &mut self,
        snap: crate::save::SaveSnapshot,
        ok_msg: &str,
        audio: &mut impl AudioOutputBackend,
    ) {
        audio.stop_vn_all();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        // Auto-swap disc if this save belongs to another mounted disc in our multi-disc set!
        if ogw_vfs::normalize_disc_id(&snap.disc_id)
            != ogw_vfs::normalize_disc_id(self.runtime.host().disc_id())
        {
            if let Some(target_idx) = self.runtime.disc_slots().iter().position(|s| {
                ogw_vfs::normalize_disc_id(&s.disc_id) == ogw_vfs::normalize_disc_id(&snap.disc_id)
            }) {
                let mut sys = self.system_save.clone();
                if self.runtime.switch_disc(target_idx, None, &mut sys).is_ok() {
                    self.system_save = sys;
                    self.compositor_cache_dirty = true;
                    self.reload_title_assets();
                }
            }
        }
        match self.runtime.restore_snapshot(snap) {
            Ok(()) => {
                self.runtime.apply_system_save(&self.system_save);
                self.runtime.apply_settings(&self.settings);
                self.dispatch_audio(audio);
                self.notify(ok_msg);
            }
            Err(err) => self.notify_save_failure(format!("Restore failed: {err}")),
        }
    }

    /// Hot-swaps seamlessly to the next mounted disc (`Disc 1` ↔ `Disc 2`), saving & re-applying `system.json`.
    pub fn switch_next_disc(&mut self, audio: &mut impl AudioOutputBackend) {
        if !self.runtime.can_switch_disc() {
            self.notify("Single disc mounted (add Disc 2 to switch)");
            return;
        }
        audio.stop_vn_all();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        self.slot_thumb_cache.clear();
        self.slot_thumb_cache_gen = self.slot_thumb_cache_gen.wrapping_add(1);
        let mut sys = self.system_save.clone();
        match self.runtime.switch_next_disc(None, &mut sys) {
            Ok(disc_id) => {
                self.system_save = sys;
                let _ = self.save_manager.save_system_save(&self.system_save);
                self.runtime.apply_settings(&self.settings);
                self.compositor_cache_dirty = true;
                self.reload_title_assets();
                let disc_num = self.runtime.active_disc_index() + 1;
                self.notify(format!("Switched to Disc {disc_num} ({disc_id})"));
            }
            Err(err) => self.notify(format!("Disc switch failed: {err}")),
        }
    }

    pub fn scroll_backlog(&mut self, delta_lines: isize) {
        if self.overlay_mode != PlayerOverlayMode::InGame {
            return;
        }
        if !self.runtime.backlog_open && delta_lines > 0 {
            self.runtime.backlog_open = true;
            self.runtime.backlog_scroll = 0;
            return;
        }
        if self.runtime.backlog_open {
            let max_scroll = self.runtime.state().backlog.len().saturating_sub(5);
            let next = (self.runtime.backlog_scroll as isize + delta_lines)
                .clamp(0, max_scroll as isize) as usize;
            self.runtime.backlog_scroll = next;
        }
    }

    /// Unified high-level player action handler (keyboard, gamepad, and Android touch gestures).
    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        if self.pending_confirm.is_some() {
            self.handle_confirm_action(action, audio);
            return;
        }
        // Global overlay shortcut actions work from any screen
        match action {
            PlayerAction::ToggleDebugOverlay => {
                self.debug_overlay_visible = !self.debug_overlay_visible;
                return;
            }
            PlayerAction::DumpDiagnosticSnapshot => {
                self.diagnostic_dump_requested = true;
                return;
            }
            PlayerAction::OpenTitleMenu => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                if self.overlay_mode == PlayerOverlayMode::TitleMenu {
                    self.overlay_mode = PlayerOverlayMode::InGame;
                } else {
                    self.enter_title_screen(audio);
                }
                return;
            }
            PlayerAction::OpenFlowchart => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = if self.overlay_mode == PlayerOverlayMode::InGame {
                    PlayerOverlayMode::InGame
                } else {
                    PlayerOverlayMode::TitleMenu
                };
                self.open_flowchart(ret);
                return;
            }
            PlayerAction::OpenGallery => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = if self.overlay_mode == PlayerOverlayMode::InGame {
                    PlayerOverlayMode::InGame
                } else {
                    PlayerOverlayMode::TitleMenu
                };
                self.open_gallery(ret);
                return;
            }
            PlayerAction::OpenSettings => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                let ret = if self.overlay_mode == PlayerOverlayMode::InGame {
                    PlayerOverlayMode::InGame
                } else {
                    PlayerOverlayMode::TitleMenu
                };
                self.open_settings(ret);
                return;
            }
            _ => {}
        }

        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => self.handle_title_action(action, audio),
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                self.handle_load_slot_action(action, audio)
            }
            PlayerOverlayMode::Flowchart => self.handle_flowchart_action(action, audio),
            PlayerOverlayMode::Gallery => self.handle_gallery_action(action, audio),
            PlayerOverlayMode::Settings => self.handle_settings_action(action, audio),
            PlayerOverlayMode::InGame => self.handle_ingame_action(action, audio),
        }
    }

    fn handle_ingame_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        match action {
            PlayerAction::Advance => {
                if self.inventory_open {
                    self.inventory_open = false;
                    return;
                }
                if self.gallery_ui.return_to_movie_theater
                    && *self.runtime.block() == RuntimeBlock::Movie
                {
                    let _ = self.runtime.skip_movie();
                    self.active_video_frame_key = None;
                    self.gallery_ui.return_to_movie_theater = false;
                    self.overlay_mode = PlayerOverlayMode::Gallery;
                    self.gallery_ui.tab = GalleryTab::Movies;
                    return;
                }
                let _ = self.runtime.advance();
                self.dispatch_audio(audio);
            }
            PlayerAction::CancelOrHideUi => {
                if self.gallery_ui.return_to_movie_theater
                    && *self.runtime.block() == RuntimeBlock::Movie
                {
                    let _ = self.runtime.skip_movie();
                    self.active_video_frame_key = None;
                    self.gallery_ui.return_to_movie_theater = false;
                    self.overlay_mode = PlayerOverlayMode::Gallery;
                    self.gallery_ui.tab = GalleryTab::Movies;
                } else if self.inventory_open {
                    self.inventory_open = false;
                } else if self.runtime.backlog_open {
                    self.runtime.backlog_open = false;
                } else if self.runtime.collapse_mp_topic() {
                    // Returned from Toradora OP 803 intensity submenu to topic list
                } else {
                    self.runtime.toggle_ui_hidden();
                }
            }
            PlayerAction::NavigateUp | PlayerAction::NavigateLeft => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(1);
                } else {
                    self.runtime.move_choice_selection(-1);
                }
            }
            PlayerAction::NavigateDown | PlayerAction::NavigateRight => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(-1);
                } else {
                    self.runtime.move_choice_selection(1);
                }
            }
            PlayerAction::ChooseIndex(idx) => {
                if self.runtime.choose(idx).is_ok() {
                    self.dispatch_audio(audio);
                }
            }
            PlayerAction::ToggleAuto => {
                self.runtime.toggle_auto();
                self.notify(if self.runtime.auto_mode {
                    "Auto Mode: ON"
                } else {
                    "Auto Mode: OFF"
                });
            }
            PlayerAction::ToggleSkipRead => {
                self.runtime.toggle_skip_read();
                let label = if self.runtime.skip_unread {
                    "Skip-All"
                } else {
                    "Skip-Read"
                };
                self.notify(if self.runtime.skip_read_mode {
                    format!("{label} Mode: ON")
                } else {
                    format!("{label} Mode: OFF")
                });
            }
            PlayerAction::ToggleBacklog => {
                self.runtime.toggle_backlog();
            }
            PlayerAction::ScrollBacklog(delta) => {
                self.scroll_backlog(delta);
            }
            PlayerAction::ToggleUiHidden => {
                self.runtime.toggle_ui_hidden();
            }
            PlayerAction::ToggleInventory => {
                self.inventory_open = !self.inventory_open;
            }
            PlayerAction::QuickSave => {
                self.quick_save();
            }
            PlayerAction::QuickLoad => {
                self.quick_load(audio);
            }
            PlayerAction::SwitchDisc => {
                self.switch_next_disc(audio);
            }
            PlayerAction::ToggleSaveModal => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_save_slot_overlay(PlayerOverlayMode::InGame);
            }
            PlayerAction::ToggleDebugOverlay
            | PlayerAction::DumpDiagnosticSnapshot
            | PlayerAction::OpenTitleMenu
            | PlayerAction::OpenFlowchart
            | PlayerAction::OpenGallery
            | PlayerAction::OpenSettings => {}
        }
    }

    fn handle_title_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        let count = TitleMenuItem::ALL.len();
        match action {
            PlayerAction::NavigateUp | PlayerAction::NavigateLeft => {
                self.title_selected = (self.title_selected + count - 1) % count;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown | PlayerAction::NavigateRight => {
                self.title_selected = (self.title_selected + 1) % count;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_title_item(self.title_selected, audio);
            }
            PlayerAction::ChooseIndex(idx) if idx < count => {
                self.title_selected = idx;
                self.activate_title_item(idx, audio);
            }
            PlayerAction::SwitchDisc => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.switch_next_disc(audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            _ => {}
        }
    }

    /// Requests confirmation for a destructive/session-switching action when
    /// `settings.confirm_destructive_actions` is enabled, or runs it immediately.
    pub fn request_confirm(
        &mut self,
        action: PendingConfirmAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        if self.settings.confirm_destructive_actions {
            self.pending_confirm = Some((action, false));
            self.play_ui_sfx(UiSfxKind::Cursor, audio);
        } else {
            self.execute_confirm_action(action, audio);
        }
    }

    fn handle_confirm_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        let Some((pending, selected_confirm)) = self.pending_confirm else {
            return;
        };
        match action {
            PlayerAction::NavigateLeft
            | PlayerAction::NavigateRight
            | PlayerAction::NavigateUp
            | PlayerAction::NavigateDown => {
                self.pending_confirm = Some((pending, !selected_confirm));
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::ChooseIndex(0) => {
                self.pending_confirm = None;
                self.execute_confirm_action(pending, audio);
            }
            PlayerAction::ChooseIndex(1) | PlayerAction::CancelOrHideUi => {
                self.pending_confirm = None;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            PlayerAction::Advance => {
                self.pending_confirm = None;
                if selected_confirm {
                    self.execute_confirm_action(pending, audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
            }
            _ => {}
        }
    }

    fn execute_confirm_action(
        &mut self,
        action: PendingConfirmAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PendingConfirmAction::OverwriteSave(row) => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                if row == 0 {
                    self.quick_save();
                } else {
                    self.save_slot(row - 1);
                }
            }
            PendingConfirmAction::DeleteSave(slot) => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.delete_save_slot(slot);
            }
            PendingConfirmAction::NewGame => {
                self.start_new_game_now(audio);
            }
            PendingConfirmAction::ReturnToTitle => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.enter_title_screen(audio);
            }
            PendingConfirmAction::ReturnToLibrary => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.persist_system_save();
                audio.stop_vn_all();
                self.runtime.host_mut().state.active_bgm_label = [None, None];
                self.runtime.host_mut().state.last_se_label = None;
                self.runtime.host_mut().state.active_voice_label = None;
                self.reset_player_transient_visual_state();
                self.return_to_library_requested = true;
            }
            PendingConfirmAction::FlowchartJump(idx) => {
                self.flowchart_selected = idx;
                self.perform_flowchart_jump(audio);
            }
        }
    }

    fn start_new_game_now(&mut self, audio: &mut impl AudioOutputBackend) {
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        audio.stop_bgm_faded(0, 180);
        audio.stop_bgm_faded(1, 180);
        audio.stop_all_se_faded(100);
        audio.stop_voice();
        self.reset_player_transient_visual_state();
        let sid = self.runtime.host().first_story_script_id();
        match self.runtime.reset_for_new_game(sid) {
            Ok(()) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                let _ = self.runtime.update(0.016);
                self.dispatch_audio(audio);
            }
            Err(err) => self.notify(format!("New Game failed: {err}")),
        }
    }

    fn activate_title_item(&mut self, idx: usize, audio: &mut impl AudioOutputBackend) {
        let Some(&item) = TitleMenuItem::ALL.get(idx) else {
            return;
        };
        match item {
            TitleMenuItem::NewGame => {
                if self.settings.confirm_destructive_actions
                    && self.save_manager.has_any_save(SAVE_SLOT_COUNT)
                {
                    self.pending_confirm = Some((PendingConfirmAction::NewGame, false));
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.start_new_game_now(audio);
                }
            }
            TitleMenuItem::Continue => {
                if self.save_manager.has_any_save(SAVE_SLOT_COUNT) {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.continue_latest_save(audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("No saved game to continue");
                }
            }
            TitleMenuItem::LoadSlot => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_load_slot_overlay(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Flowchart => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_flowchart(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Gallery => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_gallery(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::Settings => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_settings(PlayerOverlayMode::TitleMenu);
            }
            TitleMenuItem::DiscSwitch => {
                if self.runtime.can_switch_disc() {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.switch_next_disc(audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("Single disc mounted (add Disc 2 in Library to switch)");
                }
            }
            TitleMenuItem::GameLibrary => {
                if self.settings.confirm_destructive_actions
                    && self.overlay_mode == PlayerOverlayMode::InGame
                {
                    self.pending_confirm = Some((PendingConfirmAction::ReturnToLibrary, false));
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.execute_confirm_action(PendingConfirmAction::ReturnToLibrary, audio);
                }
            }
        }
    }

    fn handle_load_slot_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        const TOTAL_ROWS: usize = SAVE_TOTAL_ROWS; // 0 = Quick Save, 1..=11 = Slot 0..10 (2 pages of 6 cards)
        match action {
            PlayerAction::NavigateLeft => {
                self.load_slot_selected = (self.load_slot_selected + TOTAL_ROWS - 1) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.load_slot_selected = (self.load_slot_selected + 1) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateUp => {
                self.load_slot_selected = (self.load_slot_selected + TOTAL_ROWS - 2) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.load_slot_selected = (self.load_slot_selected + 2) % TOTAL_ROWS;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_load_slot_row(self.load_slot_selected, audio);
            }
            PlayerAction::ChooseIndex(idx) if idx < TOTAL_ROWS => {
                self.load_slot_selected = idx;
                self.activate_load_slot_row(idx, audio);
            }
            PlayerAction::ToggleSaveModal => {
                if self.return_mode == PlayerOverlayMode::InGame {
                    self.overlay_mode = if self.overlay_mode == PlayerOverlayMode::SaveSlot {
                        PlayerOverlayMode::LoadSlot
                    } else {
                        PlayerOverlayMode::SaveSlot
                    };
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.overlay_mode = self.return_mode;
                }
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    fn activate_load_slot_row(&mut self, row: usize, audio: &mut impl AudioOutputBackend) {
        let is_save = self.overlay_mode == PlayerOverlayMode::SaveSlot;
        if is_save {
            let exists = if row == 0 {
                self.save_manager.quicksave_path().is_file()
            } else {
                self.save_manager.slot_path(row - 1).is_file()
            };
            if exists && self.settings.confirm_destructive_actions {
                self.pending_confirm = Some((PendingConfirmAction::OverwriteSave(row), false));
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            } else {
                self.execute_confirm_action(PendingConfirmAction::OverwriteSave(row), audio);
            }
        } else if row == 0 {
            if self.save_manager.quicksave_path().is_file() {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.quick_load(audio);
            } else {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.notify("Quick Save is empty");
            }
        } else {
            let slot = row - 1;
            if self.save_manager.slot_path(slot).is_file() {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.load_slot(slot, audio);
            } else {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.notify(format!("Slot {} is empty", slot + 1));
            }
        }
    }

    fn handle_flowchart_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        let len = self.ensure_flowchart_loaded().nodes.len();
        if len == 0 {
            if matches!(action, PlayerAction::CancelOrHideUi) {
                self.overlay_mode = self.return_mode;
            }
            return;
        }
        match action {
            PlayerAction::NavigateLeft => {
                self.move_flowchart_selection(-1, 0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                self.move_flowchart_selection(1, 0);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateUp => {
                self.move_flowchart_selection(0, -1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.move_flowchart_selection(0, 1);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.jump_to_selected_flowchart_node(audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    fn move_flowchart_selection(&mut self, dcol: isize, drow: isize) {
        let Some(ref graph) = self.flowchart else {
            return;
        };
        if graph.nodes.is_empty() {
            return;
        }
        let cur = &graph.nodes[self.flowchart_selected.min(graph.nodes.len() - 1)];
        let cur_col = cur.column as isize;
        let cur_row = cur.row as isize;

        let next_idx = if dcol != 0 {
            // Find nearest node in adjacent column along `dcol`, falling back to linear index
            let target_col = cur_col + dcol;
            graph
                .nodes
                .iter()
                .enumerate()
                .filter(|(_, n)| n.column as isize == target_col)
                .min_by_key(|(_, n)| (n.row as isize - cur_row).abs())
                .map(|(i, _)| i)
                .unwrap_or_else(|| {
                    (self.flowchart_selected as isize + dcol)
                        .clamp(0, (graph.nodes.len() - 1) as isize) as usize
                })
        } else {
            // Same column next/prev row, falling back to linear index
            let target_row = cur_row + drow;
            graph
                .nodes
                .iter()
                .enumerate()
                .find(|(_, n)| n.column == cur.column && n.row as isize == target_row)
                .map(|(i, _)| i)
                .unwrap_or_else(|| {
                    (self.flowchart_selected as isize + drow)
                        .clamp(0, (graph.nodes.len() - 1) as isize) as usize
                })
        };
        self.flowchart_selected = next_idx;
        self.scroll_flowchart_to_selected();
    }

    fn scroll_flowchart_to_selected(&mut self) {
        let Some(ref graph) = self.flowchart else {
            return;
        };
        let Some(node) = graph.nodes.get(self.flowchart_selected) else {
            return;
        };
        let target_x = (node.column as f32 * 124.0 - 150.0).max(0.0);
        let target_y = (node.row as f32 * 38.0 - 70.0).max(0.0);
        self.flowchart_scroll = (target_x, target_y);
    }

    /// Jumps `SceneRuntime` directly to the currently selected Flowchart node if unlocked.
    pub fn jump_to_selected_flowchart_node(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        let visited = self.current_visited_flowchart_nodes();
        let unlock_all = self.settings.unlock_all_gallery;
        let Some(node) = self
            .flowchart
            .as_ref()
            .and_then(|g| g.nodes.get(self.flowchart_selected))
            .cloned()
        else {
            return false;
        };
        let unlocked = self
            .flowchart
            .as_ref()
            .is_some_and(|g| g.is_node_unlocked(&node, &visited, unlock_all));
        if !unlocked {
            self.play_ui_sfx(UiSfxKind::Cancel, audio);
            self.notify("Node locked — visit in story or enable Unlock All in Settings");
            return false;
        }
        if self.settings.confirm_destructive_actions
            && self.return_mode == PlayerOverlayMode::InGame
        {
            self.pending_confirm = Some((
                PendingConfirmAction::FlowchartJump(self.flowchart_selected),
                false,
            ));
            self.play_ui_sfx(UiSfxKind::Cursor, audio);
            return false;
        }
        self.perform_flowchart_jump(audio)
    }

    fn perform_flowchart_jump(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        let Some(node) = self
            .flowchart
            .as_ref()
            .and_then(|g| g.nodes.get(self.flowchart_selected))
            .cloned()
        else {
            return false;
        };
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        audio.stop_bgm_faded(0, 180);
        audio.stop_bgm_faded(1, 180);
        audio.stop_all_se_faded(100);
        audio.stop_voice();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        match self
            .runtime
            .start_script_at_insn(node.script_id, node.insn_index)
        {
            Ok(()) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                let _ = self.runtime.update(0.016);
                self.dispatch_audio(audio);
                self.notify(format!("Jumped to {}", node.title));
                true
            }
            Err(err) => {
                self.notify(format!("Flowchart jump failed: {err}"));
                false
            }
        }
    }

    fn current_visited_flowchart_nodes(&self) -> std::collections::BTreeSet<String> {
        let mut set = self
            .system_save
            .visited_flowchart_nodes_for_disc(self.runtime.host().disc_id());
        set.extend(self.runtime.state().visited_flowchart_nodes.iter().cloned());
        set
    }

    fn current_unlocked_cgs(&self) -> std::collections::BTreeSet<String> {
        let mut set = self.system_save.unlocked_cgs.clone();
        set.extend(self.runtime.state().unlocked_cgs.iter().cloned());
        set
    }

    fn current_unlocked_bgms(&self) -> std::collections::BTreeSet<String> {
        let mut set = self.system_save.unlocked_bgms.clone();
        set.extend(self.runtime.state().unlocked_bgms.iter().cloned());
        set
    }

    fn handle_gallery_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        self.ensure_gallery_loaded();
        // Fullscreen CG viewer takes priority
        if let Some((group_idx, var_idx)) = self.gallery_ui.cg_fullscreen {
            let group_opt = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.cg_groups.get(group_idx))
                .cloned();
            match action {
                PlayerAction::NavigateLeft => {
                    if let Some(g) = group_opt {
                        let n = g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1);
                        let next = (var_idx + n - 1) % n;
                        self.open_cg_fullscreen(group_idx, next);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                }
                PlayerAction::NavigateRight => {
                    if let Some(g) = group_opt {
                        let n = g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1);
                        let next = (var_idx + 1) % n;
                        self.open_cg_fullscreen(group_idx, next);
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                }
                PlayerAction::Advance => {
                    if let Some(g) = group_opt {
                        self.play_cg_linked_audio(&g, audio);
                    }
                }
                PlayerAction::CancelOrHideUi => {
                    self.gallery_ui.cg_fullscreen = None;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
                _ => {}
            }
            return;
        }

        // Toradora live MotionPortrait Clock mode controls
        if self.gallery_ui.tab == GalleryTab::ToradoraExtras
            && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
        {
            match action {
                PlayerAction::NavigateLeft => {
                    self.cycle_toradora_clock_character(-1);
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                PlayerAction::NavigateRight => {
                    self.cycle_toradora_clock_character(1);
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                PlayerAction::Advance => {
                    self.play_toradora_clock_voice(audio);
                }
                PlayerAction::CancelOrHideUi => {
                    audio.stop_voice();
                    self.gallery_ui.toradora_tab = ToradoraExtraTab::CardAlbum;
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                }
                _ => {}
            }
            return;
        }

        match action {
            PlayerAction::CancelOrHideUi => {
                self.exit_gallery(audio);
            }
            PlayerAction::NavigateUp => {
                let step = if self.gallery_ui.tab == GalleryTab::Cg {
                    -3
                } else {
                    -1
                };
                self.step_gallery_selection(step);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                let step = if self.gallery_ui.tab == GalleryTab::Cg {
                    3
                } else {
                    1
                };
                self.step_gallery_selection(step);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                if self.gallery_ui.tab == GalleryTab::Cg {
                    self.step_gallery_selection(-1);
                } else if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some()
                {
                    self.gallery_ui.card_auto_spin = false;
                    self.gallery_ui.card_yaw_deg =
                        (self.gallery_ui.card_yaw_deg - 18.0).rem_euclid(360.0);
                } else {
                    self.cycle_gallery_tab(-1);
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateRight => {
                if self.gallery_ui.tab == GalleryTab::Cg {
                    self.step_gallery_selection(1);
                } else if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_some()
                {
                    self.gallery_ui.card_auto_spin = false;
                    self.gallery_ui.card_yaw_deg =
                        (self.gallery_ui.card_yaw_deg + 18.0).rem_euclid(360.0);
                } else {
                    self.cycle_gallery_tab(1);
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => {
                self.activate_gallery_selection(audio);
            }
            _ => {}
        }
    }

    fn available_gallery_tabs(&self) -> Vec<GalleryTab> {
        let mut tabs = vec![GalleryTab::Cg, GalleryTab::Music, GalleryTab::Movies];
        if self
            .gallery_catalog
            .as_ref()
            .is_some_and(|c| c.toradora.has_any())
        {
            tabs.push(GalleryTab::ToradoraExtras);
        }
        tabs
    }

    fn cycle_gallery_tab(&mut self, delta: isize) {
        let tabs = self.available_gallery_tabs();
        let cur = tabs
            .iter()
            .position(|&t| t == self.gallery_ui.tab)
            .unwrap_or(0);
        let next = (cur as isize + delta).rem_euclid(tabs.len() as isize) as usize;
        self.gallery_ui.tab = tabs[next];
    }

    fn step_gallery_selection(&mut self, delta: isize) {
        let Some(ref cat) = self.gallery_catalog else {
            return;
        };
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let len = cat.cg_groups.len();
                if len > 0 {
                    self.gallery_ui.cg_selected = (self.gallery_ui.cg_selected as isize + delta)
                        .rem_euclid(len as isize)
                        as usize;
                }
            }
            GalleryTab::Music => {
                let len = if self.gallery_ui.music_commentary_mode {
                    cat.commentary_tracks.len()
                } else {
                    cat.bgm_tracks.len()
                };
                if len > 0 {
                    self.gallery_ui.music_selected =
                        (self.gallery_ui.music_selected as isize + delta).rem_euclid(len as isize)
                            as usize;
                }
            }
            GalleryTab::Movies => {
                let len = cat.movies.len();
                if len > 0 {
                    self.gallery_ui.movie_selected =
                        (self.gallery_ui.movie_selected as isize + delta).rem_euclid(len as isize)
                            as usize;
                }
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    let len = cat.toradora.card_characters.len() + cat.toradora.card_textures.len();
                    if len > 0 {
                        self.gallery_ui.card_selected =
                            (self.gallery_ui.card_selected as isize + delta)
                                .rem_euclid(len as isize) as usize;
                        self.load_selected_toradora_card();
                    }
                }
                ToradoraExtraTab::VoiceGallery => {
                    let len = cat.toradora.album_voices.len();
                    if len > 0 {
                        self.gallery_ui.voice_selected =
                            (self.gallery_ui.voice_selected as isize + delta)
                                .rem_euclid(len as isize) as usize;
                    }
                }
                ToradoraExtraTab::MpClock => {}
            },
        }
    }

    fn activate_gallery_selection(&mut self, audio: &mut impl AudioOutputBackend) {
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let idx = self.gallery_ui.cg_selected;
                let unlocked = self.gallery_catalog.as_ref().is_some_and(|c| {
                    c.cg_groups.get(idx).is_some_and(|g| {
                        c.is_cg_unlocked(
                            g,
                            &self.current_unlocked_cgs(),
                            self.settings.unlock_all_gallery,
                        )
                    })
                });
                if unlocked {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.open_cg_fullscreen(idx, 0);
                } else {
                    self.play_ui_sfx(UiSfxKind::Cancel, audio);
                    self.notify("CG locked — view in story or enable Unlock All in Settings");
                }
            }
            GalleryTab::Music => {
                self.play_selected_gallery_music(audio);
            }
            GalleryTab::Movies => {
                let movie_opt = self
                    .gallery_catalog
                    .as_ref()
                    .and_then(|c| c.movies.get(self.gallery_ui.movie_selected))
                    .cloned();
                if let Some(movie) = movie_opt {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    audio.stop_vn_all();
                    self.gallery_bgm_override_active = true;
                    self.gallery_ui.return_to_movie_theater = true;
                    self.runtime.launch_standalone_movie(movie.filename);
                    self.overlay_mode = PlayerOverlayMode::InGame;
                }
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    self.play_ui_sfx(UiSfxKind::Confirm, audio);
                    self.load_selected_toradora_card();
                }
                ToradoraExtraTab::VoiceGallery => {
                    let voice_opt = self
                        .gallery_catalog
                        .as_ref()
                        .and_then(|c| c.toradora.album_voices.get(self.gallery_ui.voice_selected))
                        .cloned();
                    if let Some(v) = voice_opt {
                        if let Some(dec) = self
                            .runtime
                            .host_mut()
                            .decode_seekmap_audio_asset(&v.seekmap_path)
                        {
                            let _ = audio.play_voice(dec);
                            self.gallery_ui.voice_playing_idx = Some(v.index);
                            self.notify(format!("Playing {}", v.name));
                        }
                    }
                }
                ToradoraExtraTab::MpClock => {
                    self.play_toradora_clock_voice(audio);
                }
            },
        }
    }

    fn open_cg_fullscreen(&mut self, group_idx: usize, var_idx: usize) {
        let Some(group) = self
            .gallery_catalog
            .as_ref()
            .and_then(|c| c.cg_groups.get(group_idx))
            .cloned()
        else {
            return;
        };
        if let Some(loose_path) = group.loose_gim_paths.get(var_idx) {
            if let Some(asset) = self.runtime.host_mut().resolve_loose_gim_asset(loose_path) {
                self.gallery_ui.cg_loaded_full = Some((group_idx, var_idx, asset));
                self.gallery_ui.cg_fullscreen = Some((group_idx, var_idx));
            } else {
                self.notify(format!("Loose CG {loose_path} unavailable"));
            }
            return;
        }
        let Some(&img_id) = group.event_image_ids.get(var_idx) else {
            return;
        };
        if let Some(asset) = self
            .runtime
            .host_mut()
            .resolve_event_cg_asset(img_id as i32)
        {
            self.gallery_ui.cg_loaded_full = Some((group_idx, var_idx, asset));
            self.gallery_ui.cg_fullscreen = Some((group_idx, var_idx));
        } else {
            self.notify(format!("CG image #{img_id} unavailable"));
        }
    }

    fn play_cg_linked_audio(
        &mut self,
        group: &crate::gallery::CgGalleryGroup,
        audio: &mut impl AudioOutputBackend,
    ) {
        if let Some(ref voice_path) = group.album_voice_path {
            if let Some(dec) = self
                .runtime
                .host_mut()
                .decode_seekmap_audio_asset(voice_path)
            {
                let _ = audio.play_voice(dec);
                self.notify(format!("Playing album voice for {}", group.title));
                return;
            }
        }
        if let Some(&cid) = group.commentary_ids.first() {
            if let Some(bank) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.commentary_tracks.first())
                .map(|t| (t.bank_path.clone(), t.is_afs))
            {
                if let Ok(Some(track)) = self.runtime.host().assets().decode_bank_track(
                    self.runtime.host().vfs(),
                    &bank.0,
                    bank.1,
                    cid,
                    Some(&group.title),
                ) {
                    let _ = audio.play_voice(track.decoded);
                    self.notify(format!("Cast Commentary: {}", group.title));
                }
            }
        }
    }

    fn play_selected_gallery_music(&mut self, audio: &mut impl AudioOutputBackend) {
        let is_comm = self.gallery_ui.music_commentary_mode;
        let idx = self.gallery_ui.music_selected;
        let track_opt = self.gallery_catalog.as_ref().and_then(|c| {
            if is_comm {
                c.commentary_tracks.get(idx).cloned()
            } else {
                c.bgm_tracks.get(idx).cloned()
            }
        });
        let Some(track) = track_opt else {
            return;
        };
        let unlocked = is_comm
            || self.gallery_catalog.as_ref().is_some_and(|c| {
                c.is_bgm_unlocked(
                    &track,
                    &self.current_unlocked_bgms(),
                    self.settings.unlock_all_gallery,
                )
            });
        if !unlocked {
            self.play_ui_sfx(UiSfxKind::Cancel, audio);
            self.notify("Track locked — hear in story or enable Unlock All in Settings");
            return;
        }
        let decoded_res = if track.is_loose_file {
            self.runtime.host_mut().decode_named_bgm(&track.bank_path)
        } else {
            self.runtime.host().assets().decode_bank_track(
                self.runtime.host().vfs(),
                &track.bank_path,
                track.is_afs,
                track.track_id,
                Some(&track.title),
            )
        };
        match decoded_res {
            Ok(Some(res)) => {
                self.gallery_bgm_override_active = true;
                let _ = audio.play_bgm_faded(0, res.decoded, 1.0, 120);
                self.gallery_ui.music_now_playing =
                    Some((is_comm, idx, track.title.clone(), track.bank_label.clone()));
            }
            Ok(None) => self.notify("Track not found in bank"),
            Err(err) => self.notify(format!("Audio decode error: {err}")),
        }
    }

    fn load_selected_toradora_card(&mut self) {
        let Some((char_count, char_id_opt, tex_entry_opt, motions, geo2_props)) =
            self.gallery_catalog.as_ref().map(|cat| {
                let cc = cat.toradora.card_characters.len();
                let idx = self.gallery_ui.card_selected;
                let cid = cat.toradora.card_characters.get(idx).cloned();
                let tex = if idx >= cc {
                    cat.toradora.card_textures.get(idx - cc).cloned()
                } else {
                    None
                };
                (
                    cc,
                    cid,
                    tex,
                    cat.toradora.card_motions.clone(),
                    cat.toradora.card_geo2_props.clone(),
                )
            })
        else {
            return;
        };
        let idx = self.gallery_ui.card_selected;
        if idx < char_count {
            if let Some(char_id) = char_id_opt {
                if let Some((mut inst, textures)) =
                    self.runtime.host_mut().assemble_toradora_card_rig(&char_id)
                {
                    inst.set_viewport(244.0, 72.0, 224.0, 140.0);
                    inst.camera.distance = self.gallery_ui.card_zoom_distance;
                    inst.camera.orbit_yaw_deg = self.gallery_ui.card_yaw_deg;

                    // Play the selected `.fmot` animation clip in a smooth loop
                    self.gallery_ui.card_active_motion = None;
                    if !motions.is_empty() {
                        let m_idx = self.gallery_ui.card_motion_index % motions.len();
                        let m_stem = &motions[m_idx];
                        if let Some(clip) = self.runtime.host_mut().resolve_fmot_asset(m_stem) {
                            inst.play_fmot(clip, true);
                            self.gallery_ui.card_active_motion = Some(m_stem.clone());
                        }
                    }

                    // Load active `.fgeo2` stage prop if available
                    if self.gallery_ui.card_stage_geo2.is_none() && !geo2_props.is_empty() {
                        let g_idx = self.gallery_ui.card_geo2_index % geo2_props.len();
                        let g_stem = &geo2_props[g_idx];
                        if let Some(geo) = self.runtime.host_mut().resolve_fgeo2_asset(g_stem) {
                            self.gallery_ui.card_stage_geo2 = Some((g_stem.clone(), geo));
                        }
                    }

                    self.gallery_ui.card_rig_preview = Some((idx, inst, textures));
                    self.gallery_ui.card_tex_preview = None;
                }
            }
        } else if let Some(tex_entry) = tex_entry_opt {
            if let Some(asset) = self
                .runtime
                .host_mut()
                .decode_seekmap_gim_asset(&tex_entry.seekmap_path)
            {
                self.gallery_ui.card_tex_preview = Some((idx, asset));
                self.gallery_ui.card_rig_preview = None;
            }
        }
    }

    fn cycle_toradora_card_motion(&mut self) {
        let motions = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.card_motions.clone())
            .unwrap_or_default();
        if motions.is_empty() {
            return;
        }
        self.gallery_ui.card_motion_index = (self.gallery_ui.card_motion_index + 1) % motions.len();
        let m_stem = &motions[self.gallery_ui.card_motion_index];
        if let Some(clip) = self.runtime.host_mut().resolve_fmot_asset(m_stem) {
            if let Some((_, ref mut inst, _)) = self.gallery_ui.card_rig_preview {
                inst.play_fmot(clip, true);
            }
            self.gallery_ui.card_active_motion = Some(m_stem.clone());
        }
    }

    fn cycle_toradora_card_geo2_prop(&mut self) {
        let props = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.card_geo2_props.clone())
            .unwrap_or_default();
        if props.is_empty() {
            return;
        }
        self.gallery_ui.card_geo2_index = (self.gallery_ui.card_geo2_index + 1) % props.len();
        let g_stem = &props[self.gallery_ui.card_geo2_index];
        if let Some(geo) = self.runtime.host_mut().resolve_fgeo2_asset(g_stem) {
            self.gallery_ui.card_stage_geo2 = Some((g_stem.clone(), geo));
        }
    }

    fn ensure_toradora_clock_ready(&mut self) {
        if self.gallery_ui.clock_bg.is_none() {
            if let Some(bg_path) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.toradora.clock_bg_path.clone())
            {
                self.gallery_ui.clock_bg =
                    self.runtime.host_mut().decode_seekmap_gim_asset(&bg_path);
            }
        }
        if self.gallery_ui.clock_actor.is_none() {
            self.load_toradora_clock_character();
        }
    }

    fn cycle_toradora_clock_character(&mut self, delta: isize) {
        let len = self
            .gallery_catalog
            .as_ref()
            .map_or(0, |c| c.toradora.clock_mp_bundles.len());
        if len == 0 {
            return;
        }
        self.gallery_ui.clock_char_index =
            (self.gallery_ui.clock_char_index as isize + delta).rem_euclid(len as isize) as usize;
        self.load_toradora_clock_character();
    }

    fn load_toradora_clock_character(&mut self) {
        let Some(bundle_name) = self
            .gallery_catalog
            .as_ref()
            .and_then(|c| {
                c.toradora
                    .clock_mp_bundles
                    .get(self.gallery_ui.clock_char_index)
            })
            .cloned()
        else {
            return;
        };
        if let Some((bundle, textures)) = self
            .runtime
            .host_mut()
            .load_mp_bundle_by_name_asset(&bundle_name)
        {
            let mut actor = MotionPortraitActor::from_mp_bundle(
                self.gallery_ui.clock_char_index as i16,
                None,
                bundle,
                textures,
            );
            actor.instance.set_viewport(210.0, -24.0, 268.0, 268.0);
            actor.instance.set_sway_scale(1.0, 1.0);
            actor.instance.set_blink_params(1800, 3800, 40);
            self.gallery_ui.clock_actor = Some(actor);
        }
    }

    fn play_toradora_clock_voice(&mut self, audio: &mut impl AudioOutputBackend) {
        let voices = self
            .gallery_catalog
            .as_ref()
            .map(|c| c.toradora.clock_voices.clone())
            .unwrap_or_default();
        if voices.is_empty() {
            return;
        }
        let idx = self.gallery_ui.clock_voice_index % voices.len();
        let v = &voices[idx];
        self.gallery_ui.clock_voice_index = (idx + 1) % voices.len();
        if let Some(dec) = self
            .runtime
            .host_mut()
            .decode_seekmap_audio_asset(&v.seekmap_path)
        {
            let _ = audio.play_voice(dec);
            self.gallery_ui.clock_last_voice_label = Some(v.name.clone());
        }
    }

    fn exit_gallery(&mut self, audio: &mut impl AudioOutputBackend) {
        if self.gallery_bgm_override_active {
            audio.stop_vn_all();
            self.gallery_bgm_override_active = false;
            if self.return_mode == PlayerOverlayMode::InGame {
                let active_bgm = self.runtime.vm().state().active_bgm;
                for (ch, tid_opt) in active_bgm.iter().enumerate() {
                    if let Some(tid) = tid_opt {
                        if let Ok(Some(track)) = self.runtime.host().decode_bgm(ch as u8, *tid) {
                            audio.set_bgm_looping(ch as u8, true);
                            let _ = audio.play_bgm_faded(ch as u8, track.decoded, 0.8, 250);
                        }
                    }
                }
            }
        } else if self.return_mode != PlayerOverlayMode::InGame {
            audio.stop_vn_all();
        }
        self.gallery_ui.music_now_playing = None;
        self.play_ui_sfx(UiSfxKind::Cancel, audio);
        self.overlay_mode = self.return_mode;
    }

    fn handle_settings_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        match action {
            PlayerAction::NavigateUp => {
                self.settings_selected =
                    (self.settings_selected + SETTINGS_ROW_COUNT - 1) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                self.settings_selected = (self.settings_selected + 1) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateLeft => {
                self.adjust_setting_row(self.settings_selected, -1, audio);
            }
            PlayerAction::NavigateRight | PlayerAction::Advance => {
                self.adjust_setting_row(self.settings_selected, 1, audio);
            }
            PlayerAction::CancelOrHideUi => {
                self.persist_settings();
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.overlay_mode = self.return_mode;
            }
            _ => {}
        }
    }

    /// Sets the exact proportional value of a slider-backed Settings row from virtual X (`224..=360`).
    /// Returns `true` if `row` is a slider row and `vx` mapped onto its slider track.
    pub fn set_settings_slider_from_virtual_x(
        &mut self,
        row: usize,
        vx: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> bool {
        if !(SETTINGS_SLIDER_X..=(SETTINGS_SLIDER_X + SETTINGS_SLIDER_W)).contains(&vx) {
            return false;
        }
        let t = ((vx - SETTINGS_SLIDER_X) / SETTINGS_SLIDER_W).clamp(0.0, 1.0);
        match row {
            0 => self.settings.master_volume = t,
            1 => self.settings.bgm_volume = t,
            2 => self.settings.se_volume = t,
            3 => self.settings.voice_volume = t,
            4 => self.settings.typewriter_chars_per_sec = 10.0 + t * 230.0,
            5 => self.settings.auto_advance_delay_secs = 0.2 + t * 5.8,
            10 => self.settings.font_scale = 0.8 + t * 0.6,
            11 => self.settings.dialogue_box_opacity = 0.35 + t * 0.65,
            _ => return false,
        }
        self.persist_settings();
        self.sync_audio_settings(audio);
        self.play_ui_sfx(UiSfxKind::Cursor, audio);
        true
    }

    fn adjust_setting_row(&mut self, row: usize, dir: isize, audio: &mut impl AudioOutputBackend) {
        let d = if dir < 0 { -1.0f32 } else { 1.0f32 };
        match row {
            0 => {
                self.settings.master_volume =
                    (self.settings.master_volume + d * 0.05).clamp(0.0, 1.0)
            }
            1 => self.settings.bgm_volume = (self.settings.bgm_volume + d * 0.05).clamp(0.0, 1.0),
            2 => self.settings.se_volume = (self.settings.se_volume + d * 0.05).clamp(0.0, 1.0),
            3 => {
                self.settings.voice_volume = (self.settings.voice_volume + d * 0.05).clamp(0.0, 1.0)
            }
            4 => {
                self.settings.typewriter_chars_per_sec =
                    (self.settings.typewriter_chars_per_sec + d * 15.0).clamp(10.0, 240.0);
            }
            5 => {
                self.settings.auto_advance_delay_secs =
                    (self.settings.auto_advance_delay_secs + d * 0.2).clamp(0.2, 6.0);
            }
            6 => self.settings.skip_unread = !self.settings.skip_unread,
            7 => self.settings.unlock_all_gallery = !self.settings.unlock_all_gallery,
            8 => {
                // Reset custom font back to system default if set
                if self.settings.custom_font_path.is_some() {
                    let _ = self.set_custom_font(None, true);
                } else {
                    self.notify(
                        "Pass --font <path.ttf> or edit settings.json to set a custom font",
                    );
                }
            }
            9 => self.settings.show_ruby = !self.settings.show_ruby,
            10 => {
                self.settings.font_scale = (self.settings.font_scale + d * 0.05).clamp(0.8, 1.4);
            }
            11 => {
                self.settings.dialogue_box_opacity =
                    (self.settings.dialogue_box_opacity + d * 0.05).clamp(0.35, 1.0);
            }
            12 => {
                self.settings.confirm_destructive_actions =
                    !self.settings.confirm_destructive_actions;
            }
            13 => self.settings.fullscreen = !self.settings.fullscreen,
            _ => return,
        }
        self.persist_settings();
        self.sync_audio_settings(audio);
        self.play_ui_sfx(UiSfxKind::Cursor, audio);
    }

    /// Pans the Route Flowchart scroll offset by `(dx_virtual, dy_virtual)` in virtual `480×272` units.
    pub fn pan_flowchart(&mut self, dx_virtual: f32, dy_virtual: f32) {
        if self.overlay_mode != PlayerOverlayMode::Flowchart {
            return;
        }
        self.flowchart_scroll.0 = (self.flowchart_scroll.0 + dx_virtual).max(0.0);
        self.flowchart_scroll.1 = (self.flowchart_scroll.1 + dy_virtual).max(0.0);
    }

    /// Updates the Flowchart search query and jumps selection to the first matching node, if any.
    pub fn set_flowchart_search(&mut self, query: &str) {
        self.flowchart_search_query = query.trim().to_string();
        if let Some(&first_idx) = self.matching_flowchart_indices().first() {
            self.flowchart_selected = first_idx;
            self.scroll_flowchart_to_selected();
        }
    }

    /// Clears the active Flowchart search filter query.
    pub fn clear_flowchart_search(&mut self) {
        self.flowchart_search_query.clear();
    }

    /// Returns node indices matching `flowchart_search_query` (case-insensitive over id, title, script stem).
    pub fn matching_flowchart_indices(&self) -> Vec<usize> {
        let Some(ref graph) = self.flowchart else {
            return Vec::new();
        };
        let q = self.flowchart_search_query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return (0..graph.nodes.len()).collect();
        }
        graph
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| {
                n.id.to_ascii_lowercase().contains(&q)
                    || n.title.to_ascii_lowercase().contains(&q)
                    || n.script_stem.to_ascii_lowercase().contains(&q)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// Handles mouse-wheel scrolling across Backlog, Flowchart, Gallery lists, Save/Load pages, and Settings.
    pub fn handle_mouse_wheel(&mut self, delta_lines: i32, audio: &mut dyn AudioOutputBackend) {
        if delta_lines == 0 {
            return;
        }
        match self.overlay_mode {
            PlayerOverlayMode::InGame => {
                if self.runtime.backlog_open || delta_lines > 0 {
                    self.scroll_backlog(delta_lines as isize);
                }
            }
            PlayerOverlayMode::Flowchart => {
                self.flowchart_scroll.1 =
                    (self.flowchart_scroll.1 - delta_lines as f32 * 24.0).max(0.0);
            }
            PlayerOverlayMode::Gallery => {
                let step = if self.gallery_ui.tab == GalleryTab::Cg {
                    if delta_lines > 0 {
                        -3
                    } else {
                        3
                    }
                } else if delta_lines > 0 {
                    -1
                } else {
                    1
                };
                self.step_gallery_selection(step);
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                let total_pages = SAVE_TOTAL_ROWS.div_ceil(6) as i32;
                let page = (self.load_slot_selected / 6) as i32;
                let delta_page = if delta_lines > 0 { -1 } else { 1 };
                let next_page = (page + delta_page).rem_euclid(total_pages) as usize;
                self.load_slot_selected = next_page * 6;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::Settings => {
                let step = if delta_lines > 0 {
                    SETTINGS_ROW_COUNT - 1
                } else {
                    1
                };
                self.settings_selected = (self.settings_selected + step) % SETTINGS_ROW_COUNT;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerOverlayMode::TitleMenu => {}
        }
    }

    /// Handles pointer hover movement in physical surface pixels.
    pub fn handle_pointer_moved(&mut self, px: f32, py: f32) {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            return;
        };
        if let Some((pending, _)) = self.pending_confirm {
            if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                match hit.index {
                    HIT_CONFIRM_OK => self.pending_confirm = Some((pending, true)),
                    HIT_CONFIRM_CANCEL => self.pending_confirm = Some((pending, false)),
                    _ => {}
                }
            }
            return;
        }
        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < TitleMenuItem::ALL.len() {
                        self.title_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < SAVE_TOTAL_ROWS {
                        self.load_slot_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::Settings => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if hit.index < SETTINGS_ROW_COUNT {
                        self.settings_selected = hit.index;
                    }
                }
            }
            PlayerOverlayMode::Flowchart | PlayerOverlayMode::Gallery => {}
            PlayerOverlayMode::InGame => {
                if self.runtime.backlog_open || self.runtime.ui_hidden || self.inventory_open {
                    return;
                }
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    if let Some(ref mut ch) = self.runtime.host_mut().state.choice {
                        ch.selected = hit.index;
                    } else if let Some(ref mut ois) = self.runtime.host_mut().state.ois_choice {
                        ois.selected = hit.index;
                    } else if let Some(ref mut mp) = self.runtime.host_mut().state.mp_topic_menu {
                        if mp.expanded_topic.is_some() {
                            mp.selected_option = hit.index;
                        } else {
                            mp.selected_topic = hit.index;
                        }
                    }
                }
            }
        }
    }

    /// Handles a primary pointer click or touch tap in physical surface pixels.
    pub fn handle_pointer_tap(
        &mut self,
        px: f32,
        py: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> Option<TouchHudButton> {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            if self.overlay_mode == PlayerOverlayMode::InGame && self.runtime.ui_hidden {
                self.runtime.ui_hidden = false;
            }
            return None;
        };

        // Route active confirmation dialog clicks/taps before underlying overlays
        if self.pending_confirm.is_some() {
            if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                match hit.index {
                    HIT_CONFIRM_OK | HIT_ACTION_A | 0 => {
                        self.handle_confirm_action(PlayerAction::ChooseIndex(0), audio)
                    }
                    HIT_CONFIRM_CANCEL | HIT_ACTION_B | HIT_BACK | 1 => {
                        self.handle_confirm_action(PlayerAction::ChooseIndex(1), audio)
                    }
                    _ => {}
                }
            }
            return None;
        }

        // Route clicks/taps to active native overlay first
        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx < TitleMenuItem::ALL.len() {
                        self.title_selected = idx;
                        self.activate_title_item(idx, audio);
                    }
                }
                return None;
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx == HIT_ACTION_A && self.return_mode == PlayerOverlayMode::InGame {
                        self.overlay_mode = if self.overlay_mode == PlayerOverlayMode::SaveSlot {
                            PlayerOverlayMode::LoadSlot
                        } else {
                            PlayerOverlayMode::SaveSlot
                        };
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx == HIT_ACTION_B {
                        // Previous page (6 slots per page)
                        let page = self.load_slot_selected / 6;
                        let next_page = (page + 2 - 1) % 2;
                        self.load_slot_selected = next_page * 6;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx == HIT_ACTION_C {
                        // Next page
                        let page = self.load_slot_selected / 6;
                        let next_page = (page + 1) % 2;
                        self.load_slot_selected = next_page * 6;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    } else if idx >= HIT_DELETE_BASE {
                        let row = idx - HIT_DELETE_BASE;
                        if (1..SAVE_TOTAL_ROWS).contains(&row) {
                            let slot = row - 1;
                            if self.save_manager.slot_path(slot).is_file() {
                                self.request_confirm(PendingConfirmAction::DeleteSave(slot), audio);
                            }
                        }
                    } else if idx < SAVE_TOTAL_ROWS {
                        self.load_slot_selected = idx;
                        self.activate_load_slot_row(idx, audio);
                    }
                }
                return None;
            }
            PlayerOverlayMode::Flowchart => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx == HIT_ACTION_A {
                        self.jump_to_selected_flowchart_node(audio);
                    } else if idx < HIT_BACK {
                        if self.flowchart_selected == idx {
                            self.jump_to_selected_flowchart_node(audio);
                        } else {
                            self.flowchart_selected = idx;
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                    }
                }
                return None;
            }
            PlayerOverlayMode::Gallery => {
                self.handle_gallery_tap(vx, vy, audio);
                return None;
            }
            PlayerOverlayMode::Settings => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    if idx == HIT_BACK {
                        self.persist_settings();
                        self.play_ui_sfx(UiSfxKind::Cancel, audio);
                        self.overlay_mode = self.return_mode;
                    } else if idx < SETTINGS_ROW_COUNT {
                        self.settings_selected = idx;
                        if !self.set_settings_slider_from_virtual_x(idx, vx, audio) {
                            let is_slider = idx <= 5 || idx == 10 || idx == 11;
                            let dir = if is_slider && vx < SETTINGS_SLIDER_X {
                                -1
                            } else {
                                1
                            };
                            self.adjust_setting_row(idx, dir, audio);
                        }
                    }
                }
                return None;
            }
            PlayerOverlayMode::InGame => {}
        }

        if self.runtime.ui_hidden {
            self.runtime.ui_hidden = false;
            return None;
        }

        // 1. Mobile Touch HUD bar buttons
        if self.show_touch_hud {
            if let Some(hud_hit) = self.hud_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                let btn = hud_hit.button;
                match btn {
                    TouchHudButton::Menu => {
                        self.handle_action(PlayerAction::OpenTitleMenu, audio);
                    }
                    TouchHudButton::Auto => self.handle_action(PlayerAction::ToggleAuto, audio),
                    TouchHudButton::SkipRead => {
                        self.handle_action(PlayerAction::ToggleSkipRead, audio)
                    }
                    TouchHudButton::Backlog => {
                        self.handle_action(PlayerAction::ToggleBacklog, audio)
                    }
                    TouchHudButton::QuickSave => self.handle_action(PlayerAction::QuickSave, audio),
                    TouchHudButton::QuickLoad => self.handle_action(PlayerAction::QuickLoad, audio),
                    TouchHudButton::HideUi => {
                        self.handle_action(PlayerAction::ToggleUiHidden, audio)
                    }
                    TouchHudButton::SwitchDisc => {
                        self.handle_action(PlayerAction::SwitchDisc, audio)
                    }
                }
                return Some(btn);
            }
        }

        if self.inventory_open {
            self.inventory_open = false;
            return None;
        }
        if self.runtime.backlog_open {
            if let Some(hit) = self.backlog_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                let entry_idx = hit.index;
                self.replay_backlog_entry(entry_idx, audio);
                return None;
            }
            self.runtime.backlog_open = false;
            return None;
        }

        match *self.runtime.block() {
            RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::MpTopicMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.choose(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
                if *self.runtime.block() == RuntimeBlock::OisChoice {
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                    }
                }
            }
            RuntimeBlock::MapSelect => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.select_map_place(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
            }
            RuntimeBlock::AaaChoice => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.resolve_aaa_choice(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
            }
            RuntimeBlock::Tsukkomi => {
                let _ = self.runtime.click_tsukkomi_virtual(vx, vy);
                self.dispatch_audio(audio);
            }
            _ => {
                if self.runtime.state().ois_active
                    && !self.runtime.state().live2d_portraits.is_empty()
                    && vy < 184.0
                {
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                        return None;
                    }
                }
                self.handle_ingame_action(PlayerAction::Advance, audio);
            }
        }
        None
    }

    fn handle_gallery_tap(&mut self, vx: f32, vy: f32, audio: &mut impl AudioOutputBackend) {
        if self.gallery_ui.cg_fullscreen.is_some() {
            if vx < VIRTUAL_WIDTH * 0.3 {
                self.handle_gallery_action(PlayerAction::NavigateLeft, audio);
            } else if vx > VIRTUAL_WIDTH * 0.7 {
                self.handle_gallery_action(PlayerAction::NavigateRight, audio);
            } else {
                self.gallery_ui.cg_fullscreen = None;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            }
            return;
        }

        let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) else {
            return;
        };
        let idx = hit.index;
        if idx == HIT_BACK {
            if self.gallery_ui.tab == GalleryTab::ToradoraExtras
                && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
            {
                audio.stop_voice();
                self.gallery_ui.toradora_tab = ToradoraExtraTab::CardAlbum;
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
            } else {
                self.exit_gallery(audio);
            }
            return;
        }
        if (HIT_TAB_BASE..HIT_SUBTAB_BASE).contains(&idx) {
            let tab_idx = idx - HIT_TAB_BASE;
            let tabs = self.available_gallery_tabs();
            if let Some(&tab) = tabs.get(tab_idx) {
                self.gallery_ui.tab = tab;
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
                if tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum
                    && self.gallery_ui.card_rig_preview.is_none()
                    && self.gallery_ui.card_tex_preview.is_none()
                {
                    self.load_selected_toradora_card();
                }
            }
            return;
        }
        if (HIT_SUBTAB_BASE..HIT_ACTION_A).contains(&idx) {
            let sub = idx - HIT_SUBTAB_BASE;
            match self.gallery_ui.tab {
                GalleryTab::Music => {
                    self.gallery_ui.music_commentary_mode = sub == 1;
                    self.gallery_ui.music_selected = 0;
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                GalleryTab::ToradoraExtras => {
                    self.gallery_ui.toradora_tab = match sub {
                        0 => ToradoraExtraTab::CardAlbum,
                        1 => ToradoraExtraTab::VoiceGallery,
                        _ => ToradoraExtraTab::MpClock,
                    };
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    match self.gallery_ui.toradora_tab {
                        ToradoraExtraTab::CardAlbum => self.load_selected_toradora_card(),
                        ToradoraExtraTab::MpClock => self.ensure_toradora_clock_ready(),
                        ToradoraExtraTab::VoiceGallery => {}
                    }
                }
                _ => {}
            }
            return;
        }
        if idx >= HIT_ACTION_A {
            match self.gallery_ui.tab {
                GalleryTab::Music => match idx {
                    HIT_ACTION_A => {
                        if audio.is_bgm_playing(0) || audio.is_bgm_paused(0) {
                            audio.toggle_bgm_pause(0);
                        } else {
                            self.play_selected_gallery_music(audio);
                        }
                    }
                    HIT_ACTION_B => {
                        audio.stop_bgm(0);
                        self.gallery_ui.music_now_playing = None;
                    }
                    HIT_ACTION_C => {
                        let next = !audio.is_bgm_looping(0);
                        audio.set_bgm_looping(0, next);
                    }
                    _ => {}
                },
                GalleryTab::ToradoraExtras
                    if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum =>
                {
                    match idx {
                        HIT_ACTION_A => {
                            self.gallery_ui.card_auto_spin = false;
                            self.gallery_ui.card_yaw_deg =
                                (self.gallery_ui.card_yaw_deg - 24.0).rem_euclid(360.0);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_B => {
                            self.gallery_ui.card_auto_spin = false;
                            self.gallery_ui.card_yaw_deg =
                                (self.gallery_ui.card_yaw_deg + 24.0).rem_euclid(360.0);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_C => {
                            self.gallery_ui.card_zoom_distance =
                                (self.gallery_ui.card_zoom_distance - 0.35).clamp(1.4, 5.5);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_D => {
                            self.gallery_ui.card_zoom_distance =
                                (self.gallery_ui.card_zoom_distance + 0.35).clamp(1.4, 5.5);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_E => {
                            self.cycle_toradora_card_motion();
                            self.play_ui_sfx(UiSfxKind::Confirm, audio);
                        }
                        HIT_ACTION_F => {
                            self.cycle_toradora_card_geo2_prop();
                            self.play_ui_sfx(UiSfxKind::Confirm, audio);
                        }
                        _ => {}
                    }
                }
                GalleryTab::ToradoraExtras
                    if self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock =>
                {
                    match idx {
                        HIT_ACTION_A => {
                            self.cycle_toradora_clock_character(-1);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_B => {
                            self.cycle_toradora_clock_character(1);
                            self.play_ui_sfx(UiSfxKind::Cursor, audio);
                        }
                        HIT_ACTION_C => self.play_toradora_clock_voice(audio),
                        _ => {}
                    }
                }
                _ => {}
            }
            return;
        }

        // Normal content item click
        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                self.gallery_ui.cg_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::Music => {
                self.gallery_ui.music_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::Movies => {
                self.gallery_ui.movie_selected = idx;
                self.activate_gallery_selection(audio);
            }
            GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                ToradoraExtraTab::CardAlbum => {
                    self.gallery_ui.card_selected = idx;
                    self.load_selected_toradora_card();
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
                ToradoraExtraTab::VoiceGallery => {
                    self.gallery_ui.voice_selected = idx;
                    self.activate_gallery_selection(audio);
                }
                ToradoraExtraTab::MpClock => {}
            },
        }
    }

    /// Builds all world, Live2D, MotionPortrait/3D rig, video, and HiDPI UI draw commands
    /// (covering both in-game VN mode and all Milestone 7 native overlays), uploads textures and
    /// dirty glyphs, and renders the full frame via `SceneCompositor`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        compositor: &mut SceneCompositor,
        surface_w: u32,
        surface_h: u32,
        top_inset_px: f32,
    ) {
        self.render_scene_with_audio(
            device,
            queue,
            encoder,
            target_view,
            compositor,
            surface_w,
            surface_h,
            top_inset_px,
            None,
        );
    }

    /// Same as [`Self::render_scene`], additionally reading live BGM progress & loop status from
    /// `audio` when rendering the Extras Music & Cast Commentary Player or Clock Mode.
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene_with_audio(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        compositor: &mut SceneCompositor,
        surface_w: u32,
        surface_h: u32,
        top_inset_px: f32,
        audio: Option<&dyn AudioOutputBackend>,
    ) {
        if self.compositor_cache_dirty {
            compositor.clear_texture_cache();
            self.portrait_gpu_keys.clear();
            self.compositor_cache_dirty = false;
        }
        if self.transition_snapshot_dirty {
            compositor.invalidate_transition_snapshot();
            self.transition_snapshot_dirty = false;
        }
        self.glyph_atlas.begin_frame();

        let usable_h = ((surface_h as f32) - top_inset_px).max(1.0) as u32;
        let mut vp = ViewportRect::fit_aspect(surface_w, usable_h);
        vp.surface_height = surface_h.max(1) as f32;
        vp.offset_y += top_inset_px;
        self.last_viewport = vp;

        let mut commands: Vec<DrawCommand> = Vec::with_capacity(512);
        let mut ui_quads: Vec<QuadCommand> = Vec::with_capacity(256);
        self.choice_hit_rects.clear();
        self.backlog_hit_rects.clear();
        self.hud_hit_rects.clear();

        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                self.render_title_overlay(device, queue, compositor, &mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                self.render_load_slot_overlay(device, queue, compositor, &mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::Flowchart => {
                self.render_flowchart_overlay(&mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::Gallery => {
                self.render_gallery_overlay(
                    device,
                    queue,
                    compositor,
                    &mut commands,
                    &mut ui_quads,
                    vp.scale,
                    audio,
                );
            }
            PlayerOverlayMode::Settings => {
                self.render_settings_overlay(&mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::InGame => {
                self.render_ingame_scene(
                    device,
                    queue,
                    compositor,
                    &mut commands,
                    &mut ui_quads,
                    vp.scale,
                );
            }
        }

        if self.debug_overlay_visible && self.overlay_mode != PlayerOverlayMode::InGame {
            self.render_debug_inspector(&mut ui_quads, vp.scale, &[]);
        }

        if let Some((ref msg, rem)) = self.toast_message {
            let a = rem.clamp(0.0, 1.0);
            if a > 0.01 && !msg.is_empty() {
                let font_size = 8.2;
                let max_text_w = 260.0;
                let fitted = self
                    .glyph_atlas
                    .truncate_plain_text(msg, max_text_w, font_size, vp.scale);
                let tw = self
                    .glyph_atlas
                    .measure_plain_width(&fitted, font_size, vp.scale);
                let toast_w = (tw + 20.0).clamp(72.0, VIRTUAL_WIDTH - 24.0);
                let toast_h = 15.5;
                let toast_x = (468.0 - toast_w).max(12.0);
                let toast_y = if self.overlay_mode == PlayerOverlayMode::InGame
                    && !self.runtime.backlog_open
                {
                    152.0
                } else if self.overlay_mode == PlayerOverlayMode::Flowchart {
                    204.0
                } else {
                    228.0
                };
                push_panel_box(
                    &mut ui_quads,
                    [toast_x, toast_y, toast_w, toast_h],
                    [0.04, 0.07, 0.14, 0.90 * a],
                    [0.58, 0.84, 1.0, 0.80 * a],
                    0.8,
                    0.26 * a,
                    true,
                );
                ui_quads.push(QuadCommand::solid_hud(
                    [toast_x, toast_y, 2.5, toast_h],
                    [0.50, 0.88, 1.0, 0.95 * a],
                ));
                self.glyph_atlas.push_plain_text(
                    &mut ui_quads,
                    &fitted,
                    toast_x + (toast_w - tw) * 0.5,
                    toast_y + 3.2,
                    font_size,
                    vp.scale,
                    [1.0, 0.98, 0.92, a],
                    true,
                );
            }
        }

        if let Some((pending, selected_confirm)) = self.pending_confirm {
            self.choice_hit_rects = push_confirm_dialog_ui(
                &mut ui_quads,
                &mut self.glyph_atlas,
                &ConfirmDialogView {
                    title: pending.title(),
                    message: pending.message(),
                    confirm_label: pending.confirm_label(),
                    cancel_label: "Cancel",
                    selected_confirm,
                    destructive: pending.is_destructive(),
                },
                vp.scale,
            );
        }

        // Upload updated HiDPI glyph atlas only when new glyphs were rasterized
        if self.glyph_atlas.is_dirty() {
            let (aw, ah) = self.glyph_atlas.dimensions();
            compositor.update_glyph_atlas(device, queue, aw, ah, self.glyph_atlas.rgba_bytes());
            self.glyph_atlas.clear_dirty();
        }

        let clear_color = wgpu::Color {
            r: 0.03,
            g: 0.035,
            b: 0.05,
            a: 1.0,
        };

        if self.overlay_mode == PlayerOverlayMode::InGame {
            let post_effect = self.runtime.state().build_post_effect_state();
            let capture_prev = self
                .runtime
                .host_mut()
                .state
                .scene_transition
                .take_snapshot_flag();
            let state = self.runtime.state();
            // Camera pan/zoom stay in world space; camera shake is applied uniformly in the GPU post pass.
            let camera = CameraTransform {
                offset_x: state.camera.offset_x,
                offset_y: state.camera.offset_y,
                zoom: state.camera.zoom,
            };
            let ui_cmds: Vec<DrawCommand> = ui_quads.into_iter().map(DrawCommand::Quad).collect();
            compositor.render_scene_and_ui_with_effects(
                device,
                queue,
                encoder,
                target_view,
                vp,
                camera,
                &commands,
                &ui_cmds,
                post_effect,
                capture_prev,
                clear_color,
            );
        } else {
            // For overlay screens (such as Toradora Card Viewer 3D rig preview), render overlay UI
            // quads first and any preview 3D meshes in `commands` cleanly on top (with depth buffer),
            // except Clock Mode where `commands` holds the full-screen backdrop + bust behind the HUD!
            let clock_mode = self.overlay_mode == PlayerOverlayMode::Gallery
                && self.gallery_ui.tab == GalleryTab::ToradoraExtras
                && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock;
            let ordered: Vec<DrawCommand> = if clock_mode {
                commands
                    .into_iter()
                    .chain(ui_quads.into_iter().map(DrawCommand::Quad))
                    .collect()
            } else {
                ui_quads
                    .into_iter()
                    .map(DrawCommand::Quad)
                    .chain(commands)
                    .collect()
            };
            compositor.render_commands(
                device,
                queue,
                encoder,
                target_view,
                vp,
                CameraTransform::default(),
                &ordered,
                clear_color,
            );
        }
    }

    fn render_debug_inspector(&mut self, ui: &mut Vec<QuadCommand>, scale: f32, actors: &[String]) {
        let runtime = &self.runtime;
        let vm = runtime.vm().state();
        let d = runtime.diagnostics();
        let s = runtime.state();
        let trace: Vec<_> = d
            .trace()
            .iter()
            .skip(d.trace().len().saturating_sub(12))
            .map(|op| runtime.host().expand_trace(op).summary())
            .collect();
        let layers: Vec<_> = s
            .layers
            .values()
            .filter(|l| l.visible)
            .map(|l| {
                format!(
                    "{:?} #{} α{:.2} {}",
                    l.layer,
                    l.image_id,
                    l.alpha,
                    l.asset_path.as_deref().unwrap_or("unresolved")
                )
            })
            .collect();
        let mut audio = Vec::new();
        for (i, label) in s.active_bgm_label.iter().enumerate() {
            if let Some(label) = label {
                audio.push(format!("BGM {i} {label}"));
            }
        }
        if let Some(voice) = &s.active_voice_label {
            audio.push(format!("Voice {voice}"));
        } else if let Some(v) = &s.dialogue {
            if v.voice_id >= 0 || v.voicepack_entry.is_some() {
                audio.push(format!(
                    "Voice #{} {:.0}ms lip={}",
                    v.voice_id,
                    v.voice_elapsed_ms,
                    v.voicepack_entry.is_some()
                ));
            }
        }
        if let Some(se) = &s.last_se_label {
            audio.push(format!("SE {se}"));
        }
        let warnings = d.warnings_and_errors();
        let diagnostics: Vec<_> = warnings
            .iter()
            .skip(warnings.len().saturating_sub(3))
            .map(|e| ogw_gfx::DebugDiagnosticView {
                is_error: e.severity == crate::DiagnosticSeverity::Error,
                message: &e.message,
            })
            .collect();
        let view = ogw_gfx::DebugInspectorView {
            disc_id: runtime.host().disc_id(),
            generation: &format!("{:?}", runtime.host().generation()),
            script_stem: runtime
                .host()
                .resolved_scripts()
                .get(vm.script_id)
                .map_or("?", |r| r.stem.as_str()),
            pc: vm.pc,
            frame_ms: self.frame_ms,
            fps: if self.frame_ms > 0.0 {
                1000.0 / self.frame_ms
            } else {
                0.0
            },
            warnings: d.counters.warnings,
            errors: d.counters.errors,
            trace: &trace,
            layers: &layers,
            actors,
            audio: &audio,
            diagnostics: &diagnostics,
        };
        ogw_gfx::push_debug_inspector_ui(ui, &mut self.glyph_atlas, &view, scale);
    }

    fn render_title_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        let backdrop_key = if let Some(ref bg) = self.title_backdrop {
            if let Some(img) = bg.layers.first() {
                let key = format!("title_bg#{}", bg.path);
                if img.width == 512 && img.height == 272 {
                    // Crop the 32 px right-edge PSP padding strip (`512x272` -> `480x272`).
                    let crop_w = 480usize;
                    let src_w = 512usize;
                    let h = 272usize;
                    let mut cropped = Vec::with_capacity(crop_w * h * 4);
                    for y in 0..h {
                        let start = y * src_w * 4;
                        cropped.extend_from_slice(&img.rgba[start..start + crop_w * 4]);
                    }
                    compositor.ensure_texture(
                        device,
                        queue,
                        &key,
                        crop_w as u32,
                        h as u32,
                        &cropped,
                    );
                } else {
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                }
                Some(key)
            } else {
                None
            }
        } else {
            None
        };

        let (logo_key, logo_aspect) = if let Some(ref logo) = self.title_logo {
            if let Some(img) = logo.layers.first() {
                let key = format!("title_logo#{}", logo.path);
                compositor.ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                let aspect = img.width as f32 / img.height.max(1) as f32;
                (Some(key), aspect)
            } else {
                (None, 2.0)
            }
        } else {
            (None, 2.0)
        };

        let disc_id = self.runtime.host().disc_id().to_string();
        let game_title = lookup_known_game(&disc_id)
            .map(|g| g.title.to_string())
            .or_else(|| {
                self.runtime
                    .host()
                    .tables()
                    .envpsp
                    .as_ref()
                    .map(|e| e.active_title().to_string())
            })
            .unwrap_or_else(|| disc_id.clone());

        let gen_label = format_generation_label(self.runtime.host().generation());
        let disc_info = if self.runtime.can_switch_disc() {
            format!(
                "{disc_id} • Disc {}/{} • {gen_label}",
                self.runtime.active_disc_index() + 1,
                self.runtime.disc_count(),
            )
        } else {
            format!("{disc_id} • {gen_label}")
        };

        let has_save = self.save_manager.has_any_save(SAVE_SLOT_COUNT);
        let can_switch = self.runtime.can_switch_disc();
        let items: Vec<TitleMenuItemView<'_>> = TitleMenuItem::ALL
            .iter()
            .enumerate()
            .map(|(i, &it)| {
                let enabled = match it {
                    TitleMenuItem::Continue => has_save,
                    TitleMenuItem::DiscSwitch => can_switch,
                    _ => true,
                };
                TitleMenuItemView {
                    index: i,
                    label: it.label(),
                    enabled,
                    selected: self.title_selected == i,
                }
            })
            .collect();

        let footer_hint = if self.show_touch_hud {
            "Tap Menu Item to Start  |  Switch Disc in Menu"
        } else {
            "Up/Down/Click: Select  |  Enter/Space: Confirm  |  F8: Disc Switch"
        };

        self.choice_hit_rects = push_title_screen_ui(
            ui_quads,
            &mut self.glyph_atlas,
            &TitleScreenView {
                game_title: &game_title,
                subtitle: &disc_info,
                backdrop_tex_key: backdrop_key.as_deref(),
                logo_tex_key: logo_key.as_deref(),
                logo_aspect,
                items: &items,
                footer_hint,
            },
            vp_scale,
        );
    }

    fn render_load_slot_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        const TOTAL_ROWS: usize = SAVE_TOTAL_ROWS;
        const PER_PAGE: usize = 6;
        let page = (self.load_slot_selected / PER_PAGE).min(1);
        let page_start = page * PER_PAGE;
        let page_end = (page_start + PER_PAGE).min(TOTAL_ROWS);

        let slots = self.save_manager.list_slots(TOTAL_ROWS - 1);
        let q_info = self.save_manager.quicksave_info();

        struct SlotRowOwned {
            index: usize,
            label: String,
            summary: String,
            disc_id: String,
            chapter_title: String,
            play_time: String,
            dialogue_preview: String,
            saved_at_label: String,
            allow_delete: bool,
            thumb_tex_key: Option<String>,
            populated: bool,
        }

        let mut owned: Vec<SlotRowOwned> = Vec::with_capacity(page_end - page_start);

        for row_idx in page_start..page_end {
            let (label, info_opt) = if row_idx == 0 {
                ("Quick Save".to_string(), q_info.as_ref())
            } else {
                let s = row_idx - 1;
                (
                    format!("Slot {}", s + 1),
                    slots.iter().find(|item| item.slot == s),
                )
            };

            if let Some(info) = info_opt {
                let thumb_tex_key = if info.thumbnail_path.is_some() {
                    let needs_reload =
                        self.slot_thumb_cache
                            .get(&row_idx)
                            .is_none_or(|(ts, gen, _)| {
                                *ts != info.saved_at_unix || *gen != self.slot_thumb_cache_gen
                            });
                    if needs_reload {
                        let loaded = if row_idx == 0 {
                            self.save_manager.load_quicksave_thumbnail()
                        } else {
                            self.save_manager.load_slot_thumbnail(row_idx - 1)
                        };
                        if let Some(img) = loaded {
                            self.slot_thumb_cache.insert(
                                row_idx,
                                (info.saved_at_unix, self.slot_thumb_cache_gen, img),
                            );
                        }
                    }
                    if let Some((ts, gen, img)) = self.slot_thumb_cache.get(&row_idx) {
                        let key = format!("save_thumb_{row_idx}_{ts}_{gen}");
                        compositor
                            .upsert_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        Some(key)
                    } else {
                        None
                    }
                } else {
                    None
                };

                let chapter = info
                    .chapter_title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&info.script_name)
                    .to_string();
                let play_time = format_play_time(info.play_time_secs);
                let preview = if !info.dialogue_preview.is_empty() {
                    info.dialogue_preview.clone()
                } else {
                    info.last_dialogue.replace('\n', " ")
                };
                owned.push(SlotRowOwned {
                    index: row_idx,
                    label,
                    summary: format!("[{}] {}", info.disc_id, info.script_name),
                    disc_id: info.disc_id.clone(),
                    chapter_title: chapter,
                    play_time,
                    dialogue_preview: preview,
                    saved_at_label: format_saved_timestamp(info.saved_at_unix),
                    allow_delete: row_idx >= 1,
                    thumb_tex_key,
                    populated: true,
                });
            } else {
                owned.push(SlotRowOwned {
                    index: row_idx,
                    label,
                    summary: "(empty)".into(),
                    disc_id: String::new(),
                    chapter_title: String::new(),
                    play_time: String::new(),
                    dialogue_preview: String::new(),
                    saved_at_label: String::new(),
                    allow_delete: false,
                    thumb_tex_key: None,
                    populated: false,
                });
            }
        }

        let rows: Vec<LoadSlotRowView<'_>> = owned
            .iter()
            .map(|r| LoadSlotRowView {
                index: r.index,
                label: &r.label,
                summary: &r.summary,
                disc_id: &r.disc_id,
                chapter_title: &r.chapter_title,
                play_time: &r.play_time,
                dialogue_preview: &r.dialogue_preview,
                thumb_tex_key: r.thumb_tex_key.as_deref(),
                populated: r.populated,
                selected: self.load_slot_selected == r.index,
            })
            .collect();
        let extras: Vec<SaveSlotCardExtras<'_>> = owned
            .iter()
            .map(|r| SaveSlotCardExtras {
                saved_at_label: &r.saved_at_label,
                allow_delete: r.allow_delete,
            })
            .collect();

        let is_save = self.overlay_mode == PlayerOverlayMode::SaveSlot;
        let can_toggle = self.return_mode == PlayerOverlayMode::InGame;
        self.choice_hit_rects = push_save_load_slot_overlay_v2(
            ui_quads,
            &mut self.glyph_atlas,
            is_save,
            can_toggle,
            &rows,
            &extras,
            page,
            TOTAL_ROWS.div_ceil(PER_PAGE),
            vp_scale,
        );
    }

    fn render_flowchart_overlay(&mut self, ui_quads: &mut Vec<QuadCommand>, vp_scale: f32) {
        self.ensure_flowchart_loaded();
        let visited = self.current_visited_flowchart_nodes();
        let unlock_all = self.settings.unlock_all_gallery;

        let Some(ref graph) = self.flowchart else {
            return;
        };
        let total = graph.nodes.len();
        let visited_cnt = graph.visited_count(&visited);
        let progress_label = if !self.flowchart_search_query.trim().is_empty() {
            let match_cnt = graph
                .nodes
                .iter()
                .filter(|n| {
                    let q = self.flowchart_search_query.trim().to_ascii_lowercase();
                    n.id.to_ascii_lowercase().contains(&q)
                        || n.title.to_ascii_lowercase().contains(&q)
                        || n.script_stem.to_ascii_lowercase().contains(&q)
                })
                .count();
            format!(
                "Search \"{}\": {match_cnt}/{total}",
                self.flowchart_search_query.trim()
            )
        } else if unlock_all {
            format!("{total}/{total} unlocked (Unlock All ON)")
        } else {
            format!("{visited_cnt}/{total} visited")
        };

        let id_to_idx: HashMap<&str, usize> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| (n.id.as_str(), i))
            .collect();
        let edge_views: Vec<FlowchartEdgeView> = graph
            .edges
            .iter()
            .filter_map(|e| {
                Some(FlowchartEdgeView {
                    from_idx: *id_to_idx.get(e.from_id.as_str())?,
                    to_idx: *id_to_idx.get(e.to_id.as_str())?,
                })
            })
            .collect();

        let node_views: Vec<FlowchartNodeView<'_>> = graph
            .nodes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let is_visited = graph.is_node_unlocked(n, &visited, false);
                let is_unlocked = graph.is_node_unlocked(n, &visited, unlock_all);
                let (kind_tag, accent_rgb) = match n.kind {
                    FlowchartNodeKind::Start => ("START", [0.42, 0.94, 0.62]),
                    FlowchartNodeKind::Chapter => ("CHAPTER", [0.48, 0.80, 1.0]),
                    FlowchartNodeKind::Branch => ("BRANCH", [1.0, 0.78, 0.36]),
                    FlowchartNodeKind::Requirement => ("REQ", [0.82, 0.56, 1.0]),
                    FlowchartNodeKind::Ending => ("ENDING", [1.0, 0.46, 0.68]),
                    FlowchartNodeKind::Extra => ("EXTRA", [0.52, 0.94, 0.90]),
                };
                FlowchartNodeView {
                    index: i,
                    id: &n.id,
                    title: &n.title,
                    script_stem: &n.script_stem,
                    column: n.column,
                    row: n.row,
                    kind_tag,
                    accent_rgb,
                    unlocked: is_unlocked,
                    visited: is_visited,
                    selected: self.flowchart_selected == i,
                }
            })
            .collect();

        let (sel_title, sel_meta, sel_unlocked) =
            if let Some(n) = graph.nodes.get(self.flowchart_selected) {
                let unlocked = graph.is_node_unlocked(n, &visited, unlock_all);
                let req_str = if n.requirements.is_empty() {
                    String::new()
                } else {
                    format!("  |  Req: {}", n.requirements.join(", "))
                };
                let title = if unlocked {
                    format!("{} — {}", n.id, n.title)
                } else {
                    format!("{} — [LOCKED]", n.id)
                };
                let meta = format!(
                    "Script #{:03} ({}) @ insn {}{}",
                    n.script_id, n.script_stem, n.insn_index, req_str
                );
                (title, meta, unlocked)
            } else {
                ("No flowchart nodes".into(), String::new(), false)
            };

        let header_title = if graph.generation == ogw_vfs::EngineGeneration::Gen2_0b {
            "TIMELINE / PHASE-JUMP FLOWCHART"
        } else {
            "ROUTE FLOWCHART"
        };
        self.choice_hit_rects = push_flowchart_overlay_ui(
            ui_quads,
            &mut self.glyph_atlas,
            &FlowchartOverlayView {
                header_title,
                progress_label: &progress_label,
                nodes: &node_views,
                edges: &edge_views,
                scroll_x: self.flowchart_scroll.0,
                scroll_y: self.flowchart_scroll.1,
                selected_detail_title: &sel_title,
                selected_detail_meta: &sel_meta,
                selected_unlocked: sel_unlocked,
            },
            vp_scale,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_gallery_overlay(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
        audio: Option<&dyn AudioOutputBackend>,
    ) {
        self.ensure_gallery_loaded();

        // 1. Fullscreen CG viewer mode
        if let Some((gidx, vidx)) = self.gallery_ui.cg_fullscreen {
            let (title, vcount, has_audio) = self
                .gallery_catalog
                .as_ref()
                .and_then(|c| c.cg_groups.get(gidx))
                .map(|g| {
                    (
                        g.title.clone(),
                        g.event_image_ids.len().max(g.loose_gim_paths.len()).max(1),
                        !g.commentary_ids.is_empty() || g.album_voice_path.is_some(),
                    )
                })
                .unwrap_or_else(|| ("Event CG".into(), 1, false));
            let tex_key = if let Some((_, _, ref asset)) = self.gallery_ui.cg_loaded_full {
                if let Some(img) = asset.layers.first() {
                    let key = format!("gal_cg#{}", asset.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    Some(key)
                } else {
                    None
                }
            } else {
                None
            };
            push_cg_fullscreen_ui(
                ui_quads,
                &mut self.glyph_atlas,
                &CgFullscreenView {
                    title: &title,
                    tex_key: tex_key.as_deref(),
                    variant_index: vidx,
                    variant_count: vcount,
                    has_linked_audio: has_audio,
                },
                vp_scale,
            );
            return;
        }

        // 2. Toradora Live MotionPortrait Clock Mode (full-screen backdrop + live 2.5D MP bust + clock HUD)
        if self.gallery_ui.tab == GalleryTab::ToradoraExtras
            && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock
        {
            self.ensure_toradora_clock_ready();
            let bg_key = if let Some(ref bg) = self.gallery_ui.clock_bg {
                if let Some(img) = bg.layers.first() {
                    let key = format!("clock_bg#{}", bg.path);
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                        key.clone(),
                        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                        [1.0, 1.0, 1.0, 1.0],
                    )));
                    Some(key)
                } else {
                    None
                }
            } else {
                None
            };

            if let Some(ref actor) = self.gallery_ui.clock_actor {
                for (key, img) in &actor.textures {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                }
                let mut meshes = actor.evaluate_meshes_virtual();
                meshes.sort_by_key(|m| m.draw_order);
                for mesh in meshes {
                    commands.push(DrawCommand::Mesh(MeshCommand::projected_3d(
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
            }

            let (time_hms, date_ymd) = current_wall_clock_strings();
            let (char_name, char_count) = self
                .gallery_catalog
                .as_ref()
                .map(|c| {
                    let name = c
                        .toradora
                        .clock_mp_bundles
                        .get(self.gallery_ui.clock_char_index)
                        .cloned()
                        .unwrap_or_else(|| "MP_YASUKO".into());
                    (name, c.toradora.clock_mp_bundles.len())
                })
                .unwrap_or_else(|| ("MP_YASUKO".into(), 1));
            let voice_rms = audio.map_or(0.0, AudioOutputBackend::current_voice_rms);

            self.choice_hit_rects = push_toradora_clock_hud_ui(
                ui_quads,
                &mut self.glyph_atlas,
                &ToradoraClockView {
                    bg_tex_key: bg_key.as_deref(),
                    time_hms: &time_hms,
                    date_ymd: &date_ymd,
                    character_name: &char_name,
                    character_index: self.gallery_ui.clock_char_index,
                    character_count: char_count,
                    voice_label: self.gallery_ui.clock_last_voice_label.as_deref(),
                    voice_rms,
                },
                vp_scale,
            );
            return;
        }

        // 3. Standard tabbed Gallery Hub header
        let has_td = self
            .gallery_catalog
            .as_ref()
            .is_some_and(|c| c.toradora.has_any());
        let mut tab_defs = vec![
            ("CG Gallery", self.gallery_ui.tab == GalleryTab::Cg),
            ("Music & Cast", self.gallery_ui.tab == GalleryTab::Music),
            ("Movie Theater", self.gallery_ui.tab == GalleryTab::Movies),
        ];
        if has_td {
            tab_defs.push((
                "Toradora Extras",
                self.gallery_ui.tab == GalleryTab::ToradoraExtras,
            ));
        }

        let unlocked_cgs = self.current_unlocked_cgs();
        let unlock_all = self.settings.unlock_all_gallery;
        let status_right = self
            .gallery_catalog
            .as_ref()
            .map(|c| {
                let u = c.unlocked_cg_count(&unlocked_cgs, unlock_all);
                format!(
                    "CG: {u}/{}  |  Movies: {}",
                    c.cg_groups.len(),
                    c.movies.len()
                )
            })
            .unwrap_or_default();

        let mut hits = push_gallery_header_ui(
            ui_quads,
            &mut self.glyph_atlas,
            &tab_defs,
            &status_right,
            vp_scale,
        );

        match self.gallery_ui.tab {
            GalleryTab::Cg => {
                let page = self.gallery_ui.cg_selected / 9;
                let page_start = page * 9;
                let (total_groups, page_groups) = self
                    .gallery_catalog
                    .as_ref()
                    .map(|c| {
                        let end = (page_start + 9).min(c.cg_groups.len());
                        (c.cg_groups.len(), c.cg_groups[page_start..end].to_vec())
                    })
                    .unwrap_or((0, Vec::new()));

                // Lazily decode thumbnails for visible page only
                let mut thumb_keys: Vec<Option<String>> = Vec::with_capacity(page_groups.len());
                for g in &page_groups {
                    let is_unlocked = self
                        .gallery_catalog
                        .as_ref()
                        .is_some_and(|c| c.is_cg_unlocked(g, &unlocked_cgs, unlock_all));
                    if !is_unlocked {
                        thumb_keys.push(None);
                        continue;
                    }
                    if let Some(ref tp) = g.thumbnail_path {
                        if !self.gallery_ui.cg_thumbs.contains_key(tp) {
                            let asset_opt = if !g.loose_gim_paths.is_empty() {
                                self.runtime.host_mut().resolve_loose_gim_asset(tp)
                            } else {
                                self.runtime.host_mut().decode_seekmap_gim_asset(tp)
                            };
                            if let Some(asset) = asset_opt {
                                self.gallery_ui.cg_thumbs.insert(tp.clone(), asset);
                            }
                        }
                        if let Some(asset) = self.gallery_ui.cg_thumbs.get(tp) {
                            if let Some(img) = asset.layers.first() {
                                let key = format!("gal_thumb#{tp}");
                                compositor.ensure_texture(
                                    device, queue, &key, img.width, img.height, &img.rgba,
                                );
                                thumb_keys.push(Some(key));
                                continue;
                            }
                        }
                    }
                    thumb_keys.push(None);
                }

                let cards: Vec<CgCardView<'_>> = page_groups
                    .iter()
                    .enumerate()
                    .map(|(i, g)| {
                        let is_unlocked = self
                            .gallery_catalog
                            .as_ref()
                            .is_some_and(|c| c.is_cg_unlocked(g, &unlocked_cgs, unlock_all));
                        CgCardView {
                            index: g.index,
                            title: &g.title,
                            variant_count: g.event_image_ids.len().max(g.loose_gim_paths.len()),
                            thumb_tex_key: thumb_keys[i].as_deref(),
                            unlocked: is_unlocked,
                            selected: self.gallery_ui.cg_selected == g.index,
                        }
                    })
                    .collect();

                let total_pages = total_groups.div_ceil(9).max(1);
                let page_label = format!(
                    "Page {}/{} ({} CG groups)  —  Arrows/Click: Browse  |  Enter: View Fullscreen",
                    page + 1,
                    total_pages,
                    total_groups
                );
                push_cg_gallery_grid_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &cards,
                    &page_label,
                    vp_scale,
                    &mut hits,
                );
            }
            GalleryTab::Music => {
                let is_comm = self.gallery_ui.music_commentary_mode;
                let unlocked_bgms = self.current_unlocked_bgms();
                let (tracks, has_comm) = self
                    .gallery_catalog
                    .as_ref()
                    .map(|c| {
                        let list = if is_comm {
                            c.commentary_tracks.clone()
                        } else {
                            c.bgm_tracks.clone()
                        };
                        (list, !c.commentary_tracks.is_empty())
                    })
                    .unwrap_or_default();

                let page_start = (self.gallery_ui.music_selected / 7) * 7;
                let page_end = (page_start + 7).min(tracks.len());
                let slice = &tracks[page_start..page_end];

                let items: Vec<GalleryListItemView<'_>> = slice
                    .iter()
                    .map(|t| {
                        let unlocked = is_comm
                            || self
                                .gallery_catalog
                                .as_ref()
                                .is_some_and(|c| c.is_bgm_unlocked(t, &unlocked_bgms, unlock_all));
                        let active = self
                            .gallery_ui
                            .music_now_playing
                            .as_ref()
                            .is_some_and(|(mc, mi, _, _)| *mc == is_comm && *mi == t.index);
                        GalleryListItemView {
                            index: t.index,
                            primary: &t.title,
                            secondary: &t.bank_label,
                            unlocked,
                            selected: self.gallery_ui.music_selected == t.index,
                            active,
                        }
                    })
                    .collect();

                let (elapsed, dur) = audio
                    .and_then(|a| a.bgm_playback_progress(0))
                    .unwrap_or((0.0, 0.0));
                let deck = MusicDeckView {
                    showing_commentary: is_comm,
                    has_commentary: has_comm,
                    now_playing_title: self
                        .gallery_ui
                        .music_now_playing
                        .as_ref()
                        .map(|(_, _, t, _)| t.as_str()),
                    now_playing_bank: self
                        .gallery_ui
                        .music_now_playing
                        .as_ref()
                        .map(|(_, _, _, b)| b.as_str()),
                    is_playing: audio.is_some_and(|a| a.is_bgm_playing(0)),
                    is_paused: audio.is_some_and(|a| a.is_bgm_paused(0)),
                    loop_enabled: audio.is_none_or(|a| a.is_bgm_looping(0)),
                    elapsed_secs: elapsed,
                    duration_secs: dur,
                };
                push_music_gallery_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &items,
                    &deck,
                    vp_scale,
                    &mut hits,
                );
            }
            GalleryTab::Movies => {
                let movies = self
                    .gallery_catalog
                    .as_ref()
                    .map(|c| c.movies.clone())
                    .unwrap_or_default();
                let page_start = (self.gallery_ui.movie_selected / 7) * 7;
                let page_end = (page_start + 7).min(movies.len());
                let slice = &movies[page_start..page_end];
                let metas: Vec<String> = slice
                    .iter()
                    .map(|m| {
                        format!(
                            "{}x{} • {:.1}s • {} Hz",
                            m.width, m.height, m.duration_secs, m.audio_sample_rate
                        )
                    })
                    .collect();
                let items: Vec<GalleryListItemView<'_>> = slice
                    .iter()
                    .enumerate()
                    .map(|(i, m)| GalleryListItemView {
                        index: m.index,
                        primary: &m.filename,
                        secondary: &metas[i],
                        unlocked: true,
                        selected: self.gallery_ui.movie_selected == m.index,
                        active: false,
                    })
                    .collect();
                push_movie_theater_ui(ui_quads, &mut self.glyph_atlas, &items, vp_scale, &mut hits);
            }
            GalleryTab::ToradoraExtras => {
                let sub_idx = match self.gallery_ui.toradora_tab {
                    ToradoraExtraTab::CardAlbum => 0,
                    ToradoraExtraTab::VoiceGallery => 1,
                    ToradoraExtraTab::MpClock => 2,
                };
                if self.gallery_ui.toradora_tab == ToradoraExtraTab::CardAlbum {
                    if self.gallery_ui.card_rig_preview.is_none()
                        && self.gallery_ui.card_tex_preview.is_none()
                    {
                        self.load_selected_toradora_card();
                    }
                    let (chars, texs) = self
                        .gallery_catalog
                        .as_ref()
                        .map(|c| {
                            (
                                c.toradora.card_characters.clone(),
                                c.toradora.card_textures.clone(),
                            )
                        })
                        .unwrap_or_default();
                    let mut all_labels: Vec<String> = chars
                        .iter()
                        .map(|c| format!("[3D Rig] {c} (card.res)"))
                        .collect();
                    for t in &texs {
                        all_labels.push(format!("[GIM] {}", t.name));
                    }
                    let page_start = (self.gallery_ui.card_selected / 8) * 8;
                    let page_end = (page_start + 8).min(all_labels.len());
                    let items: Vec<GalleryListItemView<'_>> = (page_start..page_end)
                        .map(|idx| GalleryListItemView {
                            index: idx,
                            primary: &all_labels[idx],
                            secondary: "card.dat",
                            unlocked: true,
                            selected: self.gallery_ui.card_selected == idx,
                            active: false,
                        })
                        .collect();

                    let preview_tex = if let Some((_, ref asset)) = self.gallery_ui.card_tex_preview
                    {
                        asset.layers.first().map(|img| {
                            let key = format!("td_card#{}", asset.path);
                            compositor.ensure_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
                            key
                        })
                    } else {
                        None
                    };
                    let base_lbl = all_labels
                        .get(self.gallery_ui.card_selected)
                        .cloned()
                        .unwrap_or_else(|| "Toradora Card Album".into());
                    let caption = if self.gallery_ui.card_rig_preview.is_some() {
                        let mot = self
                            .gallery_ui
                            .card_active_motion
                            .as_deref()
                            .unwrap_or("bind");
                        let prop = self
                            .gallery_ui
                            .card_stage_geo2
                            .as_ref()
                            .map(|(n, _)| n.as_str())
                            .unwrap_or("-");
                        format!(
                            "Yaw:{:.0}° Z:{:.1} • {mot} • {prop}",
                            self.gallery_ui.card_yaw_deg, self.gallery_ui.card_zoom_distance
                        )
                    } else {
                        base_lbl
                    };

                    push_toradora_extras_list_ui(
                        ui_quads,
                        &mut self.glyph_atlas,
                        sub_idx,
                        &items,
                        preview_tex.as_deref(),
                        &caption,
                        0.0,
                        vp_scale,
                        &mut hits,
                    );

                    // If previewing a 3D `card.res.gz` rig, append `.fgeo2` stage prop + animated 3D `.fmdl`+`.fskl`+`.fmot` meshes!
                    if let Some((_, ref inst, ref textures)) = self.gallery_ui.card_rig_preview {
                        if let Some((ref prop_name, ref geo)) = self.gallery_ui.card_stage_geo2 {
                            let prop_mesh = geo.build_stage_prop_mesh(
                                prop_name,
                                inst.viewport,
                                inst.camera.orbit_yaw_deg,
                                inst.camera.distance,
                            );
                            if !prop_mesh.indices.is_empty() {
                                let mut mc = MeshCommand::projected_3d(
                                    prop_mesh.texture_key,
                                    prop_mesh.positions,
                                    prop_mesh.depths,
                                    prop_mesh.uvs,
                                    prop_mesh.indices,
                                    [0.85, 0.72, 0.45, prop_mesh.opacity.clamp(0.0, 1.0)],
                                    prop_mesh.depth_test,
                                    prop_mesh.depth_write,
                                    prop_mesh.cull_backface,
                                    false,
                                );
                                mc.texture = TextureRef::SolidWhite;
                                commands.push(DrawCommand::Mesh(mc));
                            }
                        }
                        for (k, img) in textures {
                            compositor
                                .ensure_texture(device, queue, k, img.width, img.height, &img.rgba);
                        }
                        let mut meshes = inst.evaluate_meshes();
                        meshes.sort_by_key(|m| m.draw_order);
                        for mesh in meshes {
                            commands.push(DrawCommand::Mesh(MeshCommand::projected_3d(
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
                    }
                } else {
                    // Voice Gallery (`albumvoice.dat`)
                    let voices = self
                        .gallery_catalog
                        .as_ref()
                        .map(|c| c.toradora.album_voices.clone())
                        .unwrap_or_default();
                    let page_start = (self.gallery_ui.voice_selected / 8) * 8;
                    let page_end = (page_start + 8).min(voices.len());
                    let slice = &voices[page_start..page_end];
                    let items: Vec<GalleryListItemView<'_>> = slice
                        .iter()
                        .map(|v| GalleryListItemView {
                            index: v.index,
                            primary: &v.name,
                            secondary: "albumvoice.dat",
                            unlocked: true,
                            selected: self.gallery_ui.voice_selected == v.index,
                            active: self.gallery_ui.voice_playing_idx == Some(v.index),
                        })
                        .collect();
                    let rms = audio.map_or(0.0, AudioOutputBackend::current_voice_rms);
                    let cap = voices
                        .get(self.gallery_ui.voice_selected)
                        .map(|v| {
                            format!(
                                "Clip {}/{}: {} (Enter/Click: Play)",
                                v.index + 1,
                                voices.len(),
                                v.name
                            )
                        })
                        .unwrap_or_else(|| "Toradora Album Voice".into());
                    push_toradora_extras_list_ui(
                        ui_quads,
                        &mut self.glyph_atlas,
                        sub_idx,
                        &items,
                        None,
                        &cap,
                        rms,
                        vp_scale,
                        &mut hits,
                    );
                }
            }
        }

        self.choice_hit_rects = hits;
    }

    fn render_settings_overlay(&mut self, ui_quads: &mut Vec<QuadCommand>, vp_scale: f32) {
        let s = &self.settings;
        let vals = [
            format!("{}%", (s.master_volume * 100.0).round() as u32),
            format!("{}%", (s.bgm_volume * 100.0).round() as u32),
            format!("{}%", (s.se_volume * 100.0).round() as u32),
            format!("{}%", (s.voice_volume * 100.0).round() as u32),
            if s.typewriter_chars_per_sec >= 220.0 {
                "Instant".to_string()
            } else {
                format!("{:.0} cps", s.typewriter_chars_per_sec)
            },
            format!("{:.1}s", s.auto_advance_delay_secs),
            if s.skip_unread {
                "ON (All Text)".to_string()
            } else {
                "OFF (Read Only)".to_string()
            },
            if s.unlock_all_gallery {
                "ON (All Unlocked)".to_string()
            } else {
                "OFF (Progress)".to_string()
            },
            s.custom_font_path
                .as_deref()
                .map(|p| {
                    let name = Path::new(p)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "font".to_string());
                    format!("Custom ({name}) [Click: Reset]")
                })
                .unwrap_or_else(|| {
                    let raw = self.glyph_atlas.font().source_label.as_str();
                    let name = Path::new(raw)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "default".to_string());
                    format!("System ({name})")
                }),
            if s.show_ruby {
                "ON".to_string()
            } else {
                "OFF".to_string()
            },
            format!("{}%", (s.font_scale * 100.0).round() as u32),
            format!("{}%", (s.dialogue_box_opacity * 100.0).round() as u32),
            if s.confirm_destructive_actions {
                "ON".to_string()
            } else {
                "OFF".to_string()
            },
            if s.fullscreen {
                "Fullscreen".to_string()
            } else {
                "Windowed".to_string()
            },
        ];

        let rows = [
            SettingsRowView {
                index: 0,
                label: "Master Volume",
                value_text: &vals[0],
                bar_fill: Some(s.master_volume),
                selected: self.settings_selected == 0,
            },
            SettingsRowView {
                index: 1,
                label: "BGM Volume",
                value_text: &vals[1],
                bar_fill: Some(s.bgm_volume),
                selected: self.settings_selected == 1,
            },
            SettingsRowView {
                index: 2,
                label: "SE / UI SFX Volume",
                value_text: &vals[2],
                bar_fill: Some(s.se_volume),
                selected: self.settings_selected == 2,
            },
            SettingsRowView {
                index: 3,
                label: "Voice Volume",
                value_text: &vals[3],
                bar_fill: Some(s.voice_volume),
                selected: self.settings_selected == 3,
            },
            SettingsRowView {
                index: 4,
                label: "Typewriter Speed",
                value_text: &vals[4],
                bar_fill: Some((s.typewriter_chars_per_sec - 10.0) / 230.0),
                selected: self.settings_selected == 4,
            },
            SettingsRowView {
                index: 5,
                label: "Auto-Advance Delay",
                value_text: &vals[5],
                bar_fill: Some((s.auto_advance_delay_secs - 0.2) / 5.8),
                selected: self.settings_selected == 5,
            },
            SettingsRowView {
                index: 6,
                label: "Skip Unread Dialogue",
                value_text: &vals[6],
                bar_fill: None,
                selected: self.settings_selected == 6,
            },
            SettingsRowView {
                index: 7,
                label: "Unlock All Gallery & Flow",
                value_text: &vals[7],
                bar_fill: None,
                selected: self.settings_selected == 7,
            },
            SettingsRowView {
                index: 8,
                label: "Display Font (.ttf/.otf)",
                value_text: &vals[8],
                bar_fill: None,
                selected: self.settings_selected == 8,
            },
            SettingsRowView {
                index: 9,
                label: "Show Ruby / Furigana",
                value_text: &vals[9],
                bar_fill: None,
                selected: self.settings_selected == 9,
            },
            SettingsRowView {
                index: 10,
                label: "Dialogue Font Scale",
                value_text: &vals[10],
                bar_fill: Some((s.font_scale - 0.8) / 0.6),
                selected: self.settings_selected == 10,
            },
            SettingsRowView {
                index: 11,
                label: "Dialogue Box Opacity",
                value_text: &vals[11],
                bar_fill: Some((s.dialogue_box_opacity - 0.35) / 0.65),
                selected: self.settings_selected == 11,
            },
            SettingsRowView {
                index: 12,
                label: "Confirm Destructive Actions",
                value_text: &vals[12],
                bar_fill: None,
                selected: self.settings_selected == 12,
            },
            SettingsRowView {
                index: 13,
                label: "Display Mode",
                value_text: &vals[13],
                bar_fill: None,
                selected: self.settings_selected == 13,
            },
        ];

        let footer = "Settings auto-saved";
        self.choice_hit_rects =
            push_settings_overlay_ui(ui_quads, &mut self.glyph_atlas, &rows, footer, vp_scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_ingame_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        // Count the submitted meshes during the normal draw pass. Re-evaluating a rig
        // for the inspector would add work and could change its animation state.
        let mut actor_rows = Vec::new();
        // 0. Live PMF video frame (when external video decoder bridge is active)
        if let Some(ref video_key) = self.active_video_frame_key {
            commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                video_key.clone(),
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [1.0, 1.0, 1.0, 1.0],
            )));
        } else {
            // 1. Background & Event CG layers (world space, behind portraits)
            let gen3_chat_mode = self.runtime.host().state.gen3.chat_mode;
            {
                let state = self.runtime.state();
                if gen3_chat_mode {
                    // Clean themed backdrop behind 2D Chat-ADV panels (`DSCH_*`/`GMINISCH_*`/`IMINIACH_*`/`JMINIBCH_*`).
                    commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                        [0.06, 0.07, 0.13, 1.0],
                    )));
                    let dlg_top = if state.window_open && state.dialogue.is_some() {
                        184.0f32
                    } else {
                        VIRTUAL_HEIGHT
                    };
                    if let Some(ref bg_panel) = state.gen3.chat_bg_slot {
                        if bg_panel.visible && bg_panel.alpha > 0.001 {
                            if let (Some(ref path), Some(ref layers)) =
                                (&bg_panel.texture_path, &bg_panel.texture)
                            {
                                if let Some(img) = layers.first() {
                                    let key = format!("{path}#chatbg");
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    let mut rect = bg_panel.rect_virtual();
                                    let uv = layer_source_uv(img);
                                    if img.width == 512 && img.height == 272 {
                                        let cx = rect[0] + rect[2] * 0.5;
                                        rect[2] *= uv[2];
                                        rect[0] = cx - rect[2] * 0.5;
                                    }
                                    if rect[1] + rect[3] > dlg_top {
                                        rect[1] = (dlg_top - rect[3]).max(8.0);
                                    }
                                    commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                                        [
                                            rect[0] - 2.0,
                                            rect[1] - 2.0,
                                            rect[2] + 4.0,
                                            rect[3] + 4.0,
                                        ],
                                        [0.92, 0.94, 1.0, 0.25 * bg_panel.alpha],
                                    )));
                                    let mut quad = QuadCommand::textured_world(
                                        key,
                                        rect,
                                        [1.0, 1.0, 1.0, bg_panel.alpha],
                                    );
                                    quad.uv = uv;
                                    commands.push(DrawCommand::Quad(quad));
                                }
                            }
                        }
                    }
                    if let Some(ref ch_panel) = state.gen3.chat_portrait_slot {
                        if ch_panel.visible && ch_panel.alpha > 0.001 {
                            if let (Some(ref path), Some(ref layers)) =
                                (&ch_panel.texture_path, &ch_panel.texture)
                            {
                                if let Some(img) = layers.first() {
                                    let key = format!("{path}#chatsp");
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    let mut rect = ch_panel.rect_virtual();
                                    if rect[1] + rect[3] > dlg_top + 2.0 {
                                        rect[1] = (dlg_top + 2.0 - rect[3]).max(6.0);
                                    }
                                    commands.push(DrawCommand::Quad(QuadCommand::textured_world(
                                        key,
                                        rect,
                                        [1.0, 1.0, 1.0, ch_panel.alpha],
                                    )));
                                }
                            }
                        }
                    }
                } else {
                    let generation = self.runtime.host().generation();
                    let bg_slots = background_layer_slots(generation);
                    for slot in bg_slots {
                        if let Some(layer) = state.layers.get(&slot) {
                            if layer.visible && layer.alpha > 0.001 {
                                if let (Some(ref path), Some(ref textures)) =
                                    (&layer.asset_path, &layer.textures)
                                {
                                    if let Some(img) = textures.first() {
                                        let key = format!("{path}#0");
                                        compositor.ensure_texture(
                                            device, queue, &key, img.width, img.height, &img.rgba,
                                        );
                                        let w = VIRTUAL_WIDTH * layer.scale;
                                        let h = VIRTUAL_HEIGHT * layer.scale;
                                        let x = (VIRTUAL_WIDTH - w) * 0.5;
                                        let y = (VIRTUAL_HEIGHT - h) * 0.5;
                                        let mut quad = QuadCommand::textured_world(
                                            key,
                                            [x, y, w, h],
                                            [1.0, 1.0, 1.0, layer.alpha],
                                        );
                                        quad.uv = layer_source_uv(img);
                                        commands.push(DrawCommand::Quad(quad));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 2a. Live2D 1.x portrait actors (`OP 1500`) — HiDPI indexed triangle meshes
            for actor in self.runtime.host_mut().state.live2d_portraits.values_mut() {
                if !actor.visible || actor.tint[3] <= 0.001 {
                    continue;
                }
                let mut tex_keys: Vec<String> = Vec::with_capacity(actor.textures.len());
                for (idx, img) in actor.textures.iter().enumerate() {
                    let key = actor
                        .texture_paths
                        .get(idx)
                        .cloned()
                        .unwrap_or_else(|| format!("l2d_tex_{}_{idx}", actor.model_id));
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    tex_keys.push(key);
                }
                let actor_tint = actor.effective_tint();
                let meshes = actor.evaluate_meshes_virtual();
                let valid_count = meshes
                    .iter()
                    .filter(|m| tex_keys.get(m.texture_index as usize).is_some())
                    .count();
                let use_alpha_group = actor_tint[3] < 0.999 && valid_count > 1;
                let mut actor_cmds: Vec<DrawCommand> = Vec::with_capacity(valid_count);
                for mesh in meshes {
                    let Some(tex_key) = tex_keys.get(mesh.texture_index as usize) else {
                        continue;
                    };
                    let blend = match mesh.blend_mode {
                        Live2dBlendMode::Alpha => BlendMode::Alpha,
                        Live2dBlendMode::Additive => BlendMode::Additive,
                        Live2dBlendMode::Multiply => BlendMode::Multiply,
                    };
                    let mesh_alpha = if use_alpha_group {
                        mesh.opacity.clamp(0.0, 1.0)
                    } else {
                        (actor_tint[3] * mesh.opacity).clamp(0.0, 1.0)
                    };
                    actor_cmds.push(DrawCommand::Mesh(MeshCommand::textured_world(
                        tex_key.clone(),
                        mesh.positions,
                        mesh.uvs,
                        mesh.indices,
                        [actor_tint[0], actor_tint[1], actor_tint[2], mesh_alpha],
                        blend,
                    )));
                }
                let mesh_count = actor_cmds.len();
                if use_alpha_group {
                    commands.push(DrawCommand::AlphaGroup {
                        commands: actor_cmds,
                        alpha: actor_tint[3],
                    });
                } else {
                    commands.extend(actor_cmds);
                }
                if self.debug_overlay_visible {
                    actor_rows.push(format!(
                        "Live2D #{} ({:.0},{:.0}) {} mesh {} tex lip {:.2}",
                        actor.slot,
                        actor.x,
                        actor.y,
                        mesh_count,
                        actor.textures.len(),
                        actor.instance.mouth_open(),
                    ));
                }
            }

            // 2b. MotionPortrait / 3D Rig actor (`OP 800..823` in Toradora! Portable!) + `.fgeo2` stage prop
            if let Some(ref actor) = self.runtime.host().state.motion_portrait {
                if actor.instance.visible && actor.instance.alpha > 0.001 {
                    for (key, img) in actor.all_textures() {
                        compositor
                            .ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                    }
                    let mut meshes = actor.evaluate_meshes_virtual();
                    if self.debug_overlay_visible {
                        let [x, y, _, _] = actor.instance.viewport;
                        actor_rows.push(format!(
                            "MP #{} ({x:.0},{y:.0}) {} mesh {} tex lip {:.2}",
                            actor.model_id,
                            meshes.len(),
                            actor.all_textures().count(),
                            actor.instance.mouth_open,
                        ));
                    }
                    meshes.sort_by_key(|m| m.draw_order);
                    let group_alpha = actor.instance.alpha.clamp(0.0, 1.0);
                    let use_alpha_group = group_alpha < 0.999 && meshes.len() > 1;
                    let mut mp_cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                    for mesh in meshes {
                        let is_solid = mesh.texture_key == FGEO2_SOLID_TEXTURE_KEY;
                        let color = if is_solid {
                            let alpha = if use_alpha_group {
                                mesh.opacity.clamp(0.0, 1.0)
                            } else {
                                (mesh.opacity * group_alpha).clamp(0.0, 1.0)
                            };
                            [0.86, 0.74, 0.48, alpha]
                        } else {
                            let alpha = if use_alpha_group {
                                (mesh.opacity / group_alpha).clamp(0.0, 1.0)
                            } else {
                                mesh.opacity.clamp(0.0, 1.0)
                            };
                            [1.0, 1.0, 1.0, alpha]
                        };
                        let mut mc = MeshCommand::projected_3d(
                            mesh.texture_key,
                            mesh.positions,
                            mesh.depths,
                            mesh.uvs,
                            mesh.indices,
                            color,
                            mesh.depth_test,
                            mesh.depth_write,
                            mesh.cull_backface,
                            true,
                        );
                        if is_solid {
                            mc.texture = TextureRef::SolidWhite;
                        }
                        mp_cmds.push(DrawCommand::Mesh(mc));
                    }
                    if use_alpha_group {
                        commands.push(DrawCommand::AlphaGroup {
                            commands: mp_cmds,
                            alpha: group_alpha,
                        });
                    } else {
                        commands.extend(mp_cmds);
                    }
                }
            }

            // 2b-gen3. PS3 PhyreEngine 3D stage (`OP 1009`) + multi-part skinned actors (`OP 1003..1028`, `OP 1705`)
            {
                let gen3_state = &self.runtime.host().state.gen3;
                let mouth_open = self
                    .runtime
                    .state()
                    .dialogue
                    .as_ref()
                    .map(|d| d.sample_mouth_open(self.runtime.external_voice_rms()))
                    .unwrap_or(0.0);
                let has_stage = gen3_state.stage_bundle.is_some();
                let has_actors = gen3_state
                    .actors
                    .values()
                    .any(|a| a.visible && a.bundle.is_some());

                if !gen3_chat_mode && (has_stage || has_actors) {
                    type SegTexResolver<'a> = Box<dyn Fn(&PhyreSubmesh) -> Option<String> + 'a>;
                    let gen3_cam = gen3_state.effective_camera();
                    let mut resolver_fns: Vec<SegTexResolver<'_>> = Vec::new();
                    let mut part_specs: Vec<(
                        &ogw_gfx::PhyreMesh,
                        Option<Vec<ogw_gfx::Mat4>>,
                        PhyreRenderOptions,
                        usize,
                    )> = Vec::new();

                    // Upload stage textures and queue static 3D stage geometry (`stage_opaque`).
                    if let Some(ref stage_bundle) = gen3_state.stage_bundle {
                        for (key, img) in &stage_bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        for part in &stage_bundle.parts {
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let resolver_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            part_specs.push((
                                &*part.mesh,
                                None,
                                PhyreRenderOptions::stage_opaque(),
                                resolver_idx,
                            ));
                        }
                    }

                    // Upload character + accessory textures and evaluate hierarchical FK rigs.
                    let mut total_rig_parts = 0usize;
                    let mut total_tex = 0usize;
                    for actor in gen3_state.actors.values() {
                        if !actor.visible {
                            continue;
                        }
                        let Some(ref bundle) = actor.bundle else {
                            continue;
                        };
                        if bundle.parts.is_empty() {
                            continue;
                        }
                        for (key, img) in &bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        total_tex += bundle.textures.len();
                        let eval_rig = actor.evaluate_rig_poses(mouth_open);
                        let actor_world = mat4_from_offset_yaw_scale(
                            [actor.x_offset, 0.0, 0.0],
                            actor.yaw_rad,
                            actor.scale,
                        );
                        let mut char_opts = PhyreRenderOptions::character();
                        char_opts.model_matrix = actor_world;

                        for part in &bundle.parts {
                            let world_mats = match part.role {
                                Gen3PhyrePartRole::Body => eval_rig.body_world.clone(),
                                Gen3PhyrePartRole::Hair => eval_rig.hair_world.clone(),
                                Gen3PhyrePartRole::Face => eval_rig.face_world.clone(),
                                _ => None,
                            };
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let resolver_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            part_specs.push((&*part.mesh, world_mats, char_opts, resolver_idx));
                            total_rig_parts += 1;
                        }

                        for (acc_idx, acc) in actor.accessories.iter().enumerate() {
                            for (key, img) in &acc.textures {
                                compositor.ensure_texture(
                                    device, queue, key, img.width, img.height, &img.rgba,
                                );
                            }
                            let acc_root = eval_rig
                                .accessory_roots
                                .get(acc_idx)
                                .copied()
                                .unwrap_or_else(ogw_gfx::mat4_identity);
                            let mut acc_opts = PhyreRenderOptions::character();
                            acc_opts.model_matrix = mat4_mul(&acc_root, &actor_world);
                            for part in &acc.parts {
                                let mesh_ptr = &*part.mesh;
                                let seg_textures = part.segment_textures.clone();
                                let default_tex = part.default_texture_key.clone();
                                let resolver_idx = resolver_fns.len();
                                resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                    mesh_ptr
                                        .submeshes
                                        .iter()
                                        .position(|s| std::ptr::eq(s, sub))
                                        .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                        .or_else(|| default_tex.clone())
                                }));
                                part_specs.push((&*part.mesh, None, acc_opts, resolver_idx));
                            }
                        }
                    }

                    let scene_parts: Vec<PhyreScenePart<'_>> = part_specs
                        .iter()
                        .map(|(mesh, wm, opts, r_idx)| PhyreScenePart {
                            mesh,
                            world_mats: wm.as_deref(),
                            options: *opts,
                            resolve_texture: resolver_fns[*r_idx].as_ref(),
                        })
                        .collect();
                    let phyre_cmds = compose_phyre_scene_commands(&scene_parts, &gen3_cam);
                    let total_cmds = phyre_cmds.len();
                    commands.extend(phyre_cmds);

                    if self.debug_overlay_visible {
                        actor_rows.push(format!(
                            "Phyre3D stage={} parts={} cmds={} tex={}",
                            gen3_state.stage_bundle_name.as_deref().unwrap_or("none"),
                            total_rig_parts,
                            total_cmds,
                            total_tex,
                        ));
                    }
                }
            }

            // 2c. Static 2D character portraits (`5xx` fallback sprite bundles)
            let tint = self.runtime.state().portrait_tint;
            let is_bustup_backend = matches!(
                self.runtime.host().vfs().features().portrait_backend,
                ogw_vfs::PortraitBackend::LayeredSprite2d
                    | ogw_vfs::PortraitBackend::Live2dAndLayeredSprite2d
            );
            let gen3_chat_mode = self.runtime.host().state.gen3.chat_mode;
            for portrait in self.runtime.host_mut().state.portraits.values_mut() {
                if !portrait.visible || portrait.alpha <= 0.001 {
                    continue;
                }
                if gen3_chat_mode && matches!(portrait.slot, 0 | 99) {
                    continue;
                }
                if self.debug_overlay_visible {
                    let path = portrait.asset_path.as_deref().unwrap_or_default();
                    let kind = if path
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("sup"))
                    {
                        "Sup"
                    } else if is_bustup_backend || path.to_ascii_lowercase().contains("bustup") {
                        "BustUp"
                    } else {
                        "Sprite"
                    };
                    actor_rows.push(format!(
                        "{kind} #{} ({:.0},{:.0}) 0 mesh {} tex lip {:.2}",
                        portrait.slot,
                        portrait.x,
                        portrait.y,
                        portrait.layers.as_ref().map_or(0, |layers| layers.len()),
                        portrait.mouth_open,
                    ));
                }
                if let Some(composed) = portrait.composed_sprite_mut() {
                    let path = portrait.asset_path.as_deref().unwrap_or_default();
                    let gpu_key = format!("portrait_comp_slot_{}", portrait.slot);
                    let needs_upload = self
                        .portrait_gpu_keys
                        .get(&portrait.slot)
                        .is_none_or(|(p, s)| p != path || s != &composed.key_suffix);
                    if needs_upload {
                        compositor.upsert_texture(
                            device,
                            queue,
                            &gpu_key,
                            composed.image.width,
                            composed.image.height,
                            &composed.image.rgba,
                        );
                        self.portrait_gpu_keys
                            .insert(portrait.slot, (path.to_string(), composed.key_suffix));
                    }
                    let mut quad = QuadCommand::textured_world(
                        gpu_key,
                        composed.dest_rect,
                        [tint[0], tint[1], tint[2], portrait.alpha],
                    );
                    quad.uv = composed.src_uv;
                    commands.push(DrawCommand::Quad(quad));
                } else if let Some(ref path) = portrait.asset_path {
                    if let Some(ref layers) = portrait.layers {
                        for part in portrait.render_parts() {
                            if let Some(img) = layers.get(part.layer_index) {
                                let key = format!("{path}#{}", part.layer_index);
                                compositor.ensure_texture(
                                    device, queue, &key, img.width, img.height, &img.rgba,
                                );
                                let mut quad = QuadCommand::textured_world(
                                    key,
                                    part.dest_rect,
                                    [tint[0], tint[1], tint[2], portrait.alpha],
                                );
                                quad.uv = part.src_uv;
                                commands.push(DrawCommand::Quad(quad));
                            }
                        }
                    }
                }
            }

            let state = self.runtime.state();

            // 3. Foreground Cut-Ins, Effect Overlays, and Auxiliary layers
            let generation = self.runtime.host().generation();
            let fg_slots = foreground_layer_slots(generation);
            for (_, layer) in state.layers.iter().filter(|(s, _)| {
                fg_slots.contains(s)
                    || (matches!(**s, LayerSlot::Auxiliary(_))
                        && !layer_renders_behind_portraits(generation, **s))
            }) {
                if layer.visible && layer.alpha > 0.001 {
                    if let (Some(ref path), Some(ref textures)) =
                        (&layer.asset_path, &layer.textures)
                    {
                        if let Some(img) = textures.first() {
                            let key = format!("{path}#0");
                            compositor.ensure_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
                            let w = VIRTUAL_WIDTH * layer.scale;
                            let h = VIRTUAL_HEIGHT * layer.scale;
                            let x = (VIRTUAL_WIDTH - w) * 0.5;
                            let y = (VIRTUAL_HEIGHT - h) * 0.5;
                            let mut quad = QuadCommand::textured_world(
                                key,
                                [x, y, w, h],
                                [1.0, 1.0, 1.0, layer.alpha],
                            );
                            quad.uv = layer_source_uv(img);
                            commands.push(DrawCommand::Quad(quad));
                        }
                    }
                }
            }

            // 4. Tsukkomi cut-in sprite (if active)
            if let Some(ref tsuk) = state.tsukkomi {
                if let (Some(ref path), Some(ref textures)) =
                    (&tsuk.cutin_asset_path, &tsuk.cutin_texture)
                {
                    if let Some(img) = textures.first() {
                        let key = format!("{path}#0");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let w = (img.width as f32).min(VIRTUAL_WIDTH);
                        let h = (img.height as f32).min(VIRTUAL_HEIGHT);
                        commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                            key,
                            [(VIRTUAL_WIDTH - w) * 0.5, (VIRTUAL_HEIGHT - h) * 0.5, w, h],
                            [1.0, 1.0, 1.0, 1.0],
                        )));
                    }
                }
            }

            // 5. Screen fade overlay (`OP 202` mode 0; flashes `OP 203` & GPU wipe/iris/curtain transitions run in `pipeline_post`)
            if !state.screen_overlay.is_flash
                && !state.scene_transition.is_active()
                && state.screen_overlay.alpha > 0.002
            {
                let [r, g, b] = state.screen_overlay.color_rgb;
                commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                    [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                    [r, g, b, state.screen_overlay.alpha],
                )));
            }
        }

        if self.debug_overlay_visible {
            self.render_debug_inspector(ui_quads, vp_scale, &actor_rows);
        }

        // 6. HiDPI VN UI overlays (skipped when `ui_hidden == true`)
        let state = self.runtime.state();
        if !self.runtime.ui_hidden {
            let inv_views: Vec<InventoryItemView<'_>> = state
                .inventory
                .iter()
                .map(|item| InventoryItemView {
                    name: &item.name,
                    description: &item.description,
                })
                .collect();
            let pin_views: Vec<TownMapPinView<'_>> = state
                .map_pins
                .iter()
                .map(|p| TownMapPinView {
                    name: &p.name,
                    x: p.x,
                    y: p.y,
                })
                .collect();
            let map_labels: Vec<&str> = state.map_event_labels.iter().map(String::as_str).collect();
            let sos_hud_label = if state.location_name.is_some() {
                state.location_name.clone()
            } else if state.sos_state.active {
                Some(format!(
                    "S.O.S. • Tension:{} • Mood:{}/{}/{}/{}",
                    state.sos_state.tension,
                    state.sos_state.mood[0],
                    state.sos_state.mood[1],
                    state.sos_state.mood[2],
                    state.sos_state.mood[3],
                ))
            } else if state.sos2_state.active || state.sos2_state.day > 0 {
                let phase = state.sos2_state.phase_id.as_deref().unwrap_or("A01");
                Some(format!(
                    "S.O.S. II • {} Day {} {:02}:{:02}",
                    phase,
                    state.sos2_state.day.max(1),
                    state.sos2_state.hour,
                    state.sos2_state.minute,
                ))
            } else if let Some(ref tag) = state.toaru.current_day_hour_tag {
                Some(format!("Toaru • {tag}"))
            } else if !state.anohana.unlocked_keywords.is_empty() {
                Some(format!(
                    "Anohana • Keywords: {}",
                    state.anohana.unlocked_keywords.len()
                ))
            } else if let Some(match_id) = state.henneko.daihinmin_match_id {
                Some(format!("Daihinmin • Match #{match_id}"))
            } else {
                state
                    .henneko
                    .manpu_id
                    .map(|manpu_id| format!("Manpu #{manpu_id}"))
            };
            if state.calendar_date.is_some()
                || sos_hud_label.is_some()
                || !inv_views.is_empty()
                || self.inventory_open
                || (state.map_overlay_active && !pin_views.is_empty())
            {
                push_toradora_hud_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &ToradoraHudView {
                        calendar_date: state.calendar_date,
                        location_name: sos_hud_label.as_deref(),
                        inventory: &inv_views,
                        inventory_open: self.inventory_open,
                        map_overlay_active: state.map_overlay_active,
                        map_pins: &pin_views,
                        map_event_labels: &map_labels,
                    },
                    vp_scale,
                );
            }

            if let Some(ref banner) = state.banner_text {
                let banner_alpha = state.banner_remaining_secs.clamp(0.0, 1.0);
                if self.show_touch_hud {
                    let top_inset_virtual =
                        (self.touch_hud_top_inset_px.max(0.0) / vp_scale.max(0.5)).clamp(0.0, 28.0);
                    push_banner_ui_at(
                        ui_quads,
                        &mut self.glyph_atlas,
                        banner,
                        banner_alpha,
                        Some(8.0),
                        25.0 + top_inset_virtual,
                        vp_scale,
                    );
                } else {
                    push_banner_ui(
                        ui_quads,
                        &mut self.glyph_atlas,
                        banner,
                        banner_alpha,
                        vp_scale,
                    );
                }
            } else if let (Some(ref key), Some(ref img)) =
                (&state.banner_texture_key, &state.banner_texture)
            {
                let banner_alpha = state.banner_remaining_secs.clamp(0.0, 1.0);
                if banner_alpha > 0.001 && img.width > 0 && img.height > 0 {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                    let iw = img.width as f32;
                    let ih = img.height as f32;
                    let rect = if ih > iw {
                        // Vertical side-margin graphic banner (e.g. `sg_titlename*.gim`).
                        let scale = (144.0 / ih).min(1.0);
                        let w = iw * scale;
                        let h = ih * scale;
                        [VIRTUAL_WIDTH - w - 8.0, 34.0, w, h]
                    } else {
                        let scale = (240.0 / iw).min(48.0 / ih).min(1.0);
                        let w = iw * scale;
                        let h = ih * scale;
                        [(VIRTUAL_WIDTH - w) * 0.5, 30.0, w, h]
                    };
                    ui_quads.push(QuadCommand::textured_hud(
                        key.clone(),
                        rect,
                        [1.0, 1.0, 1.0, banner_alpha],
                    ));
                }
            }

            // Gen 2.0c (*Haganai Portable*) keyword unlock toast (`OP 1004`).
            if let Some(ref toast) = state.keyword_toast {
                let toast_alpha = toast.remaining_secs.clamp(0.0, 1.0);
                let msg = format!("キーワード取得: {}", toast.display_name);
                push_banner_ui(ui_quads, &mut self.glyph_atlas, &msg, toast_alpha, vp_scale);
            }

            // Gen 2.0c (*Haganai Portable*) Neighbor's Club `AAA` floating speech bubbles (`OP 1012`).
            if !state.haganai.aaa_bubbles.is_empty() {
                for bubble in &state.haganai.aaa_bubbles {
                    let alpha = if bubble.fade_ms > 0 && bubble.remaining_ms < bubble.fade_ms as f32
                    {
                        (bubble.remaining_ms / bubble.fade_ms as f32).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let bx = (bubble.pos_x as f32).clamp(24.0, 320.0);
                    let by = (bubble.pos_y as f32).clamp(18.0, 185.0);
                    let label = match bubble.speaker_name.as_deref() {
                        Some(sp) => format!("{sp}: {}", bubble.text),
                        None => bubble.text.clone(),
                    };
                    let bw = (label.chars().count().clamp(6, 26) as f32 * 8.5 + 14.0).min(240.0);
                    let bh = 22.0f32;
                    ui_quads.push(QuadCommand::solid_hud(
                        [bx, by, bw, bh],
                        [0.08, 0.12, 0.24, 0.86 * alpha],
                    ));
                    ui_quads.push(QuadCommand::solid_hud(
                        [bx, by + bh - 1.5, bw, 1.5],
                        [0.98, 0.62, 0.22, 0.95 * alpha],
                    ));
                    self.glyph_atlas.push_plain_text(
                        ui_quads,
                        &label,
                        bx + 6.0,
                        by + 5.0,
                        9.0,
                        vp_scale,
                        [1.0, 1.0, 1.0, alpha],
                        true,
                    );
                }
            }

            if let Some(ref dlg) = state.dialogue {
                if state.window_open || state.window_alpha > 0.01 {
                    let win_face = if state.window_open && state.window_alpha > 0.01 {
                        match (
                            &state.gen3.window_face_path,
                            &state.gen3.window_face_texture,
                        ) {
                            (Some(path), Some(layers)) => layers.first().map(|img| (path, img)),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let text_left_inset = if win_face.is_some() { 96.0 } else { 0.0 };
                    let mouth = dlg.sample_mouth_open(self.runtime.external_voice_rms());
                    let effective_alpha =
                        (state.window_alpha * self.settings.dialogue_box_opacity).clamp(0.0, 1.0);
                    let text_opts = TextRenderOptions {
                        show_ruby: self.settings.show_ruby,
                        ruby_scale: 0.48,
                        line_height_mult: 1.22,
                        font_scale: self.settings.font_scale,
                    };
                    push_dialogue_box_ui_with_options(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &DialogueBoxView {
                            speaker: dlg.speaker_name.as_deref(),
                            line: &dlg.line,
                            revealed_chars: dlg.revealed_chars,
                            typewriter_complete: dlg.is_typewriter_complete(),
                            is_notice: dlg.is_notice,
                            already_read: dlg.already_read,
                            window_alpha: effective_alpha,
                            auto_mode: self.runtime.auto_mode,
                            skip_read_mode: self.runtime.skip_read_mode,
                            voice_mouth_open: mouth,
                            text_left_inset,
                        },
                        vp_scale,
                        self.elapsed_secs,
                        text_opts,
                    );
                    // Gen 3.0 transparent dialogue-window face inset (`script_window_face.dat`).
                    if let Some((path, img)) = win_face {
                        let key = format!("{path}#winface");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let alpha = state.window_alpha.clamp(0.0, 1.0);
                        ui_quads.push(QuadCommand::textured_hud(
                            key,
                            [18.0, 194.0, 80.0, 64.0],
                            [1.0, 1.0, 1.0, alpha],
                        ));
                    }
                }
            }

            if let Some(ref ch) = state.choice {
                let mut btns: Vec<ChoiceButtonView<'_>> = ch
                    .options
                    .iter()
                    .map(|o| ChoiceButtonView {
                        index: o.index,
                        label: &o.text,
                        visited: o.visited,
                        enabled: o.enabled,
                        selected: ch.selected == o.index,
                    })
                    .collect();
                if let Some(ref cancel) = ch.cancel_option {
                    btns.push(ChoiceButtonView {
                        index: cancel.index,
                        label: &cancel.text,
                        visited: cancel.visited,
                        enabled: cancel.enabled,
                        selected: ch.selected == cancel.index,
                    });
                }
                self.choice_hit_rects = push_choice_menu_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &btns,
                    ch.is_debug_menu,
                    vp_scale,
                );
            }

            if let Some(ref ois) = state.ois_choice {
                let btns: Vec<OisChoiceButtonView> = ois
                    .options
                    .iter()
                    .map(|o| OisChoiceButtonView {
                        index: o.index,
                        icon_id: o.icon_id,
                        visited: o.visited,
                        selected: ois.selected == o.index,
                    })
                    .collect();
                self.choice_hit_rects =
                    push_ois_choice_ui(ui_quads, &mut self.glyph_atlas, &btns, vp_scale);
            }

            // Gen 2.0c (*Haganai Portable*) `OP 1005` interactive Map Select overlay.
            if let Some(ref ms) = state.map_select {
                let labels: Vec<String> = ms
                    .places
                    .iter()
                    .map(|p| {
                        if p.map_name.is_empty() {
                            p.place_name.clone()
                        } else {
                            format!("{} — {} ({},{})", p.map_name, p.place_name, p.x, p.y)
                        }
                    })
                    .collect();
                let btns: Vec<ChoiceButtonView<'_>> = labels
                    .iter()
                    .enumerate()
                    .map(|(i, lbl)| ChoiceButtonView {
                        index: i,
                        label: lbl.as_str(),
                        visited: false,
                        enabled: true,
                        selected: ms.selected == i,
                    })
                    .collect();
                self.choice_hit_rects =
                    push_choice_menu_ui(ui_quads, &mut self.glyph_atlas, &btns, false, vp_scale);
            }

            // Gen 2.0c (*Haganai Portable*) `OP 1010` Neighbor's Club `AAA` timed choice overlay.
            if let Some(ref aaa) = state.aaa_choice {
                let pct = if aaa.timeout_secs > 0.0 {
                    (aaa.remaining_secs / aaa.timeout_secs).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui_quads.push(QuadCommand::solid_hud(
                    [120.0, 22.0, 240.0, 6.0],
                    [0.08, 0.10, 0.18, 0.85],
                ));
                ui_quads.push(QuadCommand::solid_hud(
                    [120.0, 22.0, 240.0 * pct, 6.0],
                    [0.98, 0.45, 0.25, 0.95],
                ));
                let btns: Vec<ChoiceButtonView<'_>> = aaa
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| ChoiceButtonView {
                        index: i,
                        label: opt.text.as_str(),
                        visited: false,
                        enabled: true,
                        selected: aaa.selected == i,
                    })
                    .collect();
                self.choice_hit_rects =
                    push_choice_menu_ui(ui_quads, &mut self.glyph_atlas, &btns, false, vp_scale);
            }

            if let Some(ref mp_menu) = state.mp_topic_menu {
                let topic_views: Vec<MpTopicItemView<'_>> = mp_menu
                    .slots
                    .iter()
                    .enumerate()
                    .map(|(i, s)| MpTopicItemView {
                        index: i,
                        title: &s.title,
                        selected: mp_menu.selected_topic == i,
                    })
                    .collect();
                let (expanded_title, opt_views): (Option<&str>, Vec<MpTopicOptionView<'_>>) =
                    if let Some(tidx) = mp_menu.expanded_topic {
                        if let Some(slot) = mp_menu.slots.get(tidx) {
                            let opts = slot
                                .options
                                .iter()
                                .enumerate()
                                .map(|(oi, o)| MpTopicOptionView {
                                    index: oi,
                                    label: &o.label,
                                    selected: mp_menu.selected_option == oi,
                                })
                                .collect();
                            (Some(slot.title.as_str()), opts)
                        } else {
                            (None, Vec::new())
                        }
                    } else {
                        (None, Vec::new())
                    };
                self.choice_hit_rects = push_mp_topic_menu_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &MpTopicMenuView {
                        emotion_label: mp_menu.header_label(),
                        topics: &topic_views,
                        expanded_topic_title: expanded_title,
                        options: &opt_views,
                    },
                    vp_scale,
                );
            }

            if let Some(ref doc) = state.document_popup {
                if doc.visible {
                    push_oreimo_document_ui(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &OreimoDocumentView {
                            is_mail_bbs: doc.kind == OreimoDocumentKind::MailBbs,
                            title: doc.title.as_deref(),
                            author: doc.author.as_deref(),
                            date: doc.date.as_deref(),
                            lines: &doc.lines,
                        },
                        vp_scale,
                        self.elapsed_secs,
                    );
                }
            }

            if let Some(ref hit) = state.last_ois_hit {
                let lbl = format!("{} [Zone {}]", hit.mask_name, hit.zone_index);
                push_ois_hit_indicator_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &lbl,
                    state.last_ois_hit_remaining_secs.clamp(0.0, 1.0),
                    vp_scale,
                );
            }

            if let Some(ref tsuk) = state.tsukkomi {
                let progress = if tsuk.timeout_secs > 0.0 {
                    tsuk.remaining_secs / tsuk.timeout_secs
                } else {
                    0.0
                };
                push_tsukkomi_hud(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &TsukkomiHudView {
                        rect: tsuk.rect,
                        progress,
                    },
                    vp_scale,
                    self.elapsed_secs,
                );
            }

            if self.active_video_frame_key.is_none() {
                if let Some(ref movie) = state.movie {
                    push_movie_handoff_ui(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &movie.filename,
                        movie.skippable,
                        vp_scale,
                    );
                }
            }

            if self.runtime.backlog_open {
                let views: Vec<BacklogEntryView<'_>> = state
                    .backlog
                    .iter()
                    .enumerate()
                    .map(|(i, b)| BacklogEntryView {
                        entry_index: i,
                        speaker: b.speaker.as_deref(),
                        line: &b.line,
                        voiced: b.voice_id >= 0 || b.voice_name.is_some(),
                        is_playing: self.backlog_playing_entry == Some(i),
                    })
                    .collect();
                self.backlog_hit_rects = push_backlog_overlay_interactive(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &views,
                    self.runtime.backlog_scroll,
                    vp_scale,
                    self.show_touch_hud,
                );
            }

            if self.show_touch_hud {
                let disc_lbl = format!("D{}", self.runtime.active_disc_index() + 1);
                self.hud_hit_rects = push_mobile_touch_hud_ui_with_inset(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &MobileTouchHudView {
                        auto_mode: self.runtime.auto_mode,
                        skip_read_mode: self.runtime.skip_read_mode,
                        backlog_open: self.runtime.backlog_open,
                        disc_label: Some(&disc_lbl),
                        can_switch_disc: self.runtime.can_switch_disc(),
                    },
                    vp_scale,
                    self.touch_hud_top_inset_px,
                );
            }
        }
    }
}

fn format_generation_label(gen: ogw_vfs::EngineGeneration) -> &'static str {
    use ogw_vfs::EngineGeneration as G;
    match gen {
        G::Gen1_0 => "PSP · Gen 1.0",
        G::Gen1_1 => "PSP · Gen 1.1",
        G::Gen1_1b => "PSP · Gen 1.1b",
        G::Gen2_0 => "PSP · Gen 2.0",
        G::Gen2_0b => "PSP · Gen 2.0b",
        G::Gen2_0c => "PSP · Gen 2.0c",
        G::Gen2_1 => "PSP · Gen 2.1",
        G::Gen2_2 => "PSP · Gen 2.2",
        G::CpkAno => "PSP · CPK-ANO",
        G::CpkSsb => "PSP · CPK-SSB",
        G::Gen3_0 => "PS3 · Gen 3.0",
        G::Unknown => "Unknown",
    }
}

/// Computes current UTC/wall-clock `("HH:MM:SS", "YYYY-MM-DD")` cleanly with zero external crates.
fn current_wall_clock_strings() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;

    // Civil date from Unix days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    (
        format!("{h:02}:{m:02}:{s:02}"),
        format!("{yr:04}-{mo:02}-{d:02}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_script::build_synthetic_obj;
    use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_m7_synthetic_disc(root: &Path) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        // Script 0 (AASTARTPOINT), Script 1 (CH_000), Script 2 (CH_001)
        let jmp1 = 1u32.to_le_bytes();
        let obj0 = build_synthetic_obj("2012/01/01 00:00:00", &[(703, &jmp1)]);

        let t1 = utf16_prefixed("俺の妹");
        let op1800_0 = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
        let mut msg1 = vec![0u8];
        msg1.extend_from_slice(&(-1i16).to_le_bytes());
        msg1.extend_from_slice(&(-1i16).to_le_bytes());
        msg1.extend_from_slice(&utf16_prefixed("桐乃「最初のセリフ」"));
        let jmp2 = 2u32.to_le_bytes();
        let obj1 = build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(700, &t1), (1800, &op1800_0), (100, &msg1), (703, &jmp2)],
        );

        let t2 = utf16_prefixed("バーストする部屋");
        let op1800_1 = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
        let mut msg2 = vec![0u8];
        msg2.extend_from_slice(&(-1i16).to_le_bytes());
        msg2.extend_from_slice(&(-1i16).to_le_bytes());
        msg2.extend_from_slice(&utf16_prefixed("京介「次のチャプター」"));
        let obj2 = build_synthetic_obj(
            "2012/01/01 00:00:00",
            &[(700, &t2), (1800, &op1800_1), (100, &msg2), (705, &[0; 4])],
        );

        let mut archive = vec![0u8; 32768];
        archive[2048..2048 + obj0.len()].copy_from_slice(&obj0);
        archive[8192..8192 + obj1.len()].copy_from_slice(&obj1);
        archive[16384..16384 + obj2.len()].copy_from_slice(&obj2);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm = format!(
            "res.dat 0 32768 0 0 1 \r\n\
             \tscript 2048 24576 0 0 3 \r\n\
             \t\tAASTARTPOINT 2048 4096 0 0 1 \r\n\
             \t\t\t000 2048 4096 0 0 1 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
             \t\tAKYO_0000A 8192 4096 0 0 1 \r\n\
             \t\t\t000 8192 4096 0 0 1 \r\n\
             \t\t\t\t000scriptAKYO_0000A.obj.gz 8192 {} {} \r\n\
             \t\tAKYO_0010A 16384 4096 0 0 1 \r\n\
             \t\t\t000 16384 4096 0 0 1 \r\n\
             \t\t\t\t000scriptAKYO_0010A.obj.gz 16384 {} {} \r\n",
            obj0.len(),
            crc32_mpeg2(&obj0),
            obj1.len(),
            crc32_mpeg2(&obj1),
            obj2.len(),
            crc32_mpeg2(&obj2),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[(
            "scriptname.txt",
            b"AASTARTPOINT.txt\r\nAKYO_0000A.txt\r\nAKYO_0010A.txt\r\n",
        )]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&3u32.to_le_bytes());
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&4u32.to_le_bytes());
        z1.extend_from_slice(&4u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&2u32.to_le_bytes());
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&2u32.to_le_bytes());
        z3.extend_from_slice(&2u32.to_le_bytes());
        z3.extend_from_slice(&2u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    }

    #[test]
    fn inspector_toggle_audio_failures_and_snapshot_round_trip() {
        use ogw_script::{ObjOperands, VmHost};
        let base = std::env::temp_dir().join(format!(
            "ogw_diag_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let disc = base.join("disc");
        build_m7_synthetic_disc(&disc);
        let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
        let mut core = VnPlayerCore::open(mount, None, Some(&base.join("saves")), false).unwrap();
        let mut audio = NullAudioBackend::default();
        core.runtime.update(0.016).unwrap();
        assert_eq!(core.runtime.diagnostics().counters.unhandled_ops, 0);
        assert_eq!(
            core.runtime.diagnostics().trace().back().unwrap().opcode,
            Some(100)
        );
        let host = core.runtime.host_mut();
        assert!(!host.dispatch_game_command(65535, "TEST", &ObjOperands::FixedI32(vec![])));
        host.on_unhandled_op(1, 2, 65535, "TEST");
        host.on_invalid_target(1, 2, "choice", 500, 4);
        host.on_load_bg_by_name("missing_bg", 0);
        host.on_play_se_by_name("missing_se");
        host.on_play_voice_by_name("missing_voice");
        host.on_play_bgm_by_name("missing_bgm", 0);
        host.on_play_se(100, 100);
        host.state.audio_cues.push(AudioCue::PlayVoice {
            voice_id: 37,
            script_id: 1,
            insn_index: 2,
            lip_sync: None,
        });
        core.dispatch_audio(&mut audio);
        let d = core.runtime.diagnostics();
        assert_eq!(d.counters.unhandled_ops, 1);
        assert_eq!(d.counters.audio_errors, 5);
        assert!(d.counters.missing_assets >= 1);
        assert!(d
            .warnings_and_errors()
            .iter()
            .any(|e| e.code == "invalid_target"));
        assert!(!core.debug_overlay_visible);
        core.handle_action(PlayerAction::ToggleDebugOverlay, &mut audio);
        assert!(core.debug_overlay_visible);
        let mut ui = Vec::new();
        core.render_debug_inspector(&mut ui, 1.0, &[]);
        assert!(!ui.is_empty());
        core.handle_action(PlayerAction::DumpDiagnosticSnapshot, &mut audio);
        assert!(core.take_diagnostic_dump_request());
        assert!(!core.take_diagnostic_dump_request());
        core.handle_action(PlayerAction::ToggleDebugOverlay, &mut audio);
        assert!(!core.debug_overlay_visible);
        let path = core
            .runtime
            .dump_report_to_dir(&base, Some(b"png"))
            .unwrap();
        assert_eq!(std::fs::read(path.with_extension("png")).unwrap(), b"png");
        let report: crate::DiagnosticReport =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(report.script_stem, "AKYO_0000A");
        assert_eq!(report.counters, core.runtime.diagnostics().counters);
        assert_eq!(report.trace.len(), core.runtime.diagnostics().trace().len());
        assert_eq!(
            report.warnings_and_errors.len(),
            core.runtime.diagnostics().warnings_and_errors().len()
        );
        assert!(report.vm["local_vars"].is_object());
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn title_menu_flowchart_settings_and_loose_translation_overrides_work_end_to_end() {
        use crate::save::SaveSnapshot;
        let base = std::env::temp_dir().join(format!(
            "ogw_m7_player_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let disc = base.join("disc1");
        let save_dir = base.join("saves");
        let override_dir = base.join("mods");
        build_m7_synthetic_disc(&disc);

        // Place a loose-file English translation override for AKYO_0000A!
        std::fs::create_dir_all(override_dir.join("NPJH-50568/translations")).unwrap();
        std::fs::write(
            override_dir.join("NPJH-50568/translations/AKYO_0000A.json"),
            r#"{ "2": "Kirino「First translated English line!」" }"#,
        )
        .unwrap();

        let mount = MultiDiscMount::open_discs(&[disc], &[override_dir], false).unwrap();
        let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
        let mut audio = NullAudioBackend::default();

        // 1. Enter Title Screen & navigate to Settings -> toggle Unlock All & adjust Master Volume
        core.enter_title_screen(&mut audio);
        assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);
        core.handle_action(PlayerAction::ChooseIndex(5), &mut audio); // Settings
        assert_eq!(core.overlay_mode, PlayerOverlayMode::Settings);
        core.handle_action(PlayerAction::NavigateRight, &mut audio); // Master vol 85% -> 90%
        assert!((core.settings.master_volume - 0.90).abs() < 1e-4);
        assert!((audio.master_volume - 0.90).abs() < 1e-4);
        // Navigate to row 7 (Unlock All Gallery & Flow) and enable it
        for _ in 0..7 {
            core.handle_action(PlayerAction::NavigateDown, &mut audio);
        }
        core.handle_action(PlayerAction::Advance, &mut audio);
        assert!(core.settings.unlock_all_gallery);
        assert!(save_dir.join("settings.json").is_file());
        // Return to Title Menu
        core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
        assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);

        // 2. Open Flowchart -> select node #1 (CH_001, unlocked via Unlock All) and jump!
        core.handle_action(PlayerAction::ChooseIndex(3), &mut audio); // Flowchart
        assert_eq!(core.overlay_mode, PlayerOverlayMode::Flowchart);
        assert_eq!(core.flowchart.as_ref().unwrap().nodes.len(), 2);
        core.handle_action(PlayerAction::NavigateRight, &mut audio);
        assert_eq!(core.flowchart_selected, 1);
        core.handle_action(PlayerAction::Advance, &mut audio);
        assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
        assert_eq!(core.runtime.vm().state().script_id, 2);

        // 3. Return to Title Menu -> New Game -> verify loose JSON translation override took effect!
        core.enter_title_screen(&mut audio);
        core.handle_action(PlayerAction::ChooseIndex(0), &mut audio); // New Game -> script #1
        assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
        assert_eq!(core.runtime.vm().state().script_id, 1);
        let dlg = core.runtime.state().dialogue.as_ref().unwrap();
        assert_eq!(dlg.speaker_name.as_deref(), Some("Kirino"));
        assert!(dlg
            .line
            .plain_text()
            .contains("First translated English line!"));
        assert_eq!(core.runtime.state().stats.translation_overrides_applied, 1);

        // 4. Quick Save -> Title Menu -> Continue restores cleanly
        core.quick_save();
        assert!(core.save_manager.has_any_save(SAVE_SLOT_COUNT));
        core.enter_title_screen(&mut audio);
        assert!(core.transition_snapshot_dirty);
        core.handle_action(PlayerAction::ChooseIndex(1), &mut audio); // Continue
        assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
        assert_eq!(core.runtime.vm().state().script_id, 1);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn confirm_dialog_settings_sliders_backlog_replay_and_delete_slot_work() {
        use crate::save::SaveSnapshot;
        let base = std::env::temp_dir().join(format!(
            "ogw_wave2b_player_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let disc = base.join("disc1");
        let save_dir = base.join("saves");
        build_m7_synthetic_disc(&disc);

        let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
        let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
        let mut audio = NullAudioBackend::default();

        // 1. Settings slider click maps exact proportional value on track `224..=360`
        assert!(core.set_settings_slider_from_virtual_x(0, 292.0, &mut audio));
        assert!((core.settings.master_volume - 0.5).abs() < 1e-3);
        assert!(!core.set_settings_slider_from_virtual_x(0, 100.0, &mut audio));
        assert!(core.set_settings_slider_from_virtual_x(10, 224.0 + 136.0 * 0.5, &mut audio));
        assert!((core.settings.font_scale - 1.1).abs() < 1e-3);
        assert!(core.set_settings_slider_from_virtual_x(11, 224.0 + 136.0, &mut audio));
        assert!((core.settings.dialogue_box_opacity - 1.0).abs() < 1e-3);

        // 2. Save to slot 0, delete slot 0 via confirm dialog (Cancel leaves it, Confirm removes it)
        core.save_slot(0);
        assert!(core.save_manager.slot_path(0).is_file());
        core.request_confirm(PendingConfirmAction::DeleteSave(0), &mut audio);
        assert_eq!(
            core.pending_confirm,
            Some((PendingConfirmAction::DeleteSave(0), false))
        );
        // Advance on default `false` (Cancel) keeps the slot
        core.handle_action(PlayerAction::Advance, &mut audio);
        assert!(core.pending_confirm.is_none());
        assert!(core.save_manager.slot_path(0).is_file());

        // Toggle to Confirm (`true`) and advance -> deletes slot
        core.request_confirm(PendingConfirmAction::DeleteSave(0), &mut audio);
        core.handle_action(PlayerAction::NavigateRight, &mut audio);
        assert_eq!(
            core.pending_confirm,
            Some((PendingConfirmAction::DeleteSave(0), true))
        );
        core.handle_action(PlayerAction::Advance, &mut audio);
        assert!(!core.save_manager.slot_path(0).exists());

        // 3. Backlog voice replay emits audio cues for numeric and named entries
        core.runtime
            .host_mut()
            .state
            .backlog
            .push_back(crate::save::BacklogEntry {
                script_id: 1,
                insn_index: 2,
                speaker: Some("A".into()),
                line: ogw_script::DialogueLine::parse("A「テスト」"),
                voice_id: 42,
                voice_name: None,
                voice_volume: 1.0,
            });
        core.runtime
            .host_mut()
            .state
            .backlog
            .push_back(crate::save::BacklogEntry {
                script_id: 1,
                insn_index: 3,
                speaker: Some("B".into()),
                line: ogw_script::DialogueLine::parse("B「名前」"),
                voice_id: -1,
                voice_name: Some("voice_clip_01".into()),
                voice_volume: 1.0,
            });
        assert!(core.runtime.replay_backlog_voice(0));
        assert!(matches!(
            core.runtime.drain_audio_cues().as_slice(),
            [AudioCue::PlayVoice { voice_id: 42, .. }]
        ));
        assert!(core.runtime.replay_backlog_voice(1));
        assert!(matches!(
            core.runtime.drain_audio_cues().as_slice(),
            [AudioCue::PlayNamedVoice { ref path, .. }] if path == "voice_clip_01"
        ));

        // 4. Clean `reset_for_new_game` clears transient overlays, backlog, and pending flags
        core.runtime.host_mut().state.banner_text = Some("Old".into());
        core.runtime.host_mut().state.banner_remaining_secs = 2.0;
        core.runtime.host_mut().state.window_open = false;
        core.runtime.host_mut().state.window_alpha = 0.0;
        core.runtime.auto_mode = true;
        core.runtime.skip_read_mode = true;
        core.runtime.ui_hidden = true;
        core.runtime.reset_for_new_game(1).unwrap();
        assert!(core.runtime.state().banner_text.is_none());
        assert!(core.runtime.state().backlog.is_empty());
        assert!(core.runtime.state().window_open);
        assert!((core.runtime.state().window_alpha - 1.0).abs() < 1e-5);
        assert!(!core.runtime.auto_mode);
        assert!(!core.runtime.skip_read_mode);
        assert!(!core.runtime.ui_hidden);

        // 5. Title screen generation labels are human-readable
        assert_eq!(
            format_generation_label(ogw_vfs::EngineGeneration::Gen3_0),
            "PS3 · Gen 3.0"
        );
        assert_eq!(
            format_generation_label(ogw_vfs::EngineGeneration::Gen2_1),
            "PSP · Gen 2.1"
        );
        assert_eq!(
            format_generation_label(ogw_vfs::EngineGeneration::Gen1_1),
            "PSP · Gen 1.1"
        );

        // 6. Gallery opened from InGame without playing audio preserves story BGM
        core.overlay_mode = PlayerOverlayMode::InGame;
        core.open_gallery(PlayerOverlayMode::InGame);
        let stopped_before = audio.stopped_all;
        core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
        assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
        assert_eq!(audio.stopped_all, stopped_before);

        // 7. Interactive backlog voiced tap keeps backlog open; outside tap closes it
        core.runtime
            .host_mut()
            .state
            .backlog
            .push_back(crate::save::BacklogEntry {
                script_id: 1,
                insn_index: 2,
                speaker: Some("A".into()),
                line: ogw_script::DialogueLine::parse("A「再生テスト」"),
                voice_id: 77,
                voice_name: None,
                voice_volume: 1.0,
            });
        core.runtime.backlog_open = true;
        core.backlog_hit_rects = vec![UiHitRect {
            index: 0,
            rect: [40.0, 60.0, 380.0, 24.0],
        }];
        let vp = ViewportRect::fit_aspect(960, 544);
        core.last_viewport = vp;
        let _ = core.handle_pointer_tap(120.0, 140.0, &mut audio);
        assert!(core.runtime.backlog_open);
        assert_eq!(core.backlog_playing_entry, Some(0));
        let _ = core.handle_pointer_tap(20.0, 20.0, &mut audio);
        assert!(!core.runtime.backlog_open);

        // 8. Mouse wheel, flowchart pan & search helpers
        core.overlay_mode = PlayerOverlayMode::Settings;
        core.settings_selected = 0;
        core.handle_mouse_wheel(-1, &mut audio);
        assert_eq!(core.settings_selected, 1);
        core.handle_mouse_wheel(1, &mut audio);
        assert_eq!(core.settings_selected, 0);

        core.overlay_mode = PlayerOverlayMode::SaveSlot;
        core.load_slot_selected = 0;
        core.handle_mouse_wheel(-1, &mut audio);
        assert_eq!(core.load_slot_selected, 6);

        core.open_flowchart(PlayerOverlayMode::TitleMenu);
        core.pan_flowchart(32.0, 48.0);
        assert!(core.flowchart_scroll.0 >= 32.0);
        assert!(core.flowchart_scroll.1 >= 48.0);
        core.set_flowchart_search("CH_001");
        assert!(!core.matching_flowchart_indices().is_empty());
        core.clear_flowchart_search();
        assert_eq!(core.matching_flowchart_indices().len(), 2);

        // 9. Confirm dialog pointer click on HIT_CONFIRM_OK deletes slot
        core.save_slot(0);
        assert!(core.save_manager.slot_path(0).is_file());
        core.overlay_mode = PlayerOverlayMode::SaveSlot;
        core.choice_hit_rects = vec![UiHitRect {
            index: HIT_DELETE_BASE + 1,
            rect: [100.0, 40.0, 30.0, 18.0],
        }];
        let _ = core.handle_pointer_tap(220.0, 96.0, &mut audio);
        assert_eq!(
            core.pending_confirm,
            Some((PendingConfirmAction::DeleteSave(0), false))
        );
        core.choice_hit_rects = vec![UiHitRect {
            index: HIT_CONFIRM_OK,
            rect: [260.0, 150.0, 100.0, 22.0],
        }];
        let _ = core.handle_pointer_tap(600.0, 320.0, &mut audio);
        assert!(core.pending_confirm.is_none());
        assert!(!core.save_manager.slot_path(0).exists());

        let _ = std::fs::remove_dir_all(&base);
    }
}
