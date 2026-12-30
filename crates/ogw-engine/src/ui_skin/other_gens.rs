use std::sync::Arc;

use ogw_gfx::{
    decode_gim, decode_psp_tex, DecodedGim, GimPixelFormat, NineSliceInsets, UiDialogueLayout,
    UiSkinSet,
};
use ogw_vfs::{CpkArchive, EngineGeneration, TarArchive};

use crate::scene::SceneHost;

use super::{
    image_luma, load_first_sharing, load_seekmap_by_stem, palette_for_surface_luma, UiSkinBuilder,
};

/// Dynamic native UI skin loaders for the remaining 5 engine generation families:
/// `Gen1_0`, `Gen1_1b`, `Gen2_2`, `CpkAno`, and `CpkSsb`.
///
/// Every profile probes known container assets gracefully, calibrates typography contrast from
/// actual decoded interior luminance, and leaves absent slots as `None` for themed fallback.
pub(crate) fn build(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    match host.generation() {
        EngineGeneration::Gen1_0 => build_gen1_0(host, builder),
        EngineGeneration::Gen1_1b => build_gen1_1b(host, builder),
        EngineGeneration::Gen2_2 => build_gen2_2(host, builder),
        EngineGeneration::CpkAno => build_cpk_ano(host, builder),
        EngineGeneration::CpkSsb => build_cpk_ssb(host, builder),
        _ => UiSkinSet {
            skin_id: format!("fallback_{}", host.disc_id()),
            show_engine_brand_badge: false,
            title_scrim_alpha: 0.25,
            ..Default::default()
        },
    }
}

fn load_loose_gim(host: &mut SceneHost, queries: &[&str]) -> Option<Arc<DecodedGim>> {
    for q in queries {
        if let Some(asset) = host.resolve_loose_gim_asset(q) {
            if let Some(first) = asset.layers.first() {
                return Some(Arc::new(first.clone()));
            }
        }
    }
    None
}

fn build_gen1_0(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma = None;
    let mut skin = UiSkinSet {
        skin_id: format!("gen1_0_{}", host.disc_id()),
        title_scrim_alpha: 0.25,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_loose_gim(
        host,
        &[
            "data/system/msg_win",
            "data/system/window",
            "data/system/sg_window",
            "data/system/meswin",
        ],
    ) {
        window_luma = Some(image_luma(&img));
        skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
    }
    if let Some(img) = load_loose_gim(
        host,
        &[
            "data/system/select_on",
            "data/system/sel_on",
            "data/system/select",
        ],
    ) {
        skin.choice_selected = Some(builder.slice_trimmed("choice_selected", img, 16));
    }
    if let Some(img) = load_loose_gim(host, &["data/system/select_off", "data/system/sel_off"]) {
        skin.choice_normal = Some(builder.slice_trimmed("choice_normal", img, 16));
    }
    if let Some(img) = load_loose_gim(host, &["data/system/dialog", "data/system/confirm"]) {
        if img.width >= 96 && img.height >= 48 {
            skin.confirm_dialog_bg = Some(builder.slice_trimmed("confirm_dialog_bg", img, 16));
        }
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.20),
        None,
        [0.92, 0.72, 0.24],
        [0.36, 0.72, 0.94],
    );
    skin
}

fn build_gen1_1b(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma = None;
    let mut skin = UiSkinSet {
        skin_id: format!("gen1_1b_{}", host.disc_id()),
        title_scrim_alpha: 0.26,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_first_sharing(host, "sg_window")
        .or_else(|| load_seekmap_by_stem(host, &["image_main", "image_sharing"], "sg_window"))
    {
        window_luma = Some(image_luma(&img));
        skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
    }
    if let Some(img) = load_first_sharing(host, "sg_megwin") {
        // Only treat `sg_megwin` as a panel if sufficiently tall to avoid stretching a thin strip.
        if img.height >= 64 {
            skin.confirm_dialog_bg = Some(builder.slice_trimmed("confirm_dialog_bg", img, 16));
        }
    }
    if let Some(img) = load_first_sharing(host, "sg_select")
        .or_else(|| load_seekmap_by_stem(host, &["image_main", "image_sharing"], "sg_select"))
    {
        skin.choice_selected = Some(builder.slice_trimmed("choice_selected", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["title.dat", "image_title"], "tt_bg") {
        if img.width >= 320 && img.height >= 180 {
            skin.gallery_bg = Some(builder.slice_fullscreen_480x272("gallery_bg", img));
        }
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.22),
        None,
        [0.86, 0.28, 0.30],
        [0.92, 0.72, 0.32],
    );
    skin
}

fn build_gen2_2(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma = None;
    let mut menu_luma = None;
    let mut skin = UiSkinSet {
        skin_id: format!("gen2_2_{}", host.disc_id()),
        title_scrim_alpha: 0.16,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_seekmap_by_stem(host, &["main_image", "system_image"], "sg_window")
        .or_else(|| load_first_sharing(host, "sg_window"))
    {
        window_luma = Some(image_luma(&img));
        skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["main_image", "system_image"], "sg_wait") {
        skin.dialogue_wait_cursor = Some(builder.slice_trimmed("dialogue_wait_cursor", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["log_board"], "bg_bg") {
        menu_luma = Some(image_luma(&img));
        skin.backlog_bg = Some(builder.slice_fullscreen_480x272("backlog_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["option_data"], "op_bg") {
        menu_luma = menu_luma.or_else(|| Some(image_luma(&img)));
        skin.settings_bg = Some(builder.slice_fullscreen_480x272("settings_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["omake", "title_image"], "om_bg") {
        menu_luma = menu_luma.or_else(|| Some(image_luma(&img)));
        skin.gallery_bg = Some(builder.slice_fullscreen_480x272("gallery_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["main_image", "system_image"], "sg_3sentaku_on")
    {
        skin.choice_selected = Some(builder.slice_trimmed("choice_selected", img, 16));
    }
    if let Some(img) =
        load_seekmap_by_stem(host, &["main_image", "system_image"], "sg_3sentaku_off")
    {
        skin.choice_normal = Some(builder.slice_trimmed("choice_normal", img, 16));
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.55),
        menu_luma,
        [0.92, 0.56, 0.24],
        [0.38, 0.74, 0.94],
    );
    skin
}

fn load_cpk_psp_tex(cpk_bytes: &[u8], cpk: &CpkArchive, name: &str) -> Option<Arc<DecodedGim>> {
    let entry = cpk.find(name)?;
    let raw = cpk.read_entry_decompressed(cpk_bytes, entry).ok()?;
    let gim = if entry.file_name.to_ascii_lowercase().ends_with(".psp") {
        let tex = decode_psp_tex(&raw).ok()?;
        DecodedGim {
            width: tex.width,
            height: tex.height,
            rgba: tex.rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: true,
            file_info: Some(entry.file_name.clone()),
        }
    } else {
        decode_gim(&raw).ok()?
    };
    Some(Arc::new(gim))
}

/// Dialogue window panel sub-rectangle inside *Anohana*'s `512×512` `ADV_00.PSP` UI atlas.
pub(super) const ANO_ADV_WINDOW_RECT: [u32; 4] = [224, 240, 192, 144];

/// Native UI textures loaded from *Anohana*'s `GRAPH.CPK`.
pub(super) struct CpkAnoUiAssets {
    pub(super) adv_00: Option<Arc<DecodedGim>>,
    pub(super) option_bg_00: Option<Arc<DecodedGim>>,
}

/// Applies calibrated UI atlas slicing and luminance sampling for `CpkAno` (*Anohana*).
///
/// `ADV_00.PSP` (`512×512`) is a packed sprite atlas (pause menu labels, swatches, badges,
/// notepad, and the dark translucent dialogue panel at `[224, 240, 192, 144]`). Slicing with
/// half-texel inset prevents bleed from the white notepad pixels directly above (`y=239`), and
/// sampling luma inside the panel interior selects high-contrast light ink with dark shadow.
///
/// `SAVE_00.PSP`, `OMAKE_00.PSP`, `MUSIC_00.PSP`, and `CG_00.PSP` are packed sprite/text
/// atlases rather than fullscreen backgrounds, so those slots are left `None`.
pub(super) fn apply_cpk_ano_ui_assets(
    skin: &mut UiSkinSet,
    builder: &mut UiSkinBuilder<'_>,
    assets: CpkAnoUiAssets,
) -> (Option<f32>, Option<f32>) {
    let mut window_luma = None;
    let mut menu_luma = None;

    if let Some(img) = assets.adv_00 {
        let [x, y, w, h] = ANO_ADV_WINDOW_RECT;
        if img.width >= x + w && img.height >= y + h {
            window_luma = Some(super::sample_interior_luma(&img, ANO_ADV_WINDOW_RECT));
            skin.dialogue_window = Some(
                builder
                    .slice_atlas_px("adv_00", img, ANO_ADV_WINDOW_RECT)
                    .with_nine_slice(NineSliceInsets {
                        left: 12.0,
                        top: 12.0,
                        right: 0.0,
                        bottom: 12.0,
                    }),
            );
        }
    }
    if let Some(img) = assets.option_bg_00 {
        menu_luma = Some(image_luma(&img));
        skin.settings_bg = Some(builder.slice_fullscreen_480x272("settings_bg", img));
    }

    skin.load_bg = None;
    skin.save_bg = None;
    skin.gallery_bg = None;
    skin.gallery_music_bg = None;
    skin.gallery_cg_bg = None;

    (window_luma, menu_luma)
}

fn build_cpk_ano(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma = None;
    let mut menu_luma = None;
    let mut skin = UiSkinSet {
        skin_id: format!("cpk_ano_{}", host.disc_id()),
        title_scrim_alpha: 0.18,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    const GRAPH_CPK: &str = "PSP_GAME/USRDIR/GRAPH.CPK";
    if host.vfs().umd().exists(GRAPH_CPK) {
        if let Ok(cpk_bytes) = host.vfs_mut().umd_mut().read_file(GRAPH_CPK) {
            if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                let assets = CpkAnoUiAssets {
                    adv_00: load_cpk_psp_tex(&cpk_bytes, &cpk, "ADV_00.PSP"),
                    option_bg_00: load_cpk_psp_tex(&cpk_bytes, &cpk, "OPTION_BG_00.PSP"),
                };
                (window_luma, menu_luma) = apply_cpk_ano_ui_assets(&mut skin, builder, assets);
            }
        }
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.10),
        menu_luma,
        [0.34, 0.72, 0.94],
        [0.94, 0.76, 0.36],
    );
    skin
}

fn load_cpk_tar_gim(
    cpk_bytes: &[u8],
    cpk: &CpkArchive,
    tar_name: &str,
    gim_name: &str,
) -> Option<Arc<DecodedGim>> {
    let tar_entry = cpk.find(tar_name)?;
    let tar_bytes = cpk.read_entry_decompressed(cpk_bytes, tar_entry).ok()?;
    let tar = TarArchive::parse(&tar_bytes).ok()?;
    let gim_bytes = tar.read_entry(gim_name).ok()?;
    decode_gim(gim_bytes).ok().map(Arc::new)
}

/// Native UI textures loaded from *Toaru Ensemble*'s `DATA.cpk/COMMON_RESOURCE.TAR`.
pub(super) struct CpkSsbUiAssets {
    pub(super) common_message: Option<Arc<DecodedGim>>,
    pub(super) common_select: Option<Arc<DecodedGim>>,
}

/// Applies calibrated sub-rectangle slices and layout metrics for `CpkSsb` (*Toaru Ensemble*).
///
/// Verified against `NPJH-50700` `DATA.cpk`:
/// - `COMMON_RESOURCE.TAR/common_message.gim` (`512×256` atlas):
///   - blue dialogue frame + integrated nameplate tab: `[0, 0, 478, 106]`
///   - orange notice/alt frame + tab: `[0, 112, 478, 106]`
///   - blue `SKIP` pill: `[3, 224, 61, 17]`, blue `AUTO` pill: `[131, 224, 61, 17]`
/// - `COMMON_RESOURCE.TAR/common_select.gim` (`512×64` atlas):
///   - blue selected choice bar: `[0, 0, 291, 26]`
///   - orange choice bar: `[0, 31, 291, 26]`
///
/// `backlog_parts.gim` (vertical border strip), `common_dialog.gim` (edge bar + button text),
/// and `album_parts.gim` (cityscape + header/icons atlas) are intentionally omitted so those
/// panels fall back to clean palette-calibrated surfaces instead of stretched atlas strips.
pub(super) fn apply_cpk_ssb_ui_assets(
    skin: &mut UiSkinSet,
    builder: &mut UiSkinBuilder<'_>,
    assets: CpkSsbUiAssets,
) -> Option<f32> {
    skin.dialogue_layout = UiDialogueLayout {
        box_rect: [1.0, 166.0, 478.0, 106.0],
        nameplate_integrated: true,
        nameplate_rect: [6.0, 166.0, 140.0, 19.0],
        text_padding: [18.0, 29.0, 30.0, 10.0],
        wait_cursor_pos: [452.0, 248.0],
        wait_cursor_size: [12.0, 12.0],
        status_row_pos: [466.0, 168.0],
        window_face_rect: [10.0, 188.0, 68.0, 68.0],
    };

    let mut window_luma = None;
    if let Some(img) = assets.common_message {
        window_luma = Some(super::sample_interior_luma(&img, [20, 30, 400, 60]));
        if img.width >= 478 && img.height >= 241 {
            skin.dialogue_window =
                Some(builder.slice_atlas_px("common_message", img.clone(), [0, 0, 478, 106]));
            skin.dialogue_window_notice =
                Some(builder.slice_atlas_px("common_message", img.clone(), [0, 112, 478, 106]));
            skin.status_skip =
                Some(builder.slice_atlas_px("common_message", img.clone(), [3, 224, 61, 17]));
            skin.status_auto =
                Some(builder.slice_atlas_px("common_message", img, [131, 224, 61, 17]));
        }
    }

    if let Some(img) = assets.common_select {
        if img.width >= 291 && img.height >= 57 {
            let bar_insets = NineSliceInsets {
                left: 22.0,
                top: 4.0,
                right: 12.0,
                bottom: 4.0,
            };
            skin.choice_selected = Some(
                builder
                    .slice_atlas_px("common_select", img.clone(), [0, 0, 291, 26])
                    .with_nine_slice(bar_insets),
            );
            skin.choice_normal = Some(
                builder
                    .slice_atlas_px("common_select", img, [0, 31, 291, 26])
                    .with_nine_slice(bar_insets),
            );
        }
    }

    skin.backlog_row_frame = None;
    skin.confirm_dialog_bg = None;
    skin.gallery_thumb_frame = None;
    window_luma
}

fn build_cpk_ssb(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma = None;
    let mut skin = UiSkinSet {
        skin_id: format!("cpk_ssb_{}", host.disc_id()),
        title_scrim_alpha: 0.22,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    const DATA_CPK: &str = "PSP_GAME/USRDIR/DATA.cpk";
    if host.vfs().umd().exists(DATA_CPK) {
        if let Ok(cpk_bytes) = host.vfs_mut().umd_mut().read_file(DATA_CPK) {
            if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                let assets = CpkSsbUiAssets {
                    common_message: load_cpk_tar_gim(
                        &cpk_bytes,
                        &cpk,
                        "COMMON_RESOURCE.TAR",
                        "common_message.gim",
                    ),
                    common_select: load_cpk_tar_gim(
                        &cpk_bytes,
                        &cpk,
                        "COMMON_RESOURCE.TAR",
                        "common_select.gim",
                    ),
                };
                window_luma = apply_cpk_ssb_ui_assets(&mut skin, builder, assets);
            }
        }
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.24),
        None,
        [0.24, 0.72, 0.96],
        [0.98, 0.62, 0.22],
    );
    skin
}
