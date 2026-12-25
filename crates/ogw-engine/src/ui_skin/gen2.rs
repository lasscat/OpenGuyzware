use ogw_gfx::{
    NineSliceInsets, SpriteFrameLayout, UiDialogueLayout, UiSkinSet, UiTitleButtonSprites,
};

use crate::scene::SceneHost;

use super::{
    image_luma, load_first_sharing, load_seekmap_by_stem, palette_for_surface_luma, UiSkinBuilder,
};

/// `TitleMenuItem::ALL` ordinal indices from `player::TitleMenuItem`.
const TITLE_NEW_GAME: usize = 0;
const TITLE_CONTINUE: usize = 1;
const TITLE_GALLERY: usize = 4;
const TITLE_SETTINGS: usize = 5;

/// Builds the native UI skin for Gen 2.0 / 2.0b / 2.0c / 2.1 titles
/// (*Oreimo 1*, *Haruhi Tsuisou*, *Haganai Portable*, *Oreimo Tsuzuku*).
///
/// Empirically verified against `NPJH-50568` (*Oreimo Tsuzuku* Disc 1):
/// - `image_main/sg_window` (`512×88`, opaque `[0, 1, 480, 87]`): lime-green gradient with white
///   corner stars and an integrated top-left nameplate tab.
/// - `image_main/sg_wait` (`32×66`, opaque `[0, 0, 22, 66]`): 3-frame vertical spinning gold star.
/// - `image_main/sg_auto_skip` (`128×56`, opaque `[0, 0, 108, 54]`): 3 ribbon rows
///   (`skip mode`, `auto mode`, `skip & auto`).
/// - `image_main/sg_3sentaku_{on,off}` (`512×32`, opaque `[2, 1, 356, 30]`): rounded lime pill bars.
/// - `image_main/sg_6sentaku_on` (`256×24`, `[0, 0, 157, 24]`) & `sg_6sentaku_off` (`[0, 0, 84, 18]`).
/// - `image_main/os_icon` (`64×240`, 6 stacked icons) & `os_focus` (`64×128`, 2 stacked glow orbs).
/// - `image_title/sg_title_select` (`512×376`): brush-stroke menu sprites mapped to
///   `Continue (1)`, `NewGame (0)`, `Gallery (4)`, and `Settings (5)`.
/// - Full-screen `480×272` canvases cropped from `512×272`: `{sv,ld,bg,op,fl,om,al,mu}_bg`.
///
/// Intentionally omits `sg_warn` (exclamation icon), `sg_cursor` (`512×1` line), and `op_select`
/// (`20×20` scalloped dot) from panel/frame slots to prevent distorted graphics.
pub(crate) fn build(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let mut window_luma: Option<f32> = None;
    let mut menu_bg_luma: Option<f32> = None;

    let dialogue_layout = UiDialogueLayout {
        // Maps `sg_window` (`480×87`) 1:1 along the bottom of virtual `480×272`.
        box_rect: [0.0, 185.0, 480.0, 87.0],
        nameplate_integrated: true,
        nameplate_rect: [10.0, 188.0, 82.0, 16.0],
        text_padding: [28.0, 24.0, 32.0, 10.0],
        wait_cursor_pos: [436.0, 248.0],
        wait_cursor_size: [14.0, 14.0],
        status_row_pos: [472.0, 207.0],
        window_face_rect: [14.0, 198.0, 68.0, 68.0],
    };

    let mut skin = UiSkinSet {
        skin_id: format!("gen2_{}", host.disc_id()),
        dialogue_layout,
        title_scrim_alpha: 0.12,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_window") {
        window_luma = Some(image_luma(&img));
        skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_wait") {
        let frames = if img.height >= 48 && img.height > img.width {
            SpriteFrameLayout::VerticalStrip { frames: 3 }
        } else {
            SpriteFrameLayout::Single
        };
        skin.dialogue_wait_cursor = Some(
            builder
                .slice_trimmed("dialogue_wait_cursor", img, 16)
                .with_frames(frames),
        );
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_auto_skip") {
        if img.width >= 108 && img.height >= 54 {
            skin.status_skip =
                Some(builder.slice_atlas_px("status_ribbons", img.clone(), [0, 0, 108, 17]));
            skin.status_auto =
                Some(builder.slice_atlas_px("status_ribbons", img.clone(), [0, 18, 108, 17]));
            skin.status_auto_skip =
                Some(builder.slice_atlas_px("status_ribbons", img, [0, 36, 108, 18]));
        }
    }

    let pill_insets = NineSliceInsets {
        left: 14.0,
        top: 6.0,
        right: 14.0,
        bottom: 6.0,
    };

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_3sentaku_on") {
        let slice = builder
            .slice_trimmed("choice_selected", img, 16)
            .with_nine_slice(pill_insets);
        skin.settings_row_selected = Some(slice.clone());
        skin.title_button_frame_selected = Some(slice.clone());
        skin.choice_selected = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_3sentaku_off") {
        let slice = builder
            .slice_trimmed("choice_normal", img, 16)
            .with_nine_slice(pill_insets);
        skin.title_button_frame_normal = Some(slice.clone());
        skin.choice_normal = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_6sentaku_on") {
        skin.choice_compact_selected =
            Some(builder.slice_trimmed("choice_compact_selected", img, 16));
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_6sentaku_off") {
        skin.choice_compact_normal = Some(builder.slice_trimmed("choice_compact_normal", img, 16));
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "os_icon") {
        let frames = if img.height >= 180 {
            SpriteFrameLayout::VerticalStrip { frames: 6 }
        } else {
            SpriteFrameLayout::Single
        };
        let slice = if img.width >= 40 && img.height >= 240 {
            builder
                .slice_atlas_px("ois_icons", img, [0, 0, 40, 240])
                .with_frames(frames)
        } else {
            builder
                .slice_trimmed("ois_icons", img, 16)
                .with_frames(frames)
        };
        skin.ois_icons = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "os_focus") {
        let slice = if img.width >= 64 && img.height >= 128 {
            builder
                .slice_atlas_px("ois_focus", img, [0, 0, 64, 128])
                .with_frames(SpriteFrameLayout::VerticalStrip { frames: 2 })
        } else {
            builder.slice_trimmed("ois_focus", img, 16)
        };
        skin.ois_focus = Some(slice);
    }

    // Full-screen `480×272` native hub backdrops (cropped from PSP `512×272`).
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sv_bg") {
        skin.save_bg = Some(builder.slice_fullscreen_480x272("save_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "ld_bg") {
        skin.load_bg = Some(builder.slice_fullscreen_480x272("load_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "bg_bg") {
        menu_bg_luma = menu_bg_luma.or_else(|| Some(image_luma(&img)));
        skin.backlog_bg = Some(builder.slice_fullscreen_480x272("backlog_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "op_bg") {
        menu_bg_luma = menu_bg_luma.or_else(|| Some(image_luma(&img)));
        skin.settings_bg = Some(builder.slice_fullscreen_480x272("settings_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "fl_bg") {
        menu_bg_luma = menu_bg_luma.or_else(|| Some(image_luma(&img)));
        skin.flowchart_bg = Some(builder.slice_fullscreen_480x272("flowchart_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "om_bg") {
        menu_bg_luma = menu_bg_luma.or_else(|| Some(image_luma(&img)));
        skin.gallery_bg = Some(builder.slice_fullscreen_480x272("gallery_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "al_bg") {
        skin.gallery_cg_bg = Some(builder.slice_fullscreen_480x272("gallery_cg_bg", img));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "mu_bg") {
        skin.gallery_music_bg = Some(builder.slice_fullscreen_480x272("gallery_music_bg", img));
    }

    // Widgets & icons.
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "bl_voiceon") {
        skin.backlog_voice_on = Some(builder.slice_trimmed("backlog_voice_on", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "bl_voiceoff") {
        skin.backlog_voice_off = Some(builder.slice_trimmed("backlog_voice_off", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_slider") {
        skin.settings_slider_knob = Some(builder.slice_trimmed("settings_slider_knob", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_scroll_line") {
        skin.scrollbar_track = Some(builder.slice_trimmed("scrollbar_track", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "al_thumbg") {
        skin.gallery_thumb_frame = Some(builder.slice_trimmed("gallery_thumb_frame", img, 16));
    }
    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "al_thumcursor") {
        skin.gallery_thumb_cursor = Some(builder.slice_trimmed("gallery_thumb_cursor", img, 16));
    }
    if let Some(img) = load_first_sharing(host, "bd_scursor") {
        skin.cursor_sprite = Some(builder.slice_trimmed("cursor_sprite", img, 16));
    }

    // Title screen brush-stroke button atlas (`sg_title_select`, `512×376`).
    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "sg_title_select") {
        if img.width >= 457 && img.height >= 357 {
            let mut push_btn =
                |idx: usize, norm: [u32; 4], sel: [u32; 4], dis: Option<[u32; 4]>| {
                    skin.title_buttons.push((
                        idx,
                        UiTitleButtonSprites {
                            normal: builder.slice_atlas_px("title_select", img.clone(), norm),
                            selected: builder.slice_atlas_px("title_select", img.clone(), sel),
                            disabled: dis
                                .map(|r| builder.slice_atlas_px("title_select", img.clone(), r)),
                        },
                    ));
                };
            // Row 0: Continue (col 0 normal, col 2 green selected, col 3 grey disabled)
            push_btn(
                TITLE_CONTINUE,
                [9, 11, 94, 35],
                [225, 7, 121, 43],
                Some([363, 11, 94, 35]),
            );
            // Row 1: New Game / Initial start
            push_btn(TITLE_NEW_GAME, [11, 72, 91, 35], [225, 67, 120, 45], None);
            // Row 3: Gallery / Omake (Row 2 is PSP Data Install)
            push_btn(TITLE_GALLERY, [6, 185, 77, 50], [225, 185, 120, 51], None);
            // Row 4: Settings / Option (Row 5 is Data Integration)
            push_btn(TITLE_SETTINGS, [12, 255, 90, 38], [225, 250, 120, 45], None);
        }
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_title"], "tt_copyright") {
        skin.title_copyright = Some(builder.slice_trimmed("title_copyright", img, 16));
    }

    skin.palette = palette_for_surface_luma(
        window_luma.unwrap_or(0.68),
        menu_bg_luma,
        [0.42, 0.80, 0.24],
        [0.92, 0.44, 0.56],
    );
    if skin.palette.is_light_surface {
        // High-contrast crisp ink with subtle bright halo over the translucent lime-green dialogue box,
        // and crisp white speaker name with forest-green drop shadow on the saturated green nameplate tab.
        skin.palette.dialogue_text = [0.05, 0.13, 0.06, 1.0];
        skin.palette.dialogue_shadow = Some([1.0, 1.0, 1.0, 0.72]);
        skin.palette.nameplate_text = [1.0, 1.0, 1.0, 1.0];
        skin.palette.nameplate_shadow = Some([0.10, 0.34, 0.06, 0.86]);
    }

    skin
}
