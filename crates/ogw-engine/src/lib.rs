pub mod assets;
pub mod fingerprint;
pub mod portrait;
pub mod profile;
pub mod save;
pub mod scene;
pub mod script_host;

pub use assets::{
    decode_gim_or_bundle, infer_live2d_textures_for_model, mp_bundle_name_for_model_id,
    DecodedTextureMap, MpBundleIndex, ResolvedAudioHeader, ResolvedAudioTrack, ResolvedGimAsset,
    SceneAssetResolver,
};
pub use fingerprint::{
    generate_fingerprint, EngineError, FirstDatEntrySummary, FirstDatSummary, GameFingerprint,
    Result, SeekmapSummary,
};
pub use portrait::{
    Live2dPortraitActor, MotionPortraitActor, MpTopicSlot, SavedLive2dPortraitState,
    SavedMotionPortraitState, SavedPortraitState, StaticSpritePortrait,
};
pub use profile::{
    lookup_known_game, KnownGame, PortraitActor, KNOWN_GAMES, PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH,
};
pub use save::{BacklogEntry, SaveManager, SaveSlotInfo, SaveSnapshot};
pub use scene::{
    count_visible_chars, decode_fade_rgb, AssetResolutionStats, AudioCue, CameraState,
    ChoiceItemView, ChoicePresentation, DialoguePresentation, MovieHandoff, OisChoiceItemView,
    OisChoicePresentation, RuntimeBlock, SceneHost, SceneRuntime, SceneState, ScreenOverlayState,
    TsukkomiPresentation, VisualLayerState,
};
pub use script_host::{
    load_disc_text_tables, DiscTextTables, ResolvedScriptEntry, SmokeRunReport, VfsScriptHost,
};
