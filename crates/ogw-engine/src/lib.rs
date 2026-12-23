pub mod assets;
pub mod fingerprint;
pub mod flowchart;
pub mod gallery;
pub mod library;
pub mod player;
pub mod portrait;
pub mod profile;
pub mod save;
pub mod scene;
pub mod script_host;
pub mod settings;
pub mod translation;

pub use library::{GameLibrary, GameLibraryEntry, LibraryDiscEntry, LibraryScanReport};

pub use assets::{
    decode_gim_or_bundle, infer_live2d_textures_for_model, mp_bundle_name_for_model_id,
    DecodedTextureMap, MpBundleIndex, ResolvedAudioHeader, ResolvedAudioTrack, ResolvedGimAsset,
    SceneAssetResolver, UiSfxKind,
};
pub use fingerprint::{
    generate_fingerprint, EngineError, FirstDatEntrySummary, FirstDatSummary, GameFingerprint,
    Result, SeekmapSummary,
};
pub use flowchart::{FlowchartEdge, FlowchartGraph, FlowchartNode, FlowchartNodeKind};
pub use gallery::{
    parse_oreimo_album_list, parse_toradora_album_list, CgGalleryGroup, GalleryCatalog, MovieEntry,
    MusicTrackEntry, ToradoraCardEntry, ToradoraClockVoice, ToradoraExtrasIndex,
    ToradoraVoiceEntry,
};
pub use player::{
    dispatch_audio_cues, AudioOutputBackend, GalleryTab, NullAudioBackend, PlayerAction,
    PlayerOverlayMode, TitleMenuItem, ToradoraExtraTab, VnPlayerCore,
};
pub use portrait::{
    Live2dPortraitActor, MotionPortraitActor, MpTopicSlot, SavedLive2dPortraitState,
    SavedMotionPortraitState, SavedPortraitState, StaticSpritePortrait,
};
pub use profile::{
    canonical_series_save_id, lookup_known_game, KnownGame, PortraitActor, KNOWN_GAMES,
    PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH,
};
pub use save::{
    build_dialogue_preview, format_play_time, BacklogEntry, InventoryItem, OreimoDocumentKind,
    OreimoDocumentPopup, SaveManager, SaveSlotInfo, SaveSnapshot, SystemSave, TownMapPin,
    SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH,
};
pub use scene::{
    character_key_for_mp_bundle, count_visible_chars, decode_fade_rgb, AssetResolutionStats,
    AudioCue, CameraState, ChoiceItemView, ChoicePresentation, ColorGradingState,
    DialoguePresentation, Live2dHitResult, MovieHandoff, MpTopicPresentation, OisChoiceItemView,
    OisChoicePresentation, RuntimeBlock, SceneHost, SceneRuntime, SceneState, SceneTransitionState,
    ScreenOverlayState, TsukkomiPresentation, VisualLayerState,
};
pub use script_host::{
    load_disc_text_tables, DiscTextTables, ResolvedScriptEntry, SmokeRunReport, VfsScriptHost,
};
pub use settings::UserSettings;
pub use translation::{
    apply_translation_overrides, extract_translation_template, resolve_translation_dir,
    resolve_translation_override_file, validate_inline_tags, verify_script_translation,
    ScriptTranslationCheck, ScriptTranslationFile, ScriptTranslationOverrides, TranslationEntry,
    TranslationEntryKind,
};
