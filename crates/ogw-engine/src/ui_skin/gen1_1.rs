use ogw_gfx::{NineSliceInsets, UiDialogueLayout, UiPaletteTokens, UiSkinSet};

use crate::scene::SceneHost;

use super::{load_first_sharing, load_seekmap_by_stem, UiSkinBuilder};

/// Builds the native UI skin for *Toradora! Portable!* (`EngineGeneration::Gen1_1`).
///
/// Empirically verified against `ULJS-00186`:
/// - `image_main/sg_window` (`512×112`, opaque `[6, 0, 471, 107]`): hand-drawn crimson-bordered
///   cream/grey tiger-stripe box with an integrated top-left nameplate tab.
/// - `image_main/sg_frame_a3_{on,off,no}` (`512×60`, opaque `[0, 0, 403, 48]`): olive-green (on),
///   cream/grey (off), and muted grey (disabled/visited) hand-drawn red-outlined selection bars.
/// - `image_title/sg_itemwindow` (`256×208`, opaque `[0, 0, 189, 206]`): rounded lime item frame.
/// - `first.dat/image_sharing/sg_cursor_01` (`128×16`): 4-arrow strip; downward red/gold triangle
///   occupies `[49, 0, 23, 14]`.
/// - `first.dat/image_sharing/sg_scroll_s` (`32×8`, opaque `[0, 0, 8, 8]`): red square thumb.
///
/// Intentionally omits `sg_notice` (cat head icon), `sg_warn` (exclamation icon), and
/// `sg_frame_i_*` (tiny comic pointer icon) from panel/window slots to prevent stretched icons.
pub(crate) fn palette() -> UiPaletteTokens {
    let mut palette = UiPaletteTokens::warm_parchment_default();
    // Empirically verified on `ULJS-00186`: `sg_window` interior (`rgba(0,0,0,89)`), tab
    // (`rgba(39,38,2,106)`), `sg_frame_a3_off`/`no` (`rgba(0,0,0,89)`), and `sg_frame_a3_on`
    // (`rgba(93,127,21,255)`) are translucent dark/olive tiger-stripe frames — crisp cream-white
    // typography with dark shadow matches the original PSP presentation and ensures high contrast.
    palette.dialogue_text = [0.98, 0.96, 0.90, 1.0];
    palette.dialogue_shadow = Some([0.05, 0.02, 0.01, 0.85]);
    palette.notice_text = [0.99, 0.94, 0.72, 1.0];
    palette.nameplate_text = [0.99, 0.95, 0.82, 1.0];
    palette.nameplate_shadow = Some([0.06, 0.02, 0.01, 0.88]);
    palette.choice_text = [0.97, 0.95, 0.90, 1.0];
    palette.choice_selected_text = [1.0, 0.98, 0.86, 1.0];
    palette.choice_visited_text = [0.84, 0.82, 0.76, 0.92];
    palette.choice_disabled_text = [0.70, 0.68, 0.64, 0.80];
    palette.choice_shadow = Some([0.06, 0.02, 0.01, 0.80]);
    palette
}

pub(crate) fn build(host: &mut SceneHost, builder: &mut UiSkinBuilder<'_>) -> UiSkinSet {
    let palette = palette();

    let dialogue_layout = UiDialogueLayout {
        // Aspect matches trimmed `471×107` window (`tab_end=130, tab_top_y=10, body_top_y=23,
        // body_bot_y=93, left_x=16, right_x=463`) cleanly inside virtual `480×272`.
        box_rect: [4.0, 170.0, 472.0, 98.0],
        nameplate_integrated: true,
        nameplate_rect: [18.0, 176.5, 112.0, 15.0],
        text_padding: [18.0, 25.0, 20.0, 16.0],
        wait_cursor_pos: [440.0, 244.0],
        wait_cursor_size: [14.0, 9.0],
        status_row_pos: [452.0, 195.0],
        window_face_rect: [16.0, 188.0, 68.0, 68.0],
    };

    let mut skin = UiSkinSet {
        skin_id: format!("gen1_1_{}", host.disc_id()),
        palette,
        dialogue_layout,
        title_scrim_alpha: 0.22,
        show_engine_brand_badge: false,
        ..Default::default()
    };

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_window") {
        skin.dialogue_window = Some(builder.slice_trimmed("dialogue_window", img, 16));
    }

    // `sg_frame_a3_*` (`512×60`) has its top red brush stroke at `y=6..9`, olive/dark fill at
    // `y=10..32`, bottom red stroke at `y=33..36`, and soft shadow down to `y=41`. Cropping to
    // `[0, 4, 403, 36]` with compact 6px top/bottom 9-slice insets keeps both red strokes crisp
    // along the outer edges of 22-27px buttons without squeezing across label text.
    let bar_insets = NineSliceInsets {
        left: 16.0,
        top: 6.0,
        right: 18.0,
        bottom: 6.0,
    };
    let slice_bar =
        |builder: &mut UiSkinBuilder<'_>, slot: &str, img: std::sync::Arc<ogw_gfx::DecodedGim>| {
            if img.width >= 403 && img.height >= 40 {
                builder
                    .slice_atlas_px(slot, img, [0, 4, 403, 36])
                    .with_nine_slice(bar_insets)
            } else {
                builder
                    .slice_trimmed(slot, img, 16)
                    .with_nine_slice(bar_insets)
            }
        };

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_frame_a3_on") {
        let slice = slice_bar(builder, "choice_selected", img);
        skin.toradora_topic_on = Some(slice.clone());
        skin.title_button_frame_selected = Some(slice.clone());
        skin.choice_selected = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_frame_a3_off") {
        let slice = slice_bar(builder, "choice_normal", img);
        skin.toradora_topic_off = Some(slice.clone());
        skin.title_button_frame_normal = Some(slice.clone());
        skin.choice_normal = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_main"], "sg_frame_a3_no") {
        let slice = slice_bar(builder, "choice_disabled", img);
        skin.choice_visited = Some(slice.clone());
        skin.choice_disabled = Some(slice);
    }

    if let Some(img) = load_seekmap_by_stem(host, &["image_title", "first.dat"], "sg_itemwindow") {
        skin.toradora_item_window = Some(builder.slice_trimmed("toradora_item_window", img, 16));
    }

    if let Some(img) = load_first_sharing(host, "sg_cursor_01") {
        let cursor = if img.width >= 72 && img.height >= 14 {
            builder.slice_atlas_px("cursor_01", img, [50, 0, 22, 14])
        } else {
            builder.slice_trimmed("cursor_01", img, 16)
        };
        skin.dialogue_wait_cursor = Some(cursor.clone());
        skin.cursor_sprite = Some(cursor);
    }

    if let Some(img) = load_first_sharing(host, "sg_scroll_s") {
        skin.scrollbar_thumb = Some(builder.slice_trimmed("scrollbar_thumb", img, 16));
    }

    skin
}
