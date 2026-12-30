mod camera_fx;
mod gen3;
mod host;
mod host_games;
mod host_gen3;
mod host_portraits;
mod host_vm;
mod presentation;
mod runtime;
mod runtime_input;
mod runtime_save;
pub mod toradora_map;

#[cfg(test)]
mod tests;

pub(crate) use camera_fx::{
    background_layer_slots, foreground_layer_slots, layer_renders_behind_portraits,
    layer_source_uv, layer_source_uv_for_generation,
};
pub use camera_fx::{
    decode_fade_rgb, CameraState, ColorGradingState, SceneTransitionState, ScreenOverlayState,
    VisualLayerState,
};
use gen3::find_gen3_anim_clip;
pub use gen3::{
    gen3_face_expr_alias, gen3_motion_name_alias, gen3_stage_bundle_for_name,
    EvaluatedGen3ActorRig, Gen3ActorState, Gen3ChatPanelState, Gen3SubsystemState,
};
pub(crate) use presentation::is_silence_only_dialogue;
use presentation::{build_sos2_topic_presentation, clean_choice_label, default_aaa_slot};
pub use presentation::{
    character_key_for_mp_bundle, count_visible_chars, haganai_speaker_name, toaru_speaker_name,
    AaaChoicePresentation, AssetResolutionStats, AudioCue, ChoiceItemView, ChoicePresentation,
    DialoguePresentation, HaganaiKeywordToast, Live2dHitResult, MapSelectPlaceView,
    MapSelectPresentation, MovieHandoff, MpTopicPresentation, OisChoiceItemView,
    OisChoicePresentation, RuntimeBlock, TopicMenuDispatch, ToradoraMapSelectMeta,
    TsukkomiPresentation,
};
pub use toradora_map::{ActiveTownMapScene, ToradoraMapAction, ToradoraTownMapState};

use crate::assets::SceneAssetResolver;
use crate::diagnostics::RuntimeDiagnostics;
use crate::portrait::Live2dPortraitActor;
use crate::portrait::MotionPortraitActor;
use crate::portrait::MpTopicSlot;
use crate::portrait::StaticSpritePortrait;
use crate::profile::PSP_VIRTUAL_HEIGHT;
use crate::profile::PSP_VIRTUAL_WIDTH;
use crate::save::AnohanaSubsystemState;
use crate::save::BacklogEntry;
use crate::save::HaganaiSubsystemState;
use crate::save::HennekoSubsystemState;
use crate::save::InventoryItem;
use crate::save::OokamiSubsystemState;
use crate::save::OreimoDocumentPopup;
use crate::save::Sos2State;
use crate::save::SosState;
use crate::save::ToaruSubsystemState;
use crate::save::TownMapPin;
use crate::script_host::DiscTextTables;
use crate::script_host::ResolvedScriptEntry;
use ogw_gfx::DecodedGim;
use ogw_gfx::PostEffectState;
use ogw_script::IrScript;
use ogw_script::LayerSlot;
use ogw_script::ScriptVm;
use ogw_script::VoicePack;
use ogw_script::VoicePackEntry;
use ogw_script::Zz1Table;
use ogw_script::Zz2Table;
use ogw_script::Zz3Table;
use ogw_vfs::DiscSlot;
use ogw_vfs::EngineGeneration;
use ogw_vfs::MountedVfs;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::collections::HashMap;
use std::collections::HashSet;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Arc;

const MAX_BACKLOG_ENTRIES: usize = 200;
const GEN3_TO_PSP_SCALE_X: f32 = PSP_VIRTUAL_WIDTH as f32 / 1280.0;
const GEN3_CAMERA_ASPECT: f32 = 1280.0 / 720.0;

/// Complete live visual & presentation state owned by `SceneHost`.
pub struct SceneState {
    pub layers: BTreeMap<LayerSlot, VisualLayerState>,
    pub portraits: BTreeMap<u16, StaticSpritePortrait>,
    pub live2d_portraits: BTreeMap<u32, Live2dPortraitActor>,
    pub motion_portrait: Option<MotionPortraitActor>,
    pub mp_topics: BTreeMap<u32, MpTopicSlot>,
    pub mp_active_slots: Vec<u32>,
    pub mp_topic_menu: Option<MpTopicPresentation>,
    pub active_speaker_slots: Vec<u16>,
    pub location_name: Option<String>,
    pub location_bg_id: Option<String>,
    pub calendar_date: Option<(u8, u8, u8)>,
    pub map_pins: Vec<TownMapPin>,
    pub map_event_labels: Vec<String>,
    pub map_overlay_active: bool,
    pub inventory: Vec<InventoryItem>,
    pub ois_active: bool,
    pub last_ois_hit: Option<Live2dHitResult>,
    pub last_ois_hit_remaining_secs: f32,
    pub document_popup: Option<OreimoDocumentPopup>,
    /// Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) S.O.S. conversation & School Festival state.
    pub sos_state: SosState,
    /// Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II & Phase-Jump timeline state.
    pub sos2_state: Sos2State,
    /// Gen 2.0c (*Haganai Portable*) keywords, Neighbor's Club AAA, flowmap, and rank state.
    pub haganai: HaganaiSubsystemState,
    /// Gen 1.1b (*Ookami Kakushi*) Actpedia and layer-group state.
    pub ookami: OokamiSubsystemState,
    /// Gen 2.2 (*Henneko*) Manpu, tint, accessories, Daihinmin, and Live2D interactive state.
    pub henneko: HennekoSubsystemState,
    /// `CpkAno` (*Anohana*) keywords, Chichibu map pins, speaker, and `.PSP` sprite slots.
    pub anohana: AnohanaSubsystemState,
    /// `CpkSsb` (*Toaru Ensemble*) Day/Hour/Route tag, scenario IDs, actors, and route flags.
    pub toaru: ToaruSubsystemState,
    /// Gen 3.0 PS3 (*Oreimo Happy End*) 3D PhyreEngine actors, camera, and 2D slot tables.
    pub gen3: Gen3SubsystemState,
    /// Active Gen 2.0c `OP 1005`, Gen 2.2 `OP 1003`, or Gen 1.1 town-map hub overlay.
    pub map_select: Option<MapSelectPresentation>,
    /// Active Gen 1.1 (*Toradora! Portable!*) `_<stem>.csv` town-map hub state machine.
    pub toradora_map: Option<toradora_map::ToradoraTownMapState>,
    /// Active Gen 2.0c `OP 1010` Neighbor's Club `AAA` timed choice overlay.
    pub aaa_choice: Option<AaaChoicePresentation>,
    /// Active transient toast banner for `OP 1004` keyword unlocks.
    pub keyword_toast: Option<HaganaiKeywordToast>,
    pub unlocked_cgs: BTreeSet<String>,
    pub unlocked_bgms: BTreeSet<String>,
    pub cleared_endings: BTreeSet<String>,
    pub visited_flowchart_nodes: BTreeSet<String>,
    /// Gen 2.x `OP 1002` (`SYS_SAVE_ALLOW`) save/backlog/skip permission flags.
    pub sys_save_flags: [i32; 3],
    /// Gen 2.x `OP 1000` / `OP 1003` UI/cut-in transition speed parameter.
    pub sys_transition_speed: f32,
    /// Most recent Gen 2.x `OP 1000` (`SYS_TRANSITION`) raw operand words.
    pub last_sys_transition: Option<Vec<u32>>,
    pub portrait_tint: [f32; 3],
    pub screen_overlay: ScreenOverlayState,
    pub scene_transition: SceneTransitionState,
    pub color_grading: ColorGradingState,
    pub camera: CameraState,
    pub window_open: bool,
    pub window_alpha: f32,
    window_target_alpha: f32,
    window_fade_speed: f32,
    pub chapter_title: Option<String>,
    pub banner_text: Option<String>,
    pub banner_texture_key: Option<String>,
    pub banner_texture: Option<Arc<DecodedGim>>,
    pub banner_remaining_secs: f32,
    pub dialogue: Option<DialoguePresentation>,
    pub choice: Option<ChoicePresentation>,
    pub ois_choice: Option<OisChoicePresentation>,
    pub tsukkomi: Option<TsukkomiPresentation>,
    pub movie: Option<MovieHandoff>,
    pub backlog: VecDeque<BacklogEntry>,
    pub active_bgm_label: [Option<String>; 2],
    pub last_se_label: Option<String>,
    pub active_voice_label: Option<String>,
    pub audio_cues: Vec<AudioCue>,
    pub stats: AssetResolutionStats,
}

impl Default for SceneState {
    fn default() -> Self {
        Self {
            layers: BTreeMap::new(),
            portraits: BTreeMap::new(),
            live2d_portraits: BTreeMap::new(),
            motion_portrait: None,
            mp_topics: BTreeMap::new(),
            mp_active_slots: Vec::new(),
            mp_topic_menu: None,
            active_speaker_slots: Vec::new(),
            location_name: None,
            location_bg_id: None,
            calendar_date: None,
            map_pins: Vec::new(),
            map_event_labels: Vec::new(),
            map_overlay_active: false,
            inventory: Vec::new(),
            ois_active: false,
            last_ois_hit: None,
            last_ois_hit_remaining_secs: 0.0,
            document_popup: None,
            sos_state: SosState::default(),
            sos2_state: Sos2State::default(),
            haganai: HaganaiSubsystemState::default(),
            ookami: OokamiSubsystemState::default(),
            henneko: HennekoSubsystemState::default(),
            anohana: AnohanaSubsystemState::default(),
            toaru: ToaruSubsystemState::default(),
            gen3: Gen3SubsystemState::default(),
            map_select: None,
            toradora_map: None,
            aaa_choice: None,
            keyword_toast: None,
            unlocked_cgs: BTreeSet::new(),
            unlocked_bgms: BTreeSet::new(),
            cleared_endings: BTreeSet::new(),
            visited_flowchart_nodes: BTreeSet::new(),
            sys_save_flags: [0, 1, 1],
            sys_transition_speed: 1.0,
            last_sys_transition: None,
            portrait_tint: [1.0, 1.0, 1.0],
            screen_overlay: ScreenOverlayState::default(),
            scene_transition: SceneTransitionState::default(),
            color_grading: ColorGradingState::default(),
            camera: CameraState::default(),
            window_open: true,
            window_alpha: 1.0,
            window_target_alpha: 1.0,
            window_fade_speed: 4.0,
            chapter_title: None,
            banner_text: None,
            banner_texture_key: None,
            banner_texture: None,
            banner_remaining_secs: 0.0,
            dialogue: None,
            choice: None,
            ois_choice: None,
            tsukkomi: None,
            movie: None,
            backlog: VecDeque::new(),
            active_bgm_label: [None, None],
            last_se_label: None,
            active_voice_label: None,
            audio_cues: Vec::new(),
            stats: AssetResolutionStats::default(),
        }
    }
}

impl SceneState {
    /// Returns `true` while the dialogue window alpha is actively interpolating toward its target.
    pub fn is_window_fading(&self) -> bool {
        self.window_fade_speed > 0.0 && (self.window_alpha - self.window_target_alpha).abs() > 1e-4
    }

    /// Clears transient overlays, banners, topic menus, prompts, and restores dialogue window visibility.
    pub fn reset_transient_overlays(&mut self) {
        self.map_select = None;
        self.toradora_map = None;
        self.aaa_choice = None;
        self.keyword_toast = None;
        self.banner_text = None;
        self.banner_texture_key = None;
        self.banner_texture = None;
        self.banner_remaining_secs = 0.0;
        self.mp_topics.clear();
        self.mp_active_slots.clear();
        self.mp_topic_menu = None;
        self.active_speaker_slots.clear();
        self.map_event_labels.clear();
        self.map_overlay_active = false;
        self.ois_active = false;
        self.last_ois_hit = None;
        self.last_ois_hit_remaining_secs = 0.0;
        self.document_popup = None;
        self.tsukkomi = None;
        self.choice = None;
        self.ois_choice = None;
        self.movie = None;
        self.dialogue = None;
        self.window_open = true;
        self.window_alpha = 1.0;
        self.window_target_alpha = 1.0;
        self.window_fade_speed = 4.0;
    }

    /// Builds the GPU [`PostEffectState`] combining active scene transition, flash, camera shake,
    /// blur vignette, and color-grading filters (sepia, monochrome, mood tint).
    pub fn build_post_effect_state(&self) -> PostEffectState {
        let shake_px = self.camera.shake_delta();
        let shake_uv = [
            shake_px[0] / PSP_VIRTUAL_WIDTH as f32,
            shake_px[1] / PSP_VIRTUAL_HEIGHT as f32,
        ];
        let flash_alpha = if self.screen_overlay.is_flash {
            self.screen_overlay.alpha
        } else {
            0.0
        };
        let vignette = self
            .color_grading
            .vignette_strength
            .max(self.camera.blur_strength * 0.45)
            .clamp(0.0, 1.0);

        PostEffectState {
            transition_kind: self.scene_transition.kind,
            transition_progress: self.scene_transition.progress,
            transition_softness: self.scene_transition.softness,
            transition_to_color: self.scene_transition.to_color,
            transition_color: self.scene_transition.color_rgb,
            flash_color: self.screen_overlay.color_rgb,
            flash_alpha,
            filter_kind: self.color_grading.kind,
            filter_strength: self.color_grading.strength,
            filter_tint: self.color_grading.tint_rgb,
            vignette_strength: vignette,
            shake_offset_uv: shake_uv,
            ..Default::default()
        }
    }
}

/// `VmHost` implementation backing `SceneRuntime` with live VFS asset resolution,
/// portrait actor state, layer transitions, camera effects, and audio cues.
pub struct SceneHost {
    pub diagnostics: RuntimeDiagnostics,
    vfs: MountedVfs,
    generation: EngineGeneration,
    disc_id: String,
    tables: DiscTextTables,
    zz1: Zz1Table,
    zz2: Zz2Table,
    zz3: Zz3Table,
    resolved_scripts: Vec<ResolvedScriptEntry>,
    assets: SceneAssetResolver,
    ir_cache: HashMap<usize, IrScript>,
    voicepack_cache: HashMap<usize, Option<VoicePack>>,
    voiced_ordinals: HashMap<usize, HashMap<usize, usize>>,
    current_script_stem: Option<String>,
    pending_mp_blink: Option<(u32, u32, u32)>,
    pending_mp_camera: Option<[f32; 3]>,
    pending_mp_sway: Option<[f32; 2]>,
    pending_mp_topic_yield: bool,
    pending_sos_btd_menu: Option<MpTopicPresentation>,
    pending_loose_voice_lip_sync: Option<VoicePackEntry>,
    pending_loose_voice_name: Option<String>,
    pending_document_yield: bool,
    pending_wait_ms: Option<u32>,
    pending_gen3_route_ui: Option<(String, String, String)>,
    active_gen3_route_ui_var: Option<String>,
    pending_local_writes: Vec<(u32, i32)>,
    pending_gen11_clock_end: bool,
    gen11_clock_tried: HashMap<(usize, usize), Vec<i32>>,
    toradora_disabled_events: HashSet<String>,
    toradora_spawn_override: Option<(String, i32, i32)>,
    pending_toradora_map_commit: bool,
    gen10_parent_index: Option<host_games::Gen10ParentIndex>,
    pub state: SceneState,
    /// When true, verifies CRI audio headers on every BGM/SE/Voice cue (used by `ogw-cli scene-smoke`).
    pub verify_audio_headers: bool,
}

/// Real-time frame-driven visual novel runtime owning `ScriptVm` + `SceneHost`
/// with optional multi-disc hot-swap (`MultiDiscMount`) and shared `SystemSave` persistence.
pub struct SceneRuntime {
    vm: ScriptVm,
    host: SceneHost,
    block: RuntimeBlock,
    disc_slots: Vec<DiscSlot>,
    active_disc_index: usize,
    logical_series_id: String,
    override_dirs: Vec<PathBuf>,
    verify_crc: bool,
    pub auto_mode: bool,
    pub skip_read_mode: bool,
    pub skip_unread: bool,
    pub typewriter_chars_per_sec: f32,
    pub auto_delay_secs: f32,
    pub ui_hidden: bool,
    pub backlog_open: bool,
    pub backlog_scroll: usize,
    external_voice_rms: f32,
    play_time_secs: f64,
    pub movie_elapsed_secs: f32,
    pub movie_skip_grace_secs: f32,
}
