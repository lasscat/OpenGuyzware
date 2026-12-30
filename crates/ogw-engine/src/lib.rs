pub mod assets;
pub mod audit;
pub mod diagnostics;
pub mod fingerprint;
pub mod flowchart;
pub mod gallery;
pub mod gen3_catalog;
pub mod library;
pub mod patches;
pub mod player;
pub mod portrait;
pub mod profile;
pub mod save;
pub mod save_interop;
pub mod scene;
pub mod script_host;
pub mod settings;
pub mod translation;
pub mod ui_skin;

pub use library::{GameLibrary, GameLibraryEntry, LibraryDiscEntry, LibraryScanReport};
pub use patches::{
    default_patches_root_dir, inspect_community_patch, install_community_patch_for_game,
    install_community_patch_standalone, is_supported_patch_drop_path, load_patch_credit_docs,
    match_patch_to_library, remove_installed_patch_files, DiscoveredBinaryPatch, DiscoveredUmdFile,
    InspectedCommunityPatch, InstalledLanguagePatch, MatchConfidence, PatchAttribution,
    PatchContainerKind, PatchCreditDoc, PatchInstallOutcome, PatchInstallProgress,
    PatchMatchResult, PatchPayloadKind,
};

pub use assets::{
    decode_gim_or_bundle, infer_live2d_textures_for_model, mp_bundle_name_for_model_id,
    DecodedTextureMap, Gen3PhyreModelBundle, Gen3PhyreMotionBundle, Gen3PhyrePart,
    Gen3PhyrePartRole, MpBundleIndex, MpV1RigIndex, ResolvedAudioHeader, ResolvedAudioTrack,
    ResolvedGimAsset, SceneAssetResolver, UiSfxKind,
};
pub use audit::{
    classify_confidence, classify_fix_verification_status, compute_bug_key,
    compute_frame_diff_bug_key, compute_relative_path, compute_relative_prefix,
    discover_game_sources, extract_bug_key_from_issue_body, filter_findings_by_decisions,
    filter_report_by_decisions, finding_supports_screenshot, format_batch_markdown,
    format_finding_issue_body, format_finding_issue_body_with_image, format_fix_queue_markdown,
    infer_disc_id_from_filename, load_human_flags_from_dir, load_verification_targets,
    normalize_finding_signature, plan_issue_sync, render_review_dashboard_html,
    render_review_dashboard_with_verify_fix_html, render_verify_fix_dashboard_html,
    replay_target_state, run_game_audit, run_game_audit_from_path, run_game_audit_player,
    sanitize_for_issue, screenshot_filename, verify_fix_target, AuditBatchReport, AuditConfig,
    AuditSeverity, BugFinding, DiscoveredGameSources, ExistingIssue, FindingConfidence,
    FindingLocation, FixVerificationArtifacts, FixVerificationConfig, FixVerificationRecord,
    FixVerificationStatus, FixVerificationTarget, FrameDiffBatchReport, FrameDiffEntry,
    GameAuditReport, IssueSyncDecision, IssueSyncOptions, LoadedHumanFlag, PlannedIssueAction,
    ReviewDashboardInput, ReviewStatus, RgbaFrameCapturer, TriageDecision, TriageDecisionSet,
    VerifyFixBatchReport, BUG_KEY_MARKER_PREFIX, BUG_KEY_MARKER_SUFFIX,
};
pub use diagnostics::{
    DiagnosticCategory, DiagnosticConfig, DiagnosticCounters, DiagnosticEvent, DiagnosticReport,
    DiagnosticSeverity, DiagnosticSink, RuntimeDiagnostics, VmBranch, VmTraceEntry, VmVarWrite,
};
pub use fingerprint::{
    generate_fingerprint, EngineError, FirstDatEntrySummary, FirstDatSummary, GameFingerprint,
    Result, SeekmapSummary,
};
pub use flowchart::{
    parse_haganai_flowmap_dat, FlowchartEdge, FlowchartGraph, FlowchartNode, FlowchartNodeKind,
    HaganaiFlowmap, HaganaiFlowmapNode,
};
pub use gallery::{
    parse_haganai_album_list, parse_oreimo_album_list, parse_toradora_album_list, CgGalleryGroup,
    GalleryCatalog, MovieEntry, MusicTrackEntry, ToradoraCardEntry, ToradoraClockVoice,
    ToradoraExtrasIndex, ToradoraVoiceEntry,
};
pub use gen3_catalog::{
    load_gen3_ending_script, load_gen3_free_photo_catalog, load_gen3_sns_catalog,
    Gen3AccessoryCatalogEntry, Gen3CostumeCatalogEntry, Gen3FreePhotoCatalog, Gen3SnsCatalog,
    Gen3SnsRouteCatalog, Gen3StageCatalogEntry,
};
pub use player::{
    attach_ppsspp_reference_to_bundle, attach_reference_to_bundle,
    compose_side_by_side_comparison_png, compose_side_by_side_comparison_png_labeled,
    compute_human_flag_bug_key, default_human_flags_dir, delete_human_flag_bundle,
    dispatch_audio_cues, format_human_flag_issue_body, format_human_flag_issue_title,
    list_human_flag_bundles, normalize_reference_emulator_label, reference_emulator_header_label,
    update_human_flag_bundle, write_human_flag_bundle, write_human_flag_bundle_with_reference,
    AudioOutputBackend, GalleryTab, HumanBugFlag, HumanFlagBundleRecord, HumanFlagCategory,
    HumanFlagSeverity, NullAudioBackend, PendingConfirmAction, PlayerAction, PlayerOverlayMode,
    TitleMenuItem, ToradoraExtraTab, VnPlayerCore, SAVE_SLOT_COUNT, SAVE_TOTAL_ROWS,
};
pub use portrait::{
    ComposedPortraitSprite, ExpressionFrameLayers, Live2dPortraitActor, MotionPortraitActor,
    MpTopicSlot, PortraitRenderPart, SavedLive2dPortraitState, SavedMotionPortraitState,
    SavedPortraitState, SpriteSheetLayout, StaticSpritePortrait,
};
pub use profile::{
    canonical_series_save_id, lookup_known_game, KnownGame, PortraitActor, KNOWN_GAMES,
    PSP_VIRTUAL_HEIGHT, PSP_VIRTUAL_WIDTH,
};
pub use save::{
    build_dialogue_preview, build_dialogue_preview_clean, format_play_time, format_saved_timestamp,
    AnohanaSubsystemState, BacklogEntry, HaganaiAaaBubbleState, HaganaiAaaSlotBinding,
    HaganaiKeywordRecord, HaganaiSubsystemState, HennekoSubsystemState, InventoryItem,
    OokamiSubsystemState, OreimoDocumentKind, OreimoDocumentPopup, SaveManager, SaveSlotInfo,
    SaveSnapshot, SavedGen3ActorState, SavedGen3ChatPanelState, SavedGen3State, SavedLayerState,
    SavedToradoraActiveScene, SavedToradoraMapEffect, SavedToradoraMapState, Sos2State, SosState,
    SystemSave, ToaruSubsystemState, TownMapPin, SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH,
};
pub use save_interop::{
    backup_directory_to, backup_series_save_dir, copy_dir_recursive, detect_ppsspp_memstick_dirs,
    detect_rpcs3_data_dirs, detect_vita3k_fs_roots, export_save_bundle, import_native_save_dir,
    import_native_save_dir_with_registry, import_save_bundle, inspect_native_save_dir,
    inspect_native_save_dir_with_encrypt_hint, inspect_save_bundle, is_native_save_dir,
    is_save_bundle_path, list_local_series_saves, list_vaulted_native_saves, merge_system_saves,
    ppsspp_savedata_dir, push_native_save_to_emulator, read_ppsspp_encrypt_save_flag,
    rpcs3_savedata_roots, sanitize_path_component, scan_emulator_saves, sha256_hex,
    summarize_series_saves, vita3k_savedata_roots, ConversionFidelity, NativeAdapterImport,
    NativeEncryptionStatus, NativeImportOptions, NativeImportResult, NativePayloadFile,
    NativePushResult, NativeSaveAdapter, NativeSaveAdapterRegistry, NativeSaveEntry,
    NativeSavePlatform, NativeVaultEntry, SaveBundleExportOptions, SaveBundleExportResult,
    SaveBundleFileEntry, SaveBundleImportOptions, SaveBundleImportResult, SaveBundleManifest,
    SaveImportMode, SeriesSaveSummary, SAVE_BUNDLE_EXTENSION, SAVE_BUNDLE_FORMAT_VERSION,
};
pub use scene::{
    character_key_for_mp_bundle, count_visible_chars, decode_fade_rgb, gen3_face_expr_alias,
    gen3_motion_name_alias, gen3_stage_bundle_for_name, haganai_speaker_name, toaru_speaker_name,
    AaaChoicePresentation, ActiveTownMapScene, AssetResolutionStats, AudioCue, CameraState,
    ChoiceItemView, ChoicePresentation, ColorGradingState, DialoguePresentation,
    EvaluatedGen3ActorRig, Gen3ActorState, Gen3ChatPanelState, Gen3SubsystemState,
    HaganaiKeywordToast, Live2dHitResult, MapSelectPlaceView, MapSelectPresentation, MovieHandoff,
    MpTopicPresentation, OisChoiceItemView, OisChoicePresentation, RuntimeBlock, SceneHost,
    SceneRuntime, SceneState, SceneTransitionState, ScreenOverlayState, TopicMenuDispatch,
    ToradoraMapAction, ToradoraMapSelectMeta, ToradoraTownMapState, TsukkomiPresentation,
    VisualLayerState,
};
pub use script_host::{
    load_disc_text_tables, ookami_speaker_name, parse_tsuisou_charaname_csv,
    parse_tsuisou_hintmail_csv, parse_tsuisou_itemlist_csv, parse_tsuisou_pamphlet_csv,
    parse_tsuisou_stamp_csv, resolve_disc_scripts, DiscTextTables, ResolvedScriptEntry,
    SmokeRunReport, TsuisouHintMail, TsuisouPhaseSlot, TsuisouPhaseTable, TsuisouStampEntry,
    VfsScriptHost,
};
pub use settings::UserSettings;
pub use translation::{
    apply_translation_overrides, extract_translation_template, resolve_translation_dir,
    resolve_translation_override_file, validate_inline_tags, verify_script_translation,
    ScriptTranslationCheck, ScriptTranslationFile, ScriptTranslationOverrides, TranslationEntry,
    TranslationEntryKind,
};
pub use ui_skin::{ResolvedUiSkin, UiSkinResolver};
