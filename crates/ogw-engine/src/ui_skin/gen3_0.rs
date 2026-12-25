use std::collections::VecDeque;
use std::sync::Arc;

use ogw_gfx::{
    DecodedGim, GimPixelFormat, NineSliceInsets, UiDialogueLayout, UiSkinSet, UiSpriteSlice,
    UiTitleButtonSprites,
};

use crate::scene::SceneHost;

use super::{load_first_sharing, load_seekmap_by_stem, palette_for_surface_luma, UiSkinBuilder};

/// `TitleMenuItem::ALL` ordinal indices from `player::TitleMenuItem`.
const TITLE_NEW_GAME: usize = 0;
const TITLE_LOAD_SLOT: usize = 2;
const TITLE_GALLERY: usize = 4;
const TITLE_SETTINGS: usize = 5;

/// Crops `px_rect` from `atlas` and clears any disconnected neighboring-sprite islands outside
/// the largest 4-connected opaque component (`alpha >= seed_threshold`). Preserves up to `halo_px`
/// of soft anti-aliased shadow fringe (`0 < alpha < seed_threshold`) attached to that component
/// without crossing gaps into other opaque sprites.
fn extract_largest_connected_sprite(
    atlas: &DecodedGim,
    px_rect: [u32; 4],
    seed_threshold: u8,
    halo_px: usize,
) -> DecodedGim {
    let x0 = px_rect[0].min(atlas.width);
    let y0 = px_rect[1].min(atlas.height);
    let x1 = px_rect[0].saturating_add(px_rect[2]).min(atlas.width);
    let y1 = px_rect[1].saturating_add(px_rect[3]).min(atlas.height);
    let cw = x1.saturating_sub(x0) as usize;
    let ch = y1.saturating_sub(y0) as usize;
    if cw == 0 || ch == 0 {
        return DecodedGim {
            width: 0,
            height: 0,
            rgba: Vec::new(),
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
    }

    let mut rgba = vec![0u8; cw * ch * 4];
    let src_stride = atlas.width as usize * 4;
    let dst_stride = cw * 4;
    for ry in 0..ch {
        let src_start = (y0 as usize + ry) * src_stride + x0 as usize * 4;
        let src_end = src_start + dst_stride;
        if let Some(src_row) = atlas.rgba.get(src_start..src_end) {
            rgba[ry * dst_stride..(ry + 1) * dst_stride].copy_from_slice(src_row);
        }
    }

    let count = cw * ch;
    let mut labels = vec![0u32; count];
    let mut queue = VecDeque::new();
    let mut next_label = 1u32;
    let mut best_label = 0u32;
    let mut best_area = 0usize;

    for idx in 0..count {
        if labels[idx] != 0 || rgba[idx * 4 + 3] < seed_threshold {
            continue;
        }
        let label = next_label;
        next_label += 1;
        labels[idx] = label;
        queue.clear();
        queue.push_back(idx);
        let mut area = 0usize;

        while let Some(cur) = queue.pop_front() {
            area += 1;
            let x = cur % cw;
            let y = cur / cw;
            if x > 0 {
                let n = cur - 1;
                if labels[n] == 0 && rgba[n * 4 + 3] >= seed_threshold {
                    labels[n] = label;
                    queue.push_back(n);
                }
            }
            if x + 1 < cw {
                let n = cur + 1;
                if labels[n] == 0 && rgba[n * 4 + 3] >= seed_threshold {
                    labels[n] = label;
                    queue.push_back(n);
                }
            }
            if y > 0 {
                let n = cur - cw;
                if labels[n] == 0 && rgba[n * 4 + 3] >= seed_threshold {
                    labels[n] = label;
                    queue.push_back(n);
                }
            }
            if y + 1 < ch {
                let n = cur + cw;
                if labels[n] == 0 && rgba[n * 4 + 3] >= seed_threshold {
                    labels[n] = label;
                    queue.push_back(n);
                }
            }
        }

        if area > best_area {
            best_area = area;
            best_label = label;
        }
    }

    if best_label == 0 {
        return DecodedGim {
            width: cw as u32,
            height: ch as u32,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
    }

    let mut keep = vec![false; count];
    let mut frontier = Vec::new();
    for idx in 0..count {
        if labels[idx] == best_label {
            keep[idx] = true;
            frontier.push(idx);
        }
    }

    // Expand strictly across soft drop-shadow/AA pixels (`0 < alpha < seed_threshold`) so we never
    // bridge into a neighboring opaque sprite island inside the atlas slice.
    for _ in 0..halo_px {
        let mut next_frontier = Vec::new();
        for cur in frontier {
            let x = cur % cw;
            let y = cur / cw;
            let mut try_add = |n: usize| {
                let a = rgba[n * 4 + 3];
                if !keep[n] && a > 0 && a < seed_threshold {
                    keep[n] = true;
                    next_frontier.push(n);
                }
            };
            if x > 0 {
                try_add(cur - 1);
            }
            if x + 1 < cw {
                try_add(cur + 1);
            }
            if y > 0 {
                try_add(cur - cw);
            }
            if y + 1 < ch {
                try_add(cur + cw);
            }
        }
        if next_frontier.is_empty() {
            break;
        }
        frontier = next_frontier;
    }

    for (idx, &kept) in keep.iter().enumerate() {
        if !kept {
            rgba[idx * 4..idx * 4 + 4].fill(0);
        }
    }

    DecodedGim {
        width: cw as u32,
        height: ch as u32,
        rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    }
}

/// Loads the 5 pastel gingham Chat-ADV wallpaper backdrops (`chat.dat/chat_unique_image.dat/chat_1..5.dds.phyre`,
/// `640×360` each) for Gen 3.0 Chat-ADV scenes.
pub(crate) fn load_gen3_chat_backdrops(
    host: &mut SceneHost,
    builder: &mut UiSkinBuilder<'_>,
) -> [Option<UiSpriteSlice>; 5] {
    const STEMS: [&str; 5] = ["chat_1", "chat_2", "chat_3", "chat_4", "chat_5"];
    let mut out: [Option<UiSpriteSlice>; 5] = std::array::from_fn(|_| None);
    for (i, stem) in STEMS.into_iter().enumerate() {
        if let Some(img) = load_seekmap_by_stem(host, &["chat_unique_image"], stem) {
            out[i] = Some(builder.slice_fullscreen_480x272(stem, img));
        }
    }
    out
}

/// Builds the native UI skin for Gen 3.0 PS3 titles (*Oreimo Happy End*, `BLJS-10238`).
///
/// Pixel rects verified directly against decoded top-down RSX-remapped `PHYR` atlases:
/// - `main/main_common_image/a001common.dds.phyre` (`2048×1024`):
///   - Standard white manga dialogue box: `[140, 5, 850, 170]` (connected-component cleaned to
///     strip adjacent accent-square slivers at bottom-left `x=140..144` and bottom-right `x=981..989`)
///   - Thought/cloud white manga box: `[132, 377, 860, 183]` (connected-component cleaned)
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
        box_rect: [10.0, 184.0, 460.0, 85.0],
        nameplate_integrated: false,
        nameplate_rect: [16.0, 164.0, 118.0, 18.0],
        text_padding: [24.0, 16.0, 28.0, 14.0],
        wait_cursor_pos: [434.0, 245.0],
        wait_cursor_size: [14.0, 14.0],
        status_row_pos: [460.0, 167.0],
        window_face_rect: [22.0, 195.0, 66.0, 66.0],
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
            let std_bubble = Arc::new(extract_largest_connected_sprite(
                &img,
                [140, 5, 850, 170],
                32,
                4,
            ));
            let notice_bubble = Arc::new(extract_largest_connected_sprite(
                &img,
                [132, 377, 860, 183],
                32,
                4,
            ));
            skin.dialogue_window =
                Some(builder.slice_atlas_px("a001common_std", std_bubble, [0, 0, 850, 170]));
            skin.dialogue_window_notice =
                Some(builder.slice_atlas_px("a001common_notice", notice_bubble, [0, 0, 860, 183]));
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

    skin.gen3_chat_backdrops = load_gen3_chat_backdrops(host, builder);

    skin
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_largest_connected_sprite_strips_neighbor_slivers_and_keeps_halo() {
        let mut atlas = DecodedGim {
            width: 32,
            height: 20,
            rgba: vec![0u8; 32 * 20 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let mut set_px = |x: u32, y: u32, a: u8| {
            let i = ((y * 32 + x) * 4) as usize;
            atlas.rgba[i] = 255;
            atlas.rgba[i + 1] = 255;
            atlas.rgba[i + 2] = 255;
            atlas.rgba[i + 3] = a;
        };

        // Main opaque bubble body inside crop [4, 2, 24, 16] (crop-local x=4..20, y=2..12)
        for y in 4..14 {
            for x in 8..24 {
                set_px(x, y, 255);
            }
        }
        // Soft drop-shadow halo attached to main bubble bottom edge (alpha < seed_threshold=32)
        set_px(15, 14, 20);
        set_px(15, 15, 10);

        // Disconnected neighboring accent slivers at bottom-left & bottom-right corners of crop
        for y in 12..18 {
            set_px(4, y, 255);
            set_px(5, y, 255);
            set_px(26, y, 255);
            set_px(27, y, 255);
        }

        let cleaned = extract_largest_connected_sprite(&atlas, [4, 2, 24, 16], 32, 4);
        assert_eq!(cleaned.width, 24);
        assert_eq!(cleaned.height, 16);

        let alpha = |cx: usize, cy: usize| cleaned.rgba[(cy * 24 + cx) * 4 + 3];
        // Main body preserved
        assert_eq!(alpha(10, 6), 255);
        // Attached soft shadow halo preserved
        assert_eq!(alpha(11, 12), 20);
        assert_eq!(alpha(11, 13), 10);
        // Disconnected corner slivers cleared
        assert_eq!(alpha(0, 12), 0);
        assert_eq!(alpha(1, 14), 0);
        assert_eq!(alpha(22, 12), 0);
        assert_eq!(alpha(23, 14), 0);
    }
}
