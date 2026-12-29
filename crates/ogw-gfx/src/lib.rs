pub mod bitmap_font;
pub mod bustup;
pub mod compositor;
pub mod frame_qa;
pub mod gim;
pub mod hub_ui;
pub mod image_io;
pub mod phyre_anim;
mod phyre_common;
pub mod phyre_mesh;
pub mod phyre_tex;
pub mod pkg;
pub mod psp_tex;
pub mod sup;
pub mod text;
pub mod tga;
pub mod ui_skin;
pub mod ui_upscale;
pub mod vn_ui;

pub use bitmap_font::{
    build_synthetic_pgf_header, build_synthetic_toaru_font, FontGfAtlasSet, PgfFontHeader,
    ToaruBitmapFont, PGF_MAGIC,
};
pub use bustup::{build_synthetic_bustup_bundle, BustUpBundle, BustUpRect};
pub use compositor::{
    srgb_to_linear, srgb_to_linear_rgba, AlphaMode, BlendMode, CameraTransform, ColorFilterKind,
    DrawCommand, Mesh3dCommand, MeshCommand, MeshTransform, PostEffectState, PostEffectUniforms,
    QuadCommand, SceneCompositor, SceneUpscaleFilter, TextureRef, TransitionKind, ViewportRect,
    VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
pub use frame_qa::{
    analyze_rendered_frame, compose_before_after_strip_rgba, compose_contact_sheet_rgba,
    diff_rgba_frames, lint_ui_layout, render_diff_overlay_rgba, render_side_by_side_diff_rgba,
    ContactSheetTile, FrameDiffMetrics, FrameDiffOptions, FrameQaContext, VisualQaFlag,
    VisualQaKind, VisualQaSeverity, CONTACT_SHEET_BORDER_PX, CONTACT_SHEET_GUTTER_PX,
    CONTACT_SHEET_HEADER_PX, CONTACT_SHEET_PADDING_PX,
};
pub use gim::{decode_gim, DecodedGim, GfxError, GimPixelFormat, Result, GIM_MAGIC};
pub use hub_ui::{
    push_cg_fullscreen_ui, push_cg_fullscreen_ui_styled, push_cg_gallery_grid_ui,
    push_cg_gallery_grid_ui_styled, push_confirm_dialog_ui, push_confirm_dialog_ui_styled,
    push_flowchart_overlay_ui, push_flowchart_overlay_ui_styled, push_gallery_header_overlay_ui,
    push_gallery_header_overlay_ui_styled, push_gallery_header_ui, push_gallery_header_ui_styled,
    push_gen3_free_photo_ui, push_gen3_free_photo_ui_styled, push_gen3_sns_browser_ui,
    push_gen3_sns_browser_ui_styled, push_load_slot_overlay_ui, push_movie_theater_ui,
    push_movie_theater_ui_styled, push_music_gallery_ui, push_music_gallery_ui_styled,
    push_save_load_slot_overlay_styled, push_save_load_slot_overlay_ui,
    push_save_load_slot_overlay_v2, push_settings_overlay_ui, push_settings_overlay_ui_styled,
    push_title_screen_ui, push_title_screen_ui_styled, push_toradora_clock_hud_ui,
    push_toradora_clock_hud_ui_styled, push_toradora_extras_list_ui,
    push_toradora_extras_list_ui_styled, CgCardView, CgFullscreenView, ConfirmDialogView,
    FlowchartEdgeView, FlowchartNodeView, FlowchartOverlayView, GalleryListItemView,
    Gen3FreePhotoHudView, Gen3SnsBrowserView, Gen3SnsPostCardView, Gen3SnsRouteTabView,
    LoadSlotRowView, MusicDeckView, SaveSlotCardExtras, SettingsRowView, TitleMenuItemView,
    TitleScreenView, ToradoraClockView, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D,
    HIT_ACTION_E, HIT_ACTION_F, HIT_ACTION_G, HIT_ACTION_H, HIT_ACTION_I, HIT_ACTION_J,
    HIT_ACTION_K, HIT_ACTION_L, HIT_ACTION_M, HIT_ACTION_N, HIT_ACTION_O, HIT_ACTION_P,
    HIT_ACTION_Q, HIT_ACTION_R, HIT_BACK, HIT_CONFIRM_CANCEL, HIT_CONFIRM_OK, HIT_DELETE_BASE,
    HIT_SUBTAB_BASE, HIT_TAB_BASE, SETTINGS_SLIDER_W, SETTINGS_SLIDER_X,
};
pub use image_io::{
    decode_image_rgba, decode_png_rgba, downscale_rgba_bilinear, encode_png_rgba, DecodedRgbaImage,
};
pub use phyre_anim::{
    blend_pose_layer, blend_poses, blend_poses_into, build_synthetic_phyre_anim, decode_phyre_anim,
    is_phyre_anim, PhyreAnimChannel, PhyreAnimConstantChannel, PhyreAnimEase, PhyreAnimInterp,
    PhyreAnimSlotIndex, PhyreAnimTarget, PhyreAnimationClip, PhyreAnimationSet, PhyreBoneMask,
    PhyreKeyType, SyntheticAnimClipDesc,
};
pub use phyre_common::{
    decompose_mat4_to_trs, mat4_from_offset_yaw_scale, mat4_from_trs, mat4_identity, mat4_mul,
    mat4_transform_point, mat4_transform_vector, quat_normalize, quat_slerp, quat_to_mat4_row,
    vec3_lerp, Mat4, PhyreTransform,
};
pub use phyre_mesh::{
    build_synthetic_phyre_mesh, compose_phyre_scene_commands, decode_phyre_mesh, is_phyre_mesh,
    phyre_model_matrix, sample_rgba_repeat, PhyreCamera, PhyreCameraParams, PhyreLightingPreset,
    PhyreMaterialBinding, PhyreMesh, PhyreNode, PhyreProjectedVertex, PhyreRenderOptions,
    PhyreScenePart, PhyreSkeleton, PhyreSkinBoneRemap, PhyreSubmesh,
};
pub use phyre_tex::{
    build_synthetic_phyre_texture, decode_phyre_texture, decode_phyre_texture_as_gim,
    decode_phyre_texture_with_header, is_phyre, PhyreTextureHeader,
    CELL_GCM_TEXTURE_A8R8G8B8_LINEAR, CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED,
    CELL_GCM_TEXTURE_COMPRESSED_DXT1, CELL_GCM_TEXTURE_COMPRESSED_DXT45, PHYR_MAGIC,
    PHYR_PLATFORM_GCM,
};
pub use pkg::{PkgAnimStep, PkgSpriteCell, PkgSpriteLayer, PkgSpriteSheet};
pub use psp_tex::{
    build_synthetic_psp_tex, decode_psp_tex, DecodedPspTex, PspTexFormat, PSP_TEX_HEADER_SIZE,
};
pub use sup::{
    build_synthetic_sbd, build_synthetic_sup, SbdStrip, SupAnimFrame, SupAnimPart, SupAnimTrack,
    SupRect, SupSprite, SupSubRect,
};
pub use text::{
    BitmapGlyphProvider, FontStylePreference, GlyphAtlas, JapaneseFont, RasterizedGlyph,
    TextRenderOptions,
};
pub use tga::{
    build_synthetic_grayscale_tga, decode_tga_grayscale, decode_tga_rgba, DecodedGrayscaleImage,
};
pub use ui_skin::{
    compute_opaque_content_bounds, push_nine_slice, push_skinned_panel_box, push_sprite_slice,
    slice_from_pixels, slice_full_texture, NineSliceInsets, SpriteFrameLayout, UiDialogueLayout,
    UiPaletteTokens, UiRenderStyle, UiSkinSet, UiSpriteSlice, UiThemeMode, UiTitleButtonSprites,
};
pub use ui_upscale::{
    CompositeUiUpscaler, LooseHdPackUiUpscaler, PassthroughUiUpscaler, RecompUiUpscaler,
    UiTextureMeta, UiTextureUpscaler, UiUpscaleConfig, UiUpscaleMethod,
};
pub use vn_ui::{
    push_backlog_overlay_interactive, push_backlog_overlay_interactive_styled,
    push_backlog_overlay_ui, push_banner_ui, push_banner_ui_at, push_banner_ui_at_styled,
    push_border_frame, push_choice_menu_ui, push_choice_menu_ui_styled, push_debug_inspector_ui,
    push_dialogue_box_ui, push_dialogue_box_ui_styled, push_dialogue_box_ui_with_options,
    push_mobile_touch_hud_ui, push_mobile_touch_hud_ui_with_inset, push_movie_handoff_ui,
    push_movie_loading_ui, push_mp_topic_menu_ui, push_mp_topic_menu_ui_styled, push_ois_choice_ui,
    push_ois_choice_ui_styled, push_ois_hit_indicator_ui, push_oreimo_document_ui,
    push_oreimo_document_ui_styled, push_panel_box, push_toradora_hud_ui,
    push_toradora_hud_ui_styled, push_toradora_map_select_ui, push_toradora_map_select_ui_styled,
    push_tsukkomi_hud, push_tsukkomi_hud_styled, push_visual_debug_bounds_ui, BacklogEntryView,
    BacklogLineView, ChoiceButtonView, DebugDiagnosticView, DebugInspectorView, DialogueBoxView,
    InventoryItemView, MobileTouchHudView, MpTopicItemView, MpTopicMenuView, MpTopicOptionView,
    OisChoiceButtonView, OreimoDocumentView, ToradoraHudView, ToradoraMapEventView,
    ToradoraMapSelectView, TouchHudButton, TouchHudHitRect, TownMapPinView, TsukkomiHudView,
    UiHitRect, VisualDebugBoundsView, VisualDebugBox,
};
