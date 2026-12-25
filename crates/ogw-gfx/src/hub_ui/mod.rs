mod flowchart;
mod gallery;
mod gen3_extras;
mod save_load;
mod settings;
mod title;

#[cfg(test)]
mod tests;

use crate::compositor::{QuadCommand, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::ui_skin::{push_skinned_panel_box, push_sprite_slice, UiRenderStyle, UiSpriteSlice};
use crate::vn_ui::{push_panel_box, UiHitRect};

pub use flowchart::{
    push_flowchart_overlay_ui, push_flowchart_overlay_ui_styled, FlowchartEdgeView,
    FlowchartNodeView, FlowchartOverlayView,
};
pub use gallery::{
    push_cg_fullscreen_ui, push_cg_fullscreen_ui_styled, push_cg_gallery_grid_ui,
    push_cg_gallery_grid_ui_styled, push_gallery_header_overlay_ui,
    push_gallery_header_overlay_ui_styled, push_gallery_header_ui, push_gallery_header_ui_styled,
    push_movie_theater_ui, push_movie_theater_ui_styled, push_music_gallery_ui,
    push_music_gallery_ui_styled, push_toradora_clock_hud_ui, push_toradora_clock_hud_ui_styled,
    push_toradora_extras_list_ui, push_toradora_extras_list_ui_styled, CgCardView,
    CgFullscreenView, GalleryListItemView, MusicDeckView, ToradoraClockView,
};
pub use gen3_extras::{
    push_gen3_free_photo_ui, push_gen3_free_photo_ui_styled, push_gen3_sns_browser_ui,
    push_gen3_sns_browser_ui_styled, Gen3FreePhotoHudView, Gen3SnsBrowserView, Gen3SnsPostCardView,
    Gen3SnsRouteTabView,
};
pub use save_load::{
    push_confirm_dialog_ui, push_confirm_dialog_ui_styled, push_load_slot_overlay_ui,
    push_save_load_slot_overlay_styled, push_save_load_slot_overlay_ui,
    push_save_load_slot_overlay_v2, ConfirmDialogView, LoadSlotRowView, SaveSlotCardExtras,
};
pub use settings::{push_settings_overlay_ui, push_settings_overlay_ui_styled, SettingsRowView};
pub use title::{
    push_title_screen_ui, push_title_screen_ui_styled, TitleMenuItemView, TitleScreenView,
};

/// Special hit-rect sentinel indices shared between `ogw-gfx::hub_ui` and `VnPlayerCore`.
pub const HIT_BACK: usize = 10_000;
pub const HIT_TAB_BASE: usize = 10_100;
pub const HIT_SUBTAB_BASE: usize = 10_200;
pub const HIT_ACTION_A: usize = 10_300;
pub const HIT_ACTION_B: usize = 10_301;
pub const HIT_ACTION_C: usize = 10_302;
pub const HIT_ACTION_D: usize = 10_303;
pub const HIT_ACTION_E: usize = 10_304;
pub const HIT_ACTION_F: usize = 10_305;
pub const HIT_ACTION_G: usize = 10_306;
pub const HIT_ACTION_H: usize = 10_307;
pub const HIT_ACTION_I: usize = 10_308;
pub const HIT_ACTION_J: usize = 10_309;
pub const HIT_ACTION_K: usize = 10_310;
pub const HIT_ACTION_L: usize = 10_311;
pub const HIT_ACTION_M: usize = 10_312;
pub const HIT_ACTION_N: usize = 10_313;
pub const HIT_ACTION_O: usize = 10_314;
pub const HIT_ACTION_P: usize = 10_315;
pub const HIT_ACTION_Q: usize = 10_316;
pub const HIT_ACTION_R: usize = 10_317;
pub const HIT_CONFIRM_OK: usize = 10_500;
pub const HIT_CONFIRM_CANCEL: usize = 10_501;
pub const HIT_DELETE_BASE: usize = 20_000;

/// Exact virtual `480×272` geometry of Settings sliders for 1:1 pointer click/drag hit-testing.
pub const SETTINGS_SLIDER_X: f32 = 224.0;
pub const SETTINGS_SLIDER_W: f32 = 136.0;

#[allow(clippy::too_many_arguments)]
pub(super) fn push_overlay_header_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    title: &str,
    subtitle: &str,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
    style: &UiRenderStyle<'_>,
    has_native_bg: bool,
) {
    let back_rect = [VIRTUAL_WIDTH - 52.0, 3.0, 44.0, 15.0];
    hits.push(UiHitRect {
        index: HIT_BACK,
        rect: back_rect,
    });

    if let Some(skin) = style.active_legacy_skin() {
        let pal = skin.palette;
        let fill_alpha = if has_native_bg {
            if pal.is_light_surface {
                pal.header_fill[3] * 0.62
            } else {
                pal.header_fill[3] * 0.58
            }
        } else {
            pal.header_fill[3]
        };
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 21.0],
            [
                pal.header_fill[0],
                pal.header_fill[1],
                pal.header_fill[2],
                fill_alpha,
            ],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, 21.0, VIRTUAL_WIDTH, 1.0],
            [
                pal.accent_rgb[0],
                pal.accent_rgb[1],
                pal.accent_rgb[2],
                0.80,
            ],
        ));

        let title_fit = atlas.truncate_plain_text(title, 150.0, 8.8, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &title_fit,
            10.0,
            5.5,
            8.8,
            viewport_scale,
            pal.header_text,
            pal.header_shadow,
        );
        let sub_fit = atlas.truncate_plain_text(subtitle, 192.0, 7.2, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &sub_fit,
            164.0,
            6.2,
            7.2,
            viewport_scale,
            [
                pal.header_text[0],
                pal.header_text[1],
                pal.header_text[2],
                pal.header_text[3] * 0.84,
            ],
            pal.header_shadow,
        );

        push_skinned_panel_box(
            out,
            back_rect,
            None,
            1.0,
            pal.panel_selected_fill,
            pal.panel_selected_border,
            0.7,
            0.0,
            !pal.is_light_surface,
        );
        atlas.push_plain_text_styled(
            out,
            "◀ BACK",
            back_rect[0] + 6.0,
            back_rect[1] + 3.5,
            7.0,
            viewport_scale,
            pal.body_text,
            pal.body_shadow,
        );
        return;
    }

    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, 21.0],
        [0.08, 0.12, 0.22, 0.98],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, 21.0, VIRTUAL_WIDTH, 1.0],
        [0.48, 0.76, 1.0, 0.72],
    ));
    let title_fit = atlas.truncate_plain_text(title, 150.0, 8.8, viewport_scale);
    atlas.push_plain_text(
        out,
        &title_fit,
        10.0,
        5.5,
        8.8,
        viewport_scale,
        [0.82, 0.94, 1.0, 1.0],
        true,
    );
    let sub_fit = atlas.truncate_plain_text(subtitle, 192.0, 7.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &sub_fit,
        164.0,
        6.2,
        7.2,
        viewport_scale,
        [0.74, 0.84, 0.95, 0.92],
        false,
    );

    // Top-right Back button (`HIT_BACK`)
    push_panel_box(
        out,
        back_rect,
        [0.12, 0.18, 0.30, 0.95],
        [0.58, 0.82, 1.0, 0.85],
        0.7,
        0.0,
        true,
    );
    atlas.push_plain_text(
        out,
        "◀ BACK",
        back_rect[0] + 6.0,
        back_rect[1] + 3.5,
        7.0,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );
}

/// Centers a rectangle with `src_size` aspect ratio inside `container` without stretching.
pub(super) fn fit_rect_preserve_aspect(container: [f32; 4], src_size: [f32; 2]) -> [f32; 4] {
    let [cx, cy, cw, ch] = container;
    if cw <= 0.0 || ch <= 0.0 || src_size[0] <= 0.0 || src_size[1] <= 0.0 {
        return container;
    }
    let aspect = (src_size[0] / src_size[1]).clamp(0.05, 20.0);
    let (dw, dh) = if cw / aspect <= ch {
        (cw, cw / aspect)
    } else {
        (ch * aspect, ch)
    };
    [cx + (cw - dw) * 0.5, cy + (ch - dh) * 0.5, dw, dh]
}

/// Crops a [`UiSpriteSlice`] vertically to the normalized sub-band `[t0, t1]` (`0.0..=1.0`),
/// preventing content-area backdrops from painting over the shared top header and tab strip.
pub(super) fn crop_slice_vertical(slice: &UiSpriteSlice, t0: f32, t1: f32) -> UiSpriteSlice {
    let a = t0.clamp(0.0, 1.0);
    let b = t1.clamp(a, 1.0);
    let [u0, v0, u1, v1] = slice.uv;
    let dv = v1 - v0;
    let mut cropped = slice.clone();
    cropped.uv = [u0, v0 + dv * a, u1, v0 + dv * b];
    cropped.source_size = [slice.source_size[0], slice.source_size[1] * (b - a)];
    cropped.nine_slice = None;
    cropped
}

/// Emits a vertical scrollbar using skin track/thumb slices when present, or solid fallback bars.
#[allow(clippy::too_many_arguments)]
pub(super) fn push_styled_scrollbar(
    out: &mut Vec<QuadCommand>,
    track_rect: [f32; 4],
    thumb_y: f32,
    thumb_h: f32,
    track_slice: Option<&UiSpriteSlice>,
    thumb_slice: Option<&UiSpriteSlice>,
    fallback_track: [f32; 4],
    fallback_thumb: [f32; 4],
) {
    let thumb_rect = [
        track_rect[0],
        thumb_y.clamp(
            track_rect[1],
            (track_rect[1] + track_rect[3] - thumb_h).max(track_rect[1]),
        ),
        track_rect[2],
        thumb_h.min(track_rect[3]).max(0.0),
    ];
    if let Some(tr) = track_slice {
        push_sprite_slice(out, track_rect, tr, 1.0, 0);
    } else {
        out.push(QuadCommand::solid_hud(track_rect, fallback_track));
    }
    if let Some(th) = thumb_slice {
        push_sprite_slice(out, thumb_rect, th, 1.0, 0);
    } else {
        out.push(QuadCommand::solid_hud(thumb_rect, fallback_thumb));
    }
}
