use std::sync::Arc;

use ogw_gfx::{decode_gim, decode_psp_tex, DecodedGim, GimPixelFormat, UiSkinSet};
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
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "ADV_00.PSP") {
                    window_luma = Some(image_luma(&img));
                    skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
                }
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "OPTION_BG_00.PSP") {
                    menu_luma = Some(image_luma(&img));
                    skin.settings_bg = Some(builder.slice_fullscreen_480x272("settings_bg", img));
                }
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "SAVE_00.PSP") {
                    let bg = builder.slice_fullscreen_480x272("save_bg", img);
                    skin.load_bg = Some(bg.clone());
                    skin.save_bg = Some(bg);
                }
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "OMAKE_00.PSP") {
                    skin.gallery_bg = Some(builder.slice_fullscreen_480x272("gallery_bg", img));
                }
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "MUSIC_00.PSP") {
                    skin.gallery_music_bg =
                        Some(builder.slice_fullscreen_480x272("gallery_music_bg", img));
                }
                if let Some(img) = load_cpk_psp_tex(&cpk_bytes, &cpk, "CG_00.PSP") {
                    skin.gallery_cg_bg =
                        Some(builder.slice_fullscreen_480x272("gallery_cg_bg", img));
                }
            }
        }
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.65),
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
                if let Some(img) = load_cpk_tar_gim(
                    &cpk_bytes,
                    &cpk,
                    "COMMON_RESOURCE.TAR",
                    "common_message.gim",
                ) {
                    window_luma = Some(image_luma(&img));
                    skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
                }
                if let Some(img) =
                    load_cpk_tar_gim(&cpk_bytes, &cpk, "COMMON_RESOURCE.TAR", "common_select.gim")
                {
                    skin.choice_selected = Some(builder.slice_trimmed("choice_selected", img, 16));
                }
                if let Some(img) = load_cpk_tar_gim(
                    &cpk_bytes,
                    &cpk,
                    "PAUSE_MENU_RESOURCE.TAR",
                    "backlog_parts.gim",
                ) {
                    skin.backlog_row_frame =
                        Some(builder.slice_trimmed("backlog_row_frame", img, 16));
                }
                if let Some(img) =
                    load_cpk_tar_gim(&cpk_bytes, &cpk, "RSROOT.TAR", "common_dialog.gim")
                {
                    if img.width >= 96 && img.height >= 48 {
                        skin.confirm_dialog_bg =
                            Some(builder.slice_trimmed("confirm_dialog_bg", img, 16));
                    }
                }
                if let Some(img) =
                    load_cpk_tar_gim(&cpk_bytes, &cpk, "ALBUM_RESOURCE.TAR", "album_parts.gim")
                {
                    skin.gallery_thumb_frame =
                        Some(builder.slice_trimmed("gallery_thumb_frame", img, 16));
                }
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
