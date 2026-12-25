use ogw_gfx::{NineSliceInsets, UiDialogueLayout, UiSkinSet, UiTitleButtonSprites};

use crate::scene::SceneHost;

use super::{load_first_sharing, load_seekmap_by_stem, palette_for_surface_luma, UiSkinBuilder};

/// `TitleMenuItem::ALL` ordinal indices from `player::TitleMenuItem`.
const TITLE_NEW_GAME: usize = 0;
const TITLE_LOAD_SLOT: usize = 2;
const TITLE_GALLERY: usize = 4;
const TITLE_SETTINGS: usize = 5;

/// Builds the native UI skin for Gen 3.0 PS3 titles (*Oreimo Happy End*, `BLJS-10238`).
///
/// Pixel rects verified directly against decoded top-down RSX-remapped `PHYR` atlases:
/// - `main/main_common_image/a001common.dds.phyre` (`2048×1024`):
///   - Standard white manga dialogue box: `[140, 5, 850, 170]`
///   - Thought/cloud white manga box: `[132, 377, 860, 183]`
/// - `title/title_common_image/title_1.dds.phyre` (`1344×1024`):
///   - `NEW GAME` (0): normal `[264, 4, 190, 36]`, selected `[7, 3, 245, 47]`
///   - `LOAD GAME` (2): normal `[280, 60, 203, 36]`, selected `[7, 59, 262, 47]`
///   - `EXTRA` (4): normal `[158, 116, 109, 36]`, selected `[7, 115, 140, 47]`
///   - `OPTION` (5): normal `[192, 172, 135, 36]`, selected `[7, 171, 174, 52]`
///   - Copyright line: `[4, 352, 615, 31]`
/// - `FIRST/image_sharing/plate_1.dds.phyre` (`896×320`): all 5 Official SNS heroine banners
///   (`[11, 2, 264, 152]`, `[290, 2, 255, 167]`, `[552, 2, 276, 125]`, `[6, 166, 236, 147]`,
///   `[248, 174, 264, 135]`).
/// - `main/main_common_image/backlog_1.dds.phyre` (`832×504`): white rounded card `[6, 250, 513, 122]`,
///   speaker voice icon `[2, 106, 28, 22]`, and vertical scrollbar pill `[178, 2, 18, 58]`.
/// - `FIRST/image_sharing/save_1.dds.phyre` (`512×456`): slot card `[158, 272, 320, 180]`.
/// - `title/title_common_image/omake_bg_1.dds.phyre` (`1280×720`): Gallery backdrop.
///
/// Intentionally omits `FIRST/image_sharing/dialog.dds.phyre` (contains alert/chevron icons rather
/// than a modal background) and uses `backlog_1`'s clean 9-slice white rounded card instead.
pub(crate) fn build(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let palette =
        palette_for_surface_luma(0.92, Some(0.90), [0.24, 0.72, 0.92], [0.95, 0.45, 0.72]);

    let dialogue_layout = UiDialogueLayout {
        box_rect: [8.0, 184.0, 464.0, 88.0],
        nameplate_integrated: false,
        nameplate_rect: [22.0, 166.0, 124.0, 19.0],
        text_padding: [28.0, 18.0, 28.0, 14.0],
        wait_cursor_pos: [434.0, 248.0],
        wait_cursor_size: [14.0, 14.0],
        status_row_pos: [452.0, 192.0],
        window_face_rect: [20.0, 194.0, 68.0, 68.0],
    };

    let mut skin = UiSkinSet {
        skin_id: format!("gen3_0_{}", host.disc_id()),
        palette,
        dialogue_layout,
        title_scrim_alpha: 0.14,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_seekmap_by_stem(host, &["main_common_image"], "a001common") {
        if img.width >= 1000 && img.height >= 565 {
            skin.dialogue_window =
                Some(builder.slice_atlas_px("a001common", img.clone(), [140, 5, 850, 170]));
            skin.dialogue_window_notice =
                Some(builder.slice_atlas_px("a001common", img, [132, 377, 860, 183]));
        }
    }

    if let Some(img) = load_seekmap_by_stem(host, &["title_common_image"], "title_1") {
        if img.width >= 620 && img.height >= 390 {
            let mut push_btn = |idx: usize, norm: [u32; 4], sel: [u32; 4]| {
                skin.title_buttons.push((
                    idx,
                    UiTitleButtonSprites {
                        normal: builder.slice_atlas_px("title_1", img.clone(), norm),
                        selected: builder.slice_atlas_px("title_1", img.clone(), sel),
                        disabled: None,
                    },
                ));
            };
            push_btn(TITLE_NEW_GAME, [264, 4, 190, 36], [7, 3, 245, 47]);
            push_btn(TITLE_LOAD_SLOT, [280, 60, 203, 36], [7, 59, 262, 47]);
            push_btn(TITLE_GALLERY, [158, 116, 109, 36], [7, 115, 140, 47]);
            push_btn(TITLE_SETTINGS, [192, 172, 135, 36], [7, 171, 174, 52]);
            // Note: `title_bg.dds.phyre` already bakes the copyright notice into the bottom of
            // the artwork, so we omit `title_copyright` here to prevent duplicate overlapping text.
        }
    }

    // All 5 Official SNS heroine header banners (`0=Kirino, 1=Kuroneko, 2=Ayase, 3=Kanako, 4=Manami`).
    if let Some(img) = load_first_sharing(host, "plate_1") {
        if img.width >= 830 && img.height >= 315 {
            const BANNER_RECTS: [[u32; 4]; 5] = [
                [11, 2, 264, 152],
                [290, 2, 255, 167],
                [552, 2, 276, 125],
                [6, 166, 236, 147],
                [248, 174, 264, 135],
            ];
            for (i, rect) in BANNER_RECTS.into_iter().enumerate() {
                skin.gen3_sns_banners[i] =
                    Some(builder.slice_atlas_px("plate_1", img.clone(), rect));
            }
        }
    }

    // Backlog white speech card, speaker icon, vertical scrollbar pill, and clean 9-slice
    // rounded cards reused for choice bars & confirm modal.
    if let Some(img) = load_seekmap_by_stem(host, &["main_common_image"], "backlog_1") {
        if img.width >= 520 && img.height >= 375 {
            let card_insets = NineSliceInsets {
                left: 16.0,
                top: 16.0,
                right: 16.0,
                bottom: 16.0,
            };
            let white_card = builder
                .slice_atlas_px("backlog_1", img.clone(), [6, 250, 513, 122])
                .with_nine_slice(card_insets);
            skin.backlog_row_frame = Some(white_card.clone());
            skin.confirm_dialog_bg = Some(white_card);
            // Choice pills are 25-27px tall, so use tighter insets and crop the bottom drop-shadow
            // band so choice text sits vertically centered inside the crisp white rounded pill.
            let choice_insets = NineSliceInsets {
                left: 10.0,
                top: 7.0,
                right: 10.0,
                bottom: 7.0,
            };
            let choice_pill = builder
                .slice_atlas_px("backlog_1", img.clone(), [6, 250, 513, 112])
                .with_nine_slice(choice_insets);
            skin.choice_normal = Some(choice_pill.clone());
            skin.choice_selected = Some(choice_pill.with_tint([1.0, 0.90, 0.95, 0.99]));
            skin.scrollbar_thumb =
                Some(builder.slice_atlas_px("backlog_1", img.clone(), [178, 2, 18, 58]));
            skin.backlog_voice_on =
                Some(builder.slice_atlas_px("backlog_1", img, [2, 106, 28, 22]));
        }
    }

    if let Some(img) = load_first_sharing(host, "save_1") {
        if img.width >= 480 && img.height >= 455 {
            let card_insets = NineSliceInsets {
                left: 14.0,
                top: 14.0,
                right: 14.0,
                bottom: 14.0,
            };
            let slot_card = builder
                .slice_atlas_px("save_1", img, [158, 272, 320, 180])
                .with_nine_slice(card_insets);
            skin.save_card_frame = Some(slot_card.clone());
            skin.save_card_selected = Some(slot_card.with_tint([1.0, 0.90, 0.95, 1.0]));
        }
    }

    if let Some(img) = load_seekmap_by_stem(host, &["title_common_image"], "omake_bg_1") {
        let bg = builder.slice_fullscreen_480x272("omake_bg_1", img);
        skin.gallery_cg_bg = Some(bg.clone());
        skin.gallery_music_bg = Some(bg.clone());
        skin.gallery_bg = Some(bg);
    }

    skin
}
