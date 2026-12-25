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
use crate::vn_ui::{push_panel_box, UiHitRect};

pub use flowchart::{
    push_flowchart_overlay_ui, FlowchartEdgeView, FlowchartNodeView, FlowchartOverlayView,
};
pub use gallery::{
    push_cg_fullscreen_ui, push_cg_gallery_grid_ui, push_gallery_header_overlay_ui,
    push_gallery_header_ui, push_movie_theater_ui, push_music_gallery_ui,
    push_toradora_clock_hud_ui, push_toradora_extras_list_ui, CgCardView, CgFullscreenView,
    GalleryListItemView, MusicDeckView, ToradoraClockView,
};
pub use gen3_extras::{
    push_gen3_free_photo_ui, push_gen3_sns_browser_ui, Gen3FreePhotoHudView, Gen3SnsBrowserView,
    Gen3SnsPostCardView, Gen3SnsRouteTabView,
};
pub use save_load::{
    push_confirm_dialog_ui, push_load_slot_overlay_ui, push_save_load_slot_overlay_ui,
    push_save_load_slot_overlay_v2, ConfirmDialogView, LoadSlotRowView, SaveSlotCardExtras,
};
pub use settings::{push_settings_overlay_ui, SettingsRowView};
pub use title::{push_title_screen_ui, TitleMenuItemView, TitleScreenView};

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

fn push_overlay_header(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    title: &str,
    subtitle: &str,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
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
    let sub_fit = atlas.truncate_plain_text(subtitle, 240.0, 7.2, viewport_scale);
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
    let back_rect = [VIRTUAL_WIDTH - 52.0, 3.0, 44.0, 15.0];
    hits.push(UiHitRect {
        index: HIT_BACK,
        rect: back_rect,
    });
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
