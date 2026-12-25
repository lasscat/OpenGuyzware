use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::vn_ui::{push_border_frame, push_panel_box, UiHitRect};

/// Title screen menu item view model.
pub struct TitleMenuItemView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub enabled: bool,
    pub selected: bool,
}

/// Complete Title Screen & Main Menu view model rendered in virtual `480×272` space.
pub struct TitleScreenView<'a> {
    pub game_title: &'a str,
    pub subtitle: &'a str,
    pub backdrop_tex_key: Option<&'a str>,
    pub logo_tex_key: Option<&'a str>,
    pub logo_aspect: f32,
    pub items: &'a [TitleMenuItemView<'a>],
    pub footer_hint: &'a str,
}

/// Save/Load Slot card view model with live `160×90` PNG thumbnail & rich metadata.
pub struct LoadSlotRowView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub summary: &'a str,
    pub disc_id: &'a str,
    pub chapter_title: &'a str,
    pub play_time: &'a str,
    pub dialogue_preview: &'a str,
    pub thumb_tex_key: Option<&'a str>,
    pub populated: bool,
    pub selected: bool,
}

/// Flowchart node card view model.
pub struct FlowchartNodeView<'a> {
    pub index: usize,
    pub id: &'a str,
    pub title: &'a str,
    pub script_stem: &'a str,
    pub column: usize,
    pub row: usize,
    pub kind_tag: &'a str,
    pub accent_rgb: [f32; 3],
    pub unlocked: bool,
    pub visited: bool,
    pub selected: bool,
}

/// Directed edge between two visible flowchart nodes (by node index in `nodes`).
#[derive(Debug, Clone, Copy)]
pub struct FlowchartEdgeView {
    pub from_idx: usize,
    pub to_idx: usize,
}

/// Complete Route Flowchart viewer view model.
pub struct FlowchartOverlayView<'a> {
    pub header_title: &'a str,
    pub progress_label: &'a str,
    pub nodes: &'a [FlowchartNodeView<'a>],
    pub edges: &'a [FlowchartEdgeView],
    pub scroll_x: f32,
    pub scroll_y: f32,
    pub selected_detail_title: &'a str,
    pub selected_detail_meta: &'a str,
    pub selected_unlocked: bool,
}

/// Generic selectable list row for Gallery tabs (Music, Movies, Toradora Voices, Cards).
pub struct GalleryListItemView<'a> {
    pub index: usize,
    pub primary: &'a str,
    pub secondary: &'a str,
    pub unlocked: bool,
    pub selected: bool,
    pub active: bool,
}

/// CG Gallery card view model.
pub struct CgCardView<'a> {
    pub index: usize,
    pub title: &'a str,
    pub variant_count: usize,
    pub thumb_tex_key: Option<&'a str>,
    pub unlocked: bool,
    pub selected: bool,
}

/// Full-screen CG preview view model.
pub struct CgFullscreenView<'a> {
    pub title: &'a str,
    pub tex_key: Option<&'a str>,
    pub variant_index: usize,
    pub variant_count: usize,
    pub has_linked_audio: bool,
}

/// Music & Cast Commentary player deck status.
pub struct MusicDeckView<'a> {
    pub showing_commentary: bool,
    pub has_commentary: bool,
    pub now_playing_title: Option<&'a str>,
    pub now_playing_bank: Option<&'a str>,
    pub is_playing: bool,
    pub is_paused: bool,
    pub loop_enabled: bool,
    pub elapsed_secs: f64,
    pub duration_secs: f64,
}

/// Toradora MotionPortrait Clock Mode view model.
pub struct ToradoraClockView<'a> {
    pub bg_tex_key: Option<&'a str>,
    pub time_hms: &'a str,
    pub date_ymd: &'a str,
    pub character_name: &'a str,
    pub character_index: usize,
    pub character_count: usize,
    pub voice_label: Option<&'a str>,
    pub voice_rms: f32,
}

/// Interactive Settings row view model.
pub struct SettingsRowView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub value_text: &'a str,
    /// Optional `0.0..=1.0` fill bar (for volume sliders / speed / delay).
    pub bar_fill: Option<f32>,
    pub selected: bool,
}

/// Optional per-slot metadata & actions for [`push_save_load_slot_overlay_v2`].
#[derive(Debug, Clone, Copy, Default)]
pub struct SaveSlotCardExtras<'a> {
    pub saved_at_label: &'a str,
    pub allow_delete: bool,
}

/// Reusable centered modal confirmation dialog view model.
pub struct ConfirmDialogView<'a> {
    pub title: &'a str,
    pub message: &'a str,
    pub confirm_label: &'a str,
    pub cancel_label: &'a str,
    pub selected_confirm: bool,
    pub destructive: bool,
}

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
pub const HIT_CONFIRM_OK: usize = 10_500;
pub const HIT_CONFIRM_CANCEL: usize = 10_501;
pub const HIT_DELETE_BASE: usize = 20_000;

/// Gen 3.0 Free Photo 3D Studio HUD view model rendered in virtual `480×272` space.
pub struct Gen3FreePhotoHudView<'a> {
    pub costume_label: &'a str,
    pub heroine_label: &'a str,
    pub costume_index: usize,
    pub costume_count: usize,
    pub stage_label: &'a str,
    pub stage_index: usize,
    pub stage_count: usize,
    pub motion_label: &'a str,
    pub motion_index: usize,
    pub motion_count: usize,
    pub expression_label: &'a str,
    pub expression_index: usize,
    pub expression_count: usize,
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub zoom_distance: f32,
    pub auto_turntable: bool,
    pub hud_hidden: bool,
    pub focused_row: usize,
    pub has_stage_3d: bool,
    pub has_actor_3d: bool,
}

/// Route selector subtab view model for the Gen 3.0 SNS Timeline Browser.
pub struct Gen3SnsRouteTabView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub post_count: usize,
    pub selected: bool,
}

/// Single scrollable post card view model for the Gen 3.0 SNS Timeline Browser.
pub struct Gen3SnsPostCardView<'a> {
    pub index: usize,
    pub kind_badge: &'a str,
    pub speaker_name: &'a str,
    pub speaker_monogram: &'a str,
    pub accent_rgb: [f32; 3],
    pub avatar_tex_key: Option<&'a str>,
    pub body_text: &'a str,
    pub thread_id: &'a str,
    pub meta_tags: &'a [String],
}

/// Complete view model for the Gen 3.0 SNS Timeline Browser tab.
pub struct Gen3SnsBrowserView<'a> {
    pub routes: &'a [Gen3SnsRouteTabView<'a>],
    pub posts: &'a [Gen3SnsPostCardView<'a>],
    pub scroll_index: usize,
    pub total_posts_in_route: usize,
    pub schedule_summary: &'a str,
    pub event_badges: &'a [String],
}

/// Exact virtual `480×272` geometry of Settings sliders for 1:1 pointer click/drag hit-testing.
pub const SETTINGS_SLIDER_X: f32 = 224.0;
pub const SETTINGS_SLIDER_W: f32 = 136.0;

/// Emits the native Title Screen & Main Menu overlay in virtual `480×272` space, returning
/// interactive button hit rectangles.
pub fn push_title_screen_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &TitleScreenView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    // 1. Real title backdrop (or deep navy fallback)
    if let Some(bg_key) = view.backdrop_tex_key {
        out.push(QuadCommand::textured_hud(
            bg_key,
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [1.0, 1.0, 1.0, 1.0],
        ));
        // Smooth multi-strip horizontal gradient scrim fading from deep dark left edge to clear artwork
        let strips = 18usize;
        let scrim_end_x = 270.0;
        let strip_w = scrim_end_x / strips as f32;
        for i in 0..strips {
            let t = (i as f32 + 0.5) / strips as f32;
            let falloff = (1.0 - t) * (1.0 - t);
            let alpha = 0.80 * falloff;
            out.push(QuadCommand::solid_hud(
                [i as f32 * strip_w, 0.0, strip_w + 0.25, VIRTUAL_HEIGHT],
                [0.02, 0.04, 0.09, alpha],
            ));
        }
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.04, 0.06, 0.12, 1.0],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 48.0],
            [0.07, 0.11, 0.20, 0.92],
        ));
    }

    // 2. Title Logo texture (top-right)
    if let Some(logo_key) = view.logo_tex_key {
        let aspect = view.logo_aspect.clamp(0.5, 4.5);
        let max_w = 236.0;
        let max_h = 84.0;
        let (lw, lh) = if max_w / aspect <= max_h {
            (max_w, max_w / aspect)
        } else {
            (max_h * aspect, max_h)
        };
        let lx = 220.0 + (248.0 - lw) * 0.5;
        let ly = 24.0 + (88.0 - lh) * 0.5;
        out.push(QuadCommand::textured_hud(
            logo_key,
            [lx, ly, lw, lh],
            [1.0, 1.0, 1.0, 0.98],
        ));
    }

    // Game title & disc subtitle banner (bottom-right card, auto-sized for 1-line or 2-line titles)
    let info_x = 212.0;
    let info_w = VIRTUAL_WIDTH - info_x - 10.0;
    let title_size = 9.0;
    let sub_size = 7.4;
    let wrapped_title =
        atlas.wrap_lines(view.game_title, info_w - 16.0, title_size, viewport_scale);
    let title_lines: Vec<String> = match wrapped_title.len() {
        0 => vec![String::new()],
        1 => vec![wrapped_title[0].clone()],
        2 => vec![wrapped_title[0].clone(), wrapped_title[1].clone()],
        _ => {
            let line2_raw = wrapped_title[1..].join(" ");
            let line2 =
                atlas.truncate_plain_text(&line2_raw, info_w - 16.0, title_size, viewport_scale);
            vec![wrapped_title[0].clone(), line2]
        }
    };
    let card_h = if title_lines.len() >= 2 { 47.0 } else { 36.0 };
    let footer_h = 16.0;
    let info_y = VIRTUAL_HEIGHT - footer_h - card_h - 6.0;

    push_panel_box(
        out,
        [info_x, info_y, info_w, card_h],
        [0.04, 0.06, 0.13, 0.84],
        [0.48, 0.74, 0.98, 0.65],
        0.9,
        0.28,
        true,
    );
    let mut ty = info_y + 5.5;
    for line in &title_lines {
        atlas.push_plain_text(
            out,
            line,
            info_x + 8.0,
            ty,
            title_size,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        ty += 11.2;
    }
    let sub_fit = atlas.truncate_plain_text(view.subtitle, info_w - 16.0, sub_size, viewport_scale);
    atlas.push_plain_text(
        out,
        &sub_fit,
        info_x + 8.0,
        info_y + card_h - 14.0,
        sub_size,
        viewport_scale,
        [0.74, 0.86, 0.98, 0.95],
        false,
    );

    // 3. Brand header badge above left menu stack (high contrast over any backdrop)
    push_panel_box(
        out,
        [15.0, 10.0, 176.0, 17.5],
        [0.03, 0.06, 0.12, 0.76],
        [0.48, 0.76, 1.0, 0.45],
        0.6,
        0.0,
        false,
    );
    atlas.push_plain_text(
        out,
        "OPENGUYZWARE",
        22.0,
        13.5,
        9.0,
        viewport_scale,
        [0.68, 0.90, 1.0, 0.98],
        true,
    );
    out.push(QuadCommand::solid_hud(
        [18.0, 27.0, 170.0, 1.2],
        [0.50, 0.80, 1.0, 0.78],
    ));

    // 4. Interactive Main Menu buttons (compact spacing supports 8 buttons cleanly in 480×272)
    let btn_x = 18.0;
    let btn_w = 172.0;
    let btn_h = if view.items.len() >= 8 { 22.0 } else { 25.0 };
    let gap = if view.items.len() >= 8 { 3.8 } else { 5.0 };
    let start_y = if view.items.len() >= 8 { 33.0 } else { 36.0 };

    let mut hits = Vec::with_capacity(view.items.len());
    for (row, item) in view.items.iter().enumerate() {
        let y = start_y + row as f32 * (btn_h + gap);
        let rect = [btn_x, y, btn_w, btn_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });

        let (bg, border, text_col) = if !item.enabled {
            (
                [0.06, 0.08, 0.13, 0.64],
                [0.34, 0.40, 0.50, 0.55],
                [0.64, 0.70, 0.80, 0.92],
            )
        } else if item.selected {
            (
                [0.14, 0.28, 0.50, 0.94],
                [0.64, 0.92, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.05, 0.09, 0.17, 0.84],
                [0.46, 0.60, 0.80, 0.72],
                [0.92, 0.95, 1.0, 0.96],
            )
        };

        push_panel_box(
            out,
            rect,
            bg,
            border,
            0.9,
            if item.enabled { 0.24 } else { 0.0 },
            item.enabled,
        );
        if item.selected && item.enabled {
            out.push(QuadCommand::solid_hud(
                [btn_x, y, 3.5, btn_h],
                [0.48, 0.92, 1.0, 1.0],
            ));
        }
        let lbl_fit = atlas.truncate_plain_text(item.label, btn_w - 20.0, 9.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &lbl_fit,
            btn_x + 11.0,
            y + (btn_h - 10.0) * 0.5,
            9.2,
            viewport_scale,
            text_col,
            item.enabled,
        );
    }

    // 5. Sleek dark translucent footer bar behind controls hint
    let fy = VIRTUAL_HEIGHT - footer_h;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, footer_h],
        [0.03, 0.05, 0.10, 0.82],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 0.8],
        [0.48, 0.72, 0.96, 0.36],
    ));
    let hint_fit =
        atlas.truncate_plain_text(view.footer_hint, VIRTUAL_WIDTH - 24.0, 7.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &hint_fit,
        12.0,
        fy + 4.0,
        7.2,
        viewport_scale,
        [0.80, 0.88, 0.98, 0.94],
        true,
    );

    hits
}

/// Emits a centered modal confirmation dialog with keyboard/pointer selection highlight.
pub fn push_confirm_dialog_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ConfirmDialogView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.01, 0.02, 0.05, 0.64],
    ));

    let card_w = 276.0;
    let msg_lines = atlas.wrap_lines(view.message, card_w - 28.0, 8.6, viewport_scale);
    let shown_lines = msg_lines.len().clamp(1, 4);
    let card_h = 68.0 + shown_lines as f32 * 12.5;
    let card_x = (VIRTUAL_WIDTH - card_w) * 0.5;
    let card_y = (VIRTUAL_HEIGHT - card_h) * 0.5;

    let accent = if view.destructive {
        [1.0, 0.46, 0.42, 0.95]
    } else {
        [0.54, 0.84, 1.0, 0.95]
    };
    push_panel_box(
        out,
        [card_x, card_y, card_w, card_h],
        [0.05, 0.08, 0.14, 0.96],
        accent,
        1.1,
        0.44,
        true,
    );
    out.push(QuadCommand::solid_hud(
        [card_x, card_y, card_w, 20.0],
        if view.destructive {
            [0.24, 0.08, 0.09, 0.96]
        } else {
            [0.09, 0.16, 0.28, 0.96]
        },
    ));
    let title_fit = atlas.truncate_plain_text(view.title, card_w - 24.0, 9.4, viewport_scale);
    atlas.push_plain_text(
        out,
        &title_fit,
        card_x + 12.0,
        card_y + 5.0,
        9.4,
        viewport_scale,
        [1.0, 0.97, 0.92, 1.0],
        true,
    );

    let mut my = card_y + 28.0;
    for line in msg_lines.iter().take(4) {
        atlas.push_plain_text(
            out,
            line,
            card_x + 14.0,
            my,
            8.6,
            viewport_scale,
            [0.90, 0.94, 1.0, 0.96],
            false,
        );
        my += 12.5;
    }

    let btn_w = 104.0;
    let btn_h = 22.0;
    let btn_y = card_y + card_h - btn_h - 10.0;
    let cancel_rect = [card_x + 22.0, btn_y, btn_w, btn_h];
    let ok_rect = [card_x + card_w - btn_w - 22.0, btn_y, btn_w, btn_h];

    let cancel_selected = !view.selected_confirm;
    let (c_fill, c_border) = if cancel_selected {
        ([0.14, 0.26, 0.44, 0.96], [0.62, 0.90, 1.0, 1.0])
    } else {
        ([0.08, 0.11, 0.18, 0.88], [0.40, 0.50, 0.66, 0.72])
    };
    push_panel_box(out, cancel_rect, c_fill, c_border, 0.9, 0.20, true);
    let c_fit = atlas.truncate_plain_text(view.cancel_label, btn_w - 14.0, 8.6, viewport_scale);
    let c_tw = atlas.measure_plain_width(&c_fit, 8.6, viewport_scale);
    atlas.push_plain_text(
        out,
        &c_fit,
        cancel_rect[0] + (btn_w - c_tw) * 0.5,
        btn_y + 5.8,
        8.6,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );

    let (o_fill, o_border) = if view.selected_confirm {
        if view.destructive {
            ([0.44, 0.14, 0.14, 0.96], [1.0, 0.56, 0.50, 1.0])
        } else {
            ([0.16, 0.34, 0.54, 0.96], [0.64, 0.92, 1.0, 1.0])
        }
    } else if view.destructive {
        ([0.18, 0.08, 0.09, 0.88], [0.68, 0.36, 0.34, 0.76])
    } else {
        ([0.08, 0.13, 0.22, 0.88], [0.42, 0.58, 0.78, 0.72])
    };
    push_panel_box(out, ok_rect, o_fill, o_border, 0.9, 0.20, true);
    let o_fit = atlas.truncate_plain_text(view.confirm_label, btn_w - 14.0, 8.6, viewport_scale);
    let o_tw = atlas.measure_plain_width(&o_fit, 8.6, viewport_scale);
    atlas.push_plain_text(
        out,
        &o_fit,
        ok_rect[0] + (btn_w - o_tw) * 0.5,
        btn_y + 5.8,
        8.6,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );

    vec![
        UiHitRect {
            index: HIT_CONFIRM_CANCEL,
            rect: cancel_rect,
        },
        UiHitRect {
            index: HIT_CONFIRM_OK,
            rect: ok_rect,
        },
    ]
}

/// Emits the shared native Save Slot / Load Slot overlay (backward-compatible wrapper around
/// [`push_save_load_slot_overlay_v2`]).
#[allow(clippy::too_many_arguments)]
pub fn push_save_load_slot_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    is_save_mode: bool,
    can_toggle_mode: bool,
    rows: &[LoadSlotRowView<'_>],
    page: usize,
    total_pages: usize,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_save_load_slot_overlay_v2(
        out,
        atlas,
        is_save_mode,
        can_toggle_mode,
        rows,
        &[],
        page,
        total_pages,
        viewport_scale,
    )
}

/// Emits the Save/Load Slot overlay with live thumbnail cards, width-measured truncation,
/// optional `saved_at_label` timestamps, per-card delete pill buttons (`HIT_DELETE_BASE + index`),
/// and page indicator pills.
#[allow(clippy::too_many_arguments)]
pub fn push_save_load_slot_overlay_v2(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    is_save_mode: bool,
    can_toggle_mode: bool,
    rows: &[LoadSlotRowView<'_>],
    extras: &[SaveSlotCardExtras<'_>],
    page: usize,
    total_pages: usize,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.09, 0.95],
    ));
    let mut hits = Vec::new();
    let header_title = if is_save_mode {
        "SAVE GAME SLOTS"
    } else {
        "LOAD GAME SLOTS"
    };
    let subtitle = if is_save_mode {
        "Arrows/Click: Select  |  Enter: Save Slot"
    } else {
        "Arrows/Click: Select  |  Enter: Load Slot"
    };
    push_overlay_header(
        out,
        atlas,
        header_title,
        subtitle,
        viewport_scale,
        &mut hits,
    );

    // Optional Save <-> Load mode toggle button in header (when opened during gameplay)
    if can_toggle_mode {
        let toggle_rect = [VIRTUAL_WIDTH - 134.0, 3.0, 74.0, 15.0];
        hits.push(UiHitRect {
            index: HIT_ACTION_A,
            rect: toggle_rect,
        });
        let (tbg, tborder, tlbl) = if is_save_mode {
            (
                [0.14, 0.30, 0.46, 0.95],
                [0.56, 0.90, 1.0, 1.0],
                "MODE: LOAD",
            )
        } else {
            (
                [0.32, 0.22, 0.10, 0.95],
                [1.0, 0.78, 0.42, 1.0],
                "MODE: SAVE",
            )
        };
        push_panel_box(out, toggle_rect, tbg, tborder, 0.7, 0.0, true);
        atlas.push_plain_text(
            out,
            tlbl,
            toggle_rect[0] + 9.0,
            toggle_rect[1] + 3.5,
            7.2,
            viewport_scale,
            [1.0, 0.98, 0.95, 1.0],
            true,
        );
    }

    // 2 columns × 3 rows of rich thumbnail slot cards (`226 × 68` virtual pixels each)
    let cols = 2usize;
    let card_w = 226.0;
    let card_h = 68.0;
    let gap_x = 8.0;
    let gap_y = 5.0;
    let start_x = 10.0;
    let start_y = 27.0;

    for (slot_pos, r) in rows.iter().take(6).enumerate() {
        let extra = extras.get(slot_pos).copied().unwrap_or_default();
        let col_idx = slot_pos % cols;
        let row_idx = slot_pos / cols;
        let x = start_x + col_idx as f32 * (card_w + gap_x);
        let y = start_y + row_idx as f32 * (card_h + gap_y);
        let rect = [x, y, card_w, card_h];

        let (bg, border, title_col) = if r.selected {
            if is_save_mode {
                (
                    [0.24, 0.18, 0.10, 0.96],
                    [1.0, 0.80, 0.44, 1.0],
                    [1.0, 0.98, 0.90, 1.0],
                )
            } else {
                (
                    [0.14, 0.26, 0.44, 0.96],
                    [0.58, 0.90, 1.0, 1.0],
                    [1.0, 1.0, 1.0, 1.0],
                )
            }
        } else if !r.populated {
            (
                [0.05, 0.07, 0.11, 0.78],
                [0.28, 0.32, 0.40, 0.55],
                [0.58, 0.62, 0.70, 0.76],
            )
        } else {
            (
                [0.07, 0.10, 0.18, 0.90],
                [0.42, 0.56, 0.74, 0.76],
                [0.94, 0.96, 1.0, 0.96],
            )
        };

        push_panel_box(out, rect, bg, border, 0.9, 0.22, true);

        // Push delete pill hit rect BEFORE the card rect so forward `.find()` prioritizes delete.
        if r.populated && extra.allow_delete {
            let del_rect = [x + card_w - 24.0, y + card_h - 15.0, 20.0, 11.5];
            hits.push(UiHitRect {
                index: HIT_DELETE_BASE + r.index,
                rect: del_rect,
            });
            push_panel_box(
                out,
                del_rect,
                [0.28, 0.09, 0.11, 0.94],
                [0.92, 0.44, 0.42, 0.85],
                0.6,
                0.0,
                false,
            );
            atlas.push_plain_text(
                out,
                "DEL",
                del_rect[0] + 3.0,
                del_rect[1] + 2.2,
                6.2,
                viewport_scale,
                [1.0, 0.86, 0.84, 1.0],
                false,
            );
        }
        hits.push(UiHitRect {
            index: r.index,
            rect,
        });

        // Left: 16:9 live thumbnail box (`96 × 54`)
        let tx = x + 5.0;
        let ty = y + 7.0;
        let tw = 96.0;
        let th = 54.0;
        if r.populated {
            if let Some(tex_key) = r.thumb_tex_key {
                out.push(QuadCommand::textured_hud(
                    tex_key,
                    [tx, ty, tw, th],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            } else {
                out.push(QuadCommand::solid_hud(
                    [tx, ty, tw, th],
                    [0.09, 0.13, 0.22, 0.96],
                ));
                atlas.push_plain_text(
                    out,
                    "NO PREVIEW",
                    tx + 20.0,
                    ty + 22.0,
                    7.2,
                    viewport_scale,
                    [0.64, 0.74, 0.88, 0.85],
                    true,
                );
            }
        } else {
            out.push(QuadCommand::solid_hud(
                [tx, ty, tw, th],
                [0.04, 0.05, 0.09, 0.96],
            ));
            atlas.push_plain_text(
                out,
                if is_save_mode {
                    "EMPTY (SAVE)"
                } else {
                    "EMPTY"
                },
                tx + if is_save_mode { 15.0 } else { 32.0 },
                ty + 22.0,
                7.2,
                viewport_scale,
                [0.46, 0.52, 0.62, 0.80],
                true,
            );
        }
        push_border_frame(out, [tx, ty, tw, th], 0.8, [0.46, 0.58, 0.76, 0.80]);

        // Right: Slot header, Disc ID, Chapter + Play Time, Preview, optional timestamp
        let rx = tx + tw + 6.0;
        let right_w = (x + card_w - rx - 5.0).max(40.0);
        let label_fit = atlas.truncate_plain_text(r.label, right_w - 48.0, 8.0, viewport_scale);
        atlas.push_plain_text(
            out,
            &label_fit,
            rx,
            y + 5.5,
            8.0,
            viewport_scale,
            if is_save_mode && r.selected {
                [1.0, 0.86, 0.52, 1.0]
            } else {
                [
                    0.68,
                    0.90,
                    1.0,
                    if r.populated || is_save_mode {
                        1.0
                    } else {
                        0.6
                    },
                ]
            },
            true,
        );

        if r.populated {
            if !r.disc_id.is_empty() {
                let disc_fit = atlas.truncate_plain_text(r.disc_id, 52.0, 6.6, viewport_scale);
                let dw = atlas.measure_plain_width(&disc_fit, 6.6, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &disc_fit,
                    x + card_w - dw - 5.0,
                    y + 6.2,
                    6.6,
                    viewport_scale,
                    [0.72, 0.84, 0.96, 0.92],
                    false,
                );
            }

            let meta_line = if !r.chapter_title.is_empty() && !r.play_time.is_empty() {
                format!("{} • {}", r.chapter_title, r.play_time)
            } else if !r.chapter_title.is_empty() {
                r.chapter_title.to_string()
            } else if !r.play_time.is_empty() {
                format!("Time {}", r.play_time)
            } else {
                r.summary.to_string()
            };
            let meta_fit = atlas.truncate_plain_text(&meta_line, right_w, 7.0, viewport_scale);
            atlas.push_plain_text(
                out,
                &meta_fit,
                rx,
                y + 18.0,
                7.0,
                viewport_scale,
                [0.78, 0.92, 0.86, 0.95],
                false,
            );

            let preview_src = if !r.dialogue_preview.is_empty() {
                r.dialogue_preview
            } else {
                r.summary
            };
            let wrapped_prev = atlas.wrap_lines(preview_src, right_w, 7.0, viewport_scale);
            if let Some(l1) = wrapped_prev.first() {
                atlas.push_plain_text(out, l1, rx, y + 30.0, 7.0, viewport_scale, title_col, false);
            }
            if wrapped_prev.len() > 1 {
                let l2_raw = wrapped_prev[1..].join(" ");
                let l2_w = if extra.allow_delete && extra.saved_at_label.is_empty() {
                    right_w - 24.0
                } else {
                    right_w
                };
                let l2 = atlas.truncate_plain_text(&l2_raw, l2_w, 7.0, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &l2,
                    rx,
                    y + 41.0,
                    7.0,
                    viewport_scale,
                    title_col,
                    false,
                );
            }
            if !extra.saved_at_label.is_empty() {
                let stamp_w = if extra.allow_delete {
                    right_w - 24.0
                } else {
                    right_w
                };
                let stamp =
                    atlas.truncate_plain_text(extra.saved_at_label, stamp_w, 6.2, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &stamp,
                    rx,
                    y + 53.5,
                    6.2,
                    viewport_scale,
                    [0.64, 0.76, 0.90, 0.88],
                    false,
                );
            }
        } else {
            atlas.push_plain_text(
                out,
                if is_save_mode {
                    "Click or Enter to save here"
                } else {
                    "(Empty slot)"
                },
                rx,
                y + 26.0,
                7.2,
                viewport_scale,
                [0.52, 0.58, 0.68, 0.78],
                false,
            );
        }
    }

    // Bottom pagination & navigation footer with page pills (no developer dimensions jargon)
    let fy = VIRTUAL_HEIGHT - 22.0;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 22.0],
        [0.05, 0.08, 0.15, 0.95],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 0.9],
        [0.44, 0.70, 0.96, 0.55],
    ));
    let total_p = total_pages.max(1);
    let page_txt = format!("Page {}/{}  |  Esc: Back", page + 1, total_p);
    atlas.push_plain_text(
        out,
        &page_txt,
        12.0,
        fy + 6.0,
        7.4,
        viewport_scale,
        [0.78, 0.88, 0.98, 0.94],
        true,
    );

    // Compact page indicator dots/pills centered in footer
    if total_p > 1 {
        let dot_count = total_p.min(10);
        let dot_w = 10.0;
        let dot_gap = 4.0;
        let total_dw = dot_count as f32 * dot_w + (dot_count - 1) as f32 * dot_gap;
        let mut dx = (VIRTUAL_WIDTH - total_dw) * 0.5;
        for p_idx in 0..dot_count {
            let active = p_idx == page;
            out.push(QuadCommand::solid_hud(
                [dx, fy + 8.0, dot_w, 5.5],
                if active {
                    [0.56, 0.90, 1.0, 1.0]
                } else {
                    [0.24, 0.32, 0.46, 0.85]
                },
            ));
            dx += dot_w + dot_gap;
        }

        for (hit_id, lbl, bx) in [
            (HIT_ACTION_B, "◀ PREV", VIRTUAL_WIDTH - 122.0),
            (HIT_ACTION_C, "NEXT ▶", VIRTUAL_WIDTH - 64.0),
        ] {
            let brect = [bx, fy + 3.0, 54.0, 16.0];
            hits.push(UiHitRect {
                index: hit_id,
                rect: brect,
            });
            push_panel_box(
                out,
                brect,
                [0.10, 0.16, 0.28, 0.94],
                [0.52, 0.78, 1.0, 0.85],
                0.7,
                0.0,
                true,
            );
            atlas.push_plain_text(
                out,
                lbl,
                bx + 8.0,
                fy + 6.5,
                7.2,
                viewport_scale,
                [1.0, 1.0, 1.0, 1.0],
                true,
            );
        }
    }

    hits
}

/// Emits the native Load Slot overlay (`Quick Save` + numbered slots), delegating to
/// [`push_save_load_slot_overlay_ui`].
pub fn push_load_slot_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rows: &[LoadSlotRowView<'_>],
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_save_load_slot_overlay_ui(out, atlas, false, false, rows, 0, 1, viewport_scale)
}

/// Emits the interactive **Route Flowchart** graph overlay in virtual `480×272` space with
/// node cards, directed edge connectors, lock badges, and bottom jump details.
pub fn push_flowchart_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &FlowchartOverlayView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.08, 0.96],
    ));

    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        view.header_title,
        view.progress_label,
        viewport_scale,
        &mut hits,
    );

    // Graph canvas area: backdrop y in [26.0 .. 222.0], x in [8.0 .. 472.0].
    // Reserve right-edge margin (canvas_right = 462.0) for 6px clearance before vertical scrollbar
    // at x = 468..471, and bottom margin above the horizontal scrollbar at y = 217.5..220.5.
    let canvas_x = 8.0;
    let canvas_y = 26.0;
    let canvas_w = VIRTUAL_WIDTH - 16.0;
    let canvas_h = 196.0;
    let canvas_left = canvas_x;
    let canvas_top = canvas_y;
    let canvas_right = 462.0;
    let canvas_bottom = canvas_y + canvas_h - 8.0;
    let clip_w = canvas_right - canvas_left;
    let clip_h = canvas_bottom - canvas_top;
    out.push(QuadCommand::solid_hud(
        [canvas_x, canvas_y, canvas_w, canvas_h],
        [0.04, 0.06, 0.11, 0.95],
    ));

    let node_w = 104.0;
    let node_h = 30.0;
    let col_pitch = 124.0;
    let row_pitch = 38.0;
    let pad_x = canvas_x + 12.0;
    let pad_y = canvas_y + 10.0;

    let node_pos = |col: usize, row: usize| -> (f32, f32) {
        (
            pad_x + col as f32 * col_pitch - view.scroll_x,
            pad_y + row as f32 * row_pitch - view.scroll_y,
        )
    };

    // 1. Draw orthogonal connector lines between connected visible nodes
    for edge in view.edges {
        let (Some(a), Some(b)) = (view.nodes.get(edge.from_idx), view.nodes.get(edge.to_idx))
        else {
            continue;
        };
        let (ax, ay) = node_pos(a.column, a.row);
        let (bx, by) = node_pos(b.column, b.row);
        let x1 = ax + node_w;
        let y1 = ay + node_h * 0.5;
        let x2 = bx;
        let y2 = by + node_h * 0.5;

        // Skip connectors wholly outside the clipped inner canvas region
        let min_x = x1.min(x2);
        let max_x = x1.max(x2);
        let min_y = y1.min(y2);
        let max_y = y1.max(y2);
        if max_x < canvas_left
            || min_x > canvas_right
            || max_y < canvas_top
            || min_y > canvas_bottom
        {
            continue;
        }

        let col = if a.selected || b.selected {
            [0.52, 0.90, 1.0, 0.92]
        } else if a.unlocked && b.unlocked {
            [0.45, 0.68, 0.92, 0.65]
        } else {
            [0.32, 0.36, 0.46, 0.45]
        };

        let mid_x = ((x1 + x2) * 0.5).clamp(canvas_left, canvas_right);
        push_clipped_hline(
            out,
            x1,
            mid_x,
            y1,
            1.5,
            canvas_left,
            canvas_top,
            clip_w,
            clip_h,
            col,
        );
        push_clipped_vline(
            out,
            mid_x,
            y1,
            y2,
            1.5,
            canvas_left,
            canvas_top,
            clip_w,
            clip_h,
            col,
        );
        push_clipped_hline(
            out,
            mid_x,
            x2,
            y2,
            1.5,
            canvas_left,
            canvas_top,
            clip_w,
            clip_h,
            col,
        );
    }

    // 2. Draw visible node cards with canvas-edge clipping tolerance and collect hit-test rects
    let border_t = 0.9;
    for n in view.nodes {
        let (nx, ny) = node_pos(n.column, n.row);
        if nx + node_w <= canvas_left
            || nx >= canvas_right - 16.0
            || ny + node_h <= canvas_top
            || ny >= canvas_bottom
        {
            continue;
        }
        let cx0 = nx.max(canvas_left);
        let cy0 = ny.max(canvas_top);
        let cx1 = (nx + node_w).min(canvas_right - border_t);
        let cy1 = (ny + node_h).min(canvas_bottom - border_t);
        if cx1 <= cx0 || cy1 <= cy0 {
            continue;
        }
        let clipped_rect = [cx0, cy0, cx1 - cx0, cy1 - cy0];
        hits.push(UiHitRect {
            index: n.index,
            rect: clipped_rect,
        });

        let [ar, ag, ab] = n.accent_rgb;
        let (bg, border, title_col) = if n.selected {
            (
                [0.15, 0.28, 0.46, 0.98],
                [0.68, 0.94, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else if n.unlocked {
            (
                [0.08, 0.12, 0.20, 0.92],
                [ar, ag, ab, 0.85],
                [0.94, 0.97, 1.0, 0.96],
            )
        } else {
            (
                [0.06, 0.07, 0.11, 0.82],
                [0.32, 0.36, 0.44, 0.58],
                [0.56, 0.60, 0.68, 0.72],
            )
        };

        push_panel_box(out, clipped_rect, bg, border, border_t, 0.0, false);
        if nx >= canvas_left - 1.0 {
            out.push(QuadCommand::solid_hud(
                [cx0, cy0, 3.0_f32.min(cx1 - cx0), cy1 - cy0],
                [ar, ag, ab, if n.unlocked { 0.95 } else { 0.40 }],
            ));
        }

        // Only draw card text when its line fits cleanly inside the clamped card width
        let badge = if !n.unlocked {
            "LOCKED"
        } else if n.visited {
            n.kind_tag
        } else {
            "OPEN"
        };
        let text_avail_w = (cx1 - 4.0 - (nx + 6.0)).max(0.0);
        if text_avail_w > 18.0 && nx + 6.0 >= canvas_left {
            if ny + 2.5 >= canvas_top && ny + 11.0 <= canvas_bottom - border_t {
                let top_meta = format!("{} • {}", n.id, badge);
                let top_fit =
                    atlas.truncate_plain_text(&top_meta, text_avail_w, 6.8, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &top_fit,
                    nx + 6.0,
                    ny + 3.0,
                    6.8,
                    viewport_scale,
                    [ar.max(0.55), ag.max(0.55), ab.max(0.55), 0.95],
                    false,
                );
            }
            if ny + 14.0 >= canvas_top && ny + 24.0 <= canvas_bottom - border_t {
                let lbl = if n.unlocked { n.title } else { "???" };
                let lbl_fit = atlas.truncate_plain_text(lbl, text_avail_w, 7.8, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &lbl_fit,
                    nx + 6.0,
                    ny + 14.5,
                    7.8,
                    viewport_scale,
                    title_col,
                    true,
                );
            }
        }
    }

    // Horizontal & vertical scroll indicator bars inside flowchart canvas
    let max_col = view.nodes.iter().map(|n| n.column).max().unwrap_or(0);
    let max_row = view.nodes.iter().map(|n| n.row).max().unwrap_or(0);
    let content_w = (max_col + 1) as f32 * col_pitch + 24.0;
    let content_h = (max_row + 1) as f32 * row_pitch + 20.0;
    if content_w > canvas_w {
        let track_w = canvas_w - 14.0;
        let tx = canvas_x + 4.0;
        let ty = canvas_y + canvas_h - 4.5;
        out.push(QuadCommand::solid_hud(
            [tx, ty, track_w, 3.0],
            [0.12, 0.16, 0.24, 0.85],
        ));
        let thumb_w = (track_w * (canvas_w / content_w)).clamp(20.0, track_w);
        let frac = (view.scroll_x / (content_w - canvas_w).max(1.0)).clamp(0.0, 1.0);
        out.push(QuadCommand::solid_hud(
            [tx + frac * (track_w - thumb_w), ty, thumb_w, 3.0],
            [0.52, 0.82, 1.0, 0.90],
        ));
    }
    if content_h > canvas_h {
        let track_h = canvas_h - 12.0;
        let tx = canvas_x + canvas_w - 4.0;
        let ty = canvas_y + 4.0;
        out.push(QuadCommand::solid_hud(
            [tx, ty, 3.0, track_h],
            [0.12, 0.16, 0.24, 0.85],
        ));
        let thumb_h = (track_h * (canvas_h / content_h)).clamp(18.0, track_h);
        let frac = (view.scroll_y / (content_h - canvas_h).max(1.0)).clamp(0.0, 1.0);
        out.push(QuadCommand::solid_hud(
            [tx, ty + frac * (track_h - thumb_h), 3.0, thumb_h],
            [0.52, 0.82, 1.0, 0.90],
        ));
    }

    // 3. Bottom detail bar for the highlighted node
    let foot_y = 226.0;
    out.push(QuadCommand::solid_hud(
        [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 40.0],
        [0.07, 0.10, 0.18, 0.96],
    ));
    out.push(QuadCommand::solid_hud(
        [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 1.2],
        [0.48, 0.74, 0.98, 0.72],
    ));
    let dt_fit = atlas.truncate_plain_text(
        view.selected_detail_title,
        VIRTUAL_WIDTH - 122.0,
        9.0,
        viewport_scale,
    );
    atlas.push_plain_text(
        out,
        &dt_fit,
        16.0,
        foot_y + 5.0,
        9.0,
        viewport_scale,
        [1.0, 0.98, 0.90, 1.0],
        true,
    );
    let dm_fit = atlas.truncate_plain_text(
        view.selected_detail_meta,
        VIRTUAL_WIDTH - 122.0,
        7.5,
        viewport_scale,
    );
    atlas.push_plain_text(
        out,
        &dm_fit,
        16.0,
        foot_y + 20.0,
        7.5,
        viewport_scale,
        [0.75, 0.85, 0.96, 0.92],
        false,
    );

    // Jump action button in bottom-right of detail bar
    let jbtn = [VIRTUAL_WIDTH - 96.0, foot_y + 9.0, 82.0, 22.0];
    hits.push(UiHitRect {
        index: HIT_ACTION_A,
        rect: jbtn,
    });
    let (jbg, jborder, jlbl) = if view.selected_unlocked {
        ([0.16, 0.36, 0.56, 0.95], [0.58, 0.92, 1.0, 1.0], "JUMP ▶")
    } else {
        ([0.12, 0.12, 0.16, 0.78], [0.42, 0.42, 0.50, 0.65], "LOCKED")
    };
    push_panel_box(out, jbtn, jbg, jborder, 0.9, 0.20, true);
    atlas.push_plain_text(
        out,
        jlbl,
        jbtn[0] + 18.0,
        jbtn[1] + 6.0,
        8.6,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );

    hits
}

/// Emits the top tab strip & shell chrome shared across all Extras / Gallery Hub tabs.
pub fn push_gallery_header_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_gallery_header_inner(out, atlas, tabs, status_right, viewport_scale, true)
}

/// Same as [`push_gallery_header_ui`], without painting an opaque full-screen backdrop so live
/// 3D scenes rendered behind the HUD (such as the Gen 3.0 Free Photo Studio) remain unobstructed.
pub fn push_gallery_header_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_gallery_header_inner(out, atlas, tabs, status_right, viewport_scale, false)
}

fn push_gallery_header_inner(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
    draw_backdrop: bool,
) -> Vec<UiHitRect> {
    if draw_backdrop {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.03, 0.04, 0.09, 0.96],
        ));
    } else {
        // Subtle top gradient strip for readability over bright 3D stages
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 45.0],
            [0.03, 0.04, 0.09, 0.62],
        ));
    }
    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        "EXTRAS / GALLERY HUB",
        status_right,
        viewport_scale,
        &mut hits,
    );

    // Tab strip at y = 25 (compact spacing when 5+ tabs are present so all tabs fit inside 480px)
    let compact = tabs.len() >= 5;
    let font_size = if compact { 7.3 } else { 8.0 };
    let pad_x = if compact { 11.0 } else { 16.0 };
    let min_w = if compact { 56.0 } else { 66.0 };
    let gap = if compact { 4.0 } else { 5.0 };
    let mut tx = 10.0;
    let ty = 25.0;
    let th = 18.0;
    for (i, &(label, active)) in tabs.iter().enumerate() {
        let tw = (atlas.measure_plain_width(label, font_size, viewport_scale) + pad_x).max(min_w);
        let rect = [tx, ty, tw, th];
        hits.push(UiHitRect {
            index: HIT_TAB_BASE + i,
            rect,
        });
        let (bg, border, col) = if active {
            (
                [0.16, 0.30, 0.50, 0.96],
                [0.58, 0.90, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.07, 0.10, 0.17, 0.86],
                [0.38, 0.48, 0.64, 0.65],
                [0.76, 0.84, 0.94, 0.90],
            )
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, active);
        if active {
            out.push(QuadCommand::solid_hud(
                [rect[0] + 3.0, rect[1] + rect[3] - 1.8, rect[2] - 6.0, 1.4],
                [0.54, 0.92, 1.0, 1.0],
            ));
        }
        atlas.push_plain_text(
            out,
            label,
            tx + (pad_x * 0.5),
            ty + if compact { 5.0 } else { 4.5 },
            font_size,
            viewport_scale,
            col,
            true,
        );
        tx += tw + gap;
    }

    hits
}

/// Emits the CG Gallery 3×3 thumbnail grid (inside Gallery Hub) and appends hit rects.
pub fn push_cg_gallery_grid_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    cards: &[CgCardView<'_>],
    page_label: &str,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let cols = 3usize;
    let card_w = 146.0;
    let card_h = 62.0;
    let gap_x = 8.0;
    let gap_y = 6.0;
    let start_x = 13.0;
    let start_y = 49.0;

    for (slot, card) in cards.iter().take(9).enumerate() {
        let r = slot / cols;
        let c = slot % cols;
        let x = start_x + c as f32 * (card_w + gap_x);
        let y = start_y + r as f32 * (card_h + gap_y);
        let rect = [x, y, card_w, card_h];
        hits.push(UiHitRect {
            index: card.index,
            rect,
        });

        let border = if card.selected {
            [0.64, 0.94, 1.0, 1.0]
        } else if card.unlocked {
            [0.44, 0.60, 0.82, 0.78]
        } else {
            [0.28, 0.32, 0.40, 0.55]
        };
        push_panel_box(
            out,
            rect,
            [0.06, 0.09, 0.16, 0.94],
            border,
            0.9,
            0.18,
            false,
        );

        if card.unlocked {
            if let Some(tex) = card.thumb_tex_key {
                out.push(QuadCommand::textured_hud(
                    tex,
                    [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            } else {
                out.push(QuadCommand::solid_hud(
                    [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                    [0.10, 0.16, 0.28, 0.92],
                ));
                atlas.push_plain_text(
                    out,
                    &format!("CG #{:02}", card.index + 1),
                    x + 48.0,
                    y + 18.0,
                    9.0,
                    viewport_scale,
                    [0.72, 0.88, 1.0, 0.9],
                    true,
                );
            }
        } else {
            out.push(QuadCommand::solid_hud(
                [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                [0.05, 0.06, 0.10, 0.95],
            ));
            atlas.push_plain_text(
                out,
                "LOCKED",
                x + 50.0,
                y + 18.0,
                8.4,
                viewport_scale,
                [0.48, 0.52, 0.62, 0.85],
                true,
            );
        }

        // Caption strip at bottom of card
        out.push(QuadCommand::solid_hud(
            [x, y + card_h - 15.0, card_w, 15.0],
            [0.04, 0.06, 0.12, 0.92],
        ));
        let lbl = if card.unlocked { card.title } else { "???" };
        let max_w = if card.variant_count > 1 {
            card_w - 28.0
        } else {
            card_w - 10.0
        };
        let fit = atlas.truncate_plain_text(lbl, max_w, 7.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &fit,
            x + 4.0,
            y + card_h - 12.5,
            7.2,
            viewport_scale,
            [0.94, 0.96, 1.0, 0.95],
            false,
        );
        if card.variant_count > 1 {
            let vbadge = format!("x{}", card.variant_count);
            atlas.push_plain_text(
                out,
                &vbadge,
                x + card_w - 18.0,
                y + card_h - 12.5,
                7.0,
                viewport_scale,
                [0.64, 0.88, 1.0, 0.92],
                false,
            );
        }
    }

    // Bottom page & navigation footer
    atlas.push_plain_text(
        out,
        page_label,
        14.0,
        VIRTUAL_HEIGHT - 14.0,
        7.5,
        viewport_scale,
        [0.74, 0.84, 0.96, 0.92],
        true,
    );
}

/// Emits full-screen CG viewer inside the Gallery Hub.
pub fn push_cg_fullscreen_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &CgFullscreenView<'_>,
    viewport_scale: f32,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.02, 0.04, 1.0],
    ));
    if let Some(tex) = view.tex_key {
        out.push(QuadCommand::textured_hud(
            tex,
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [1.0, 1.0, 1.0, 1.0],
        ));
    }
    // Subtle translucent bottom caption bar
    out.push(QuadCommand::solid_hud(
        [0.0, VIRTUAL_HEIGHT - 22.0, VIRTUAL_WIDTH, 22.0],
        [0.03, 0.05, 0.10, 0.78],
    ));
    let audio_hint = if view.has_linked_audio {
        " | Space: Play Commentary/Voice"
    } else {
        ""
    };
    let bar = format!(
        "{}  [{}/{}]  —  Left/Right: Variant{}  |  Esc: Grid",
        view.title,
        view.variant_index + 1,
        view.variant_count.max(1),
        audio_hint
    );
    atlas.push_plain_text(
        out,
        &bar,
        10.0,
        VIRTUAL_HEIGHT - 16.0,
        7.8,
        viewport_scale,
        [0.96, 0.98, 1.0, 0.96],
        true,
    );
}

/// Emits the Music & Cast Commentary Player tab inside Gallery Hub (track list + live progress deck).
pub fn push_music_gallery_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    items: &[GalleryListItemView<'_>],
    deck: &MusicDeckView<'_>,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    // Sub-tab toggle: BGM vs Cast Commentary
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, (lbl, active, enabled)) in [
        ("BGM Tracks", !deck.showing_commentary, true),
        (
            "Cast Commentary",
            deck.showing_commentary,
            deck.has_commentary,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let w = (atlas.measure_plain_width(lbl, 7.6, viewport_scale) + 14.0).max(76.0);
        let rect = [sx, sy, w, 15.0];
        if enabled {
            hits.push(UiHitRect {
                index: HIT_SUBTAB_BASE + idx,
                rect,
            });
        }
        let (bg, border, col) = if !enabled {
            (
                [0.05, 0.06, 0.10, 0.5],
                [0.25, 0.28, 0.35, 0.45],
                [0.46, 0.50, 0.58, 0.6],
            )
        } else if active {
            (
                [0.18, 0.26, 0.44, 0.95],
                [0.60, 0.88, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.07, 0.09, 0.15, 0.86],
                [0.36, 0.45, 0.60, 0.65],
                [0.76, 0.82, 0.92, 0.9],
            )
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            sx + 7.0,
            sy + 3.2,
            7.6,
            viewport_scale,
            col,
            false,
        );
        sx += w + 6.0;
    }

    // Track rows (7 visible rows)
    let list_y = 68.0;
    let row_h = 19.0;
    let gap = 2.0;
    let list_w = if items.len() > 7 {
        VIRTUAL_WIDTH - 32.0
    } else {
        VIRTUAL_WIDTH - 24.0
    };
    if items.is_empty() {
        atlas.push_plain_text(
            out,
            "(No tracks in this bank)",
            18.0,
            list_y + 18.0,
            9.0,
            viewport_scale,
            [0.65, 0.72, 0.82, 0.85],
            true,
        );
    } else {
        for (slot, item) in items.iter().take(7).enumerate() {
            let y = list_y + slot as f32 * (row_h + gap);
            let rect = [12.0, y, list_w, row_h];
            hits.push(UiHitRect {
                index: item.index,
                rect,
            });
            let (bg, border, col) = if item.selected {
                (
                    [0.14, 0.26, 0.44, 0.95],
                    [0.58, 0.90, 1.0, 1.0],
                    [1.0, 1.0, 1.0, 1.0],
                )
            } else if item.active {
                (
                    [0.10, 0.22, 0.30, 0.90],
                    [0.46, 0.92, 0.72, 0.85],
                    [0.84, 1.0, 0.92, 1.0],
                )
            } else if !item.unlocked {
                (
                    [0.05, 0.06, 0.10, 0.72],
                    [0.26, 0.30, 0.38, 0.50],
                    [0.50, 0.54, 0.62, 0.70],
                )
            } else {
                (
                    [0.07, 0.09, 0.16, 0.86],
                    [0.36, 0.46, 0.64, 0.62],
                    [0.90, 0.94, 1.0, 0.94],
                )
            };
            push_panel_box(out, rect, bg, border, 0.7, 0.0, item.selected);
            let title = if item.unlocked {
                if item.active {
                    format!("♪ {}", item.primary)
                } else {
                    item.primary.to_string()
                }
            } else {
                format!("LOCKED — {}", item.secondary)
            };
            let fit = atlas.truncate_plain_text(&title, list_w - 110.0, 8.2, viewport_scale);
            atlas.push_plain_text(out, &fit, 20.0, y + 4.5, 8.2, viewport_scale, col, true);
            let sec_fit = atlas.truncate_plain_text(item.secondary, 84.0, 7.2, viewport_scale);
            atlas.push_plain_text(
                out,
                &sec_fit,
                12.0 + list_w - 90.0,
                y + 5.0,
                7.2,
                viewport_scale,
                [0.68, 0.78, 0.92, 0.88],
                false,
            );
        }
        if items.len() > 7 {
            let track_h = 7.0 * (row_h + gap) - gap;
            let tx = VIRTUAL_WIDTH - 14.0;
            out.push(QuadCommand::solid_hud(
                [tx, list_y, 3.5, track_h],
                [0.12, 0.16, 0.24, 0.85],
            ));
            let thumb_h = (track_h * (7.0 / items.len() as f32)).clamp(16.0, track_h);
            out.push(QuadCommand::solid_hud(
                [tx, list_y, 3.5, thumb_h],
                [0.52, 0.82, 1.0, 0.90],
            ));
        }
    }

    // Bottom transport deck with Loop toggle + live playback progress bar
    let deck_y = 219.0;
    out.push(QuadCommand::solid_hud(
        [10.0, deck_y, VIRTUAL_WIDTH - 20.0, 47.0],
        [0.06, 0.09, 0.17, 0.96],
    ));
    out.push(QuadCommand::solid_hud(
        [10.0, deck_y, VIRTUAL_WIDTH - 20.0, 1.2],
        [0.48, 0.78, 1.0, 0.75],
    ));

    let np_label = deck
        .now_playing_title
        .map(|t| {
            format!(
                "Now Playing: {t}  [{}]",
                deck.now_playing_bank.unwrap_or("")
            )
        })
        .unwrap_or_else(|| "Select a track and press Enter / Click to stream".into());
    let np_fit = atlas.truncate_plain_text(&np_label, VIRTUAL_WIDTH - 40.0, 8.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &np_fit,
        18.0,
        deck_y + 5.0,
        8.2,
        viewport_scale,
        [0.96, 0.98, 1.0, 1.0],
        true,
    );

    // Live progress bar
    let bar_x = 18.0;
    let bar_y = deck_y + 19.0;
    let bar_w = 270.0;
    let frac = if deck.duration_secs > 0.01 {
        (deck.elapsed_secs / deck.duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    out.push(QuadCommand::solid_hud(
        [bar_x, bar_y, bar_w, 5.0],
        [0.14, 0.18, 0.28, 0.95],
    ));
    out.push(QuadCommand::solid_hud(
        [bar_x, bar_y, bar_w * frac, 5.0],
        [0.42, 0.88, 1.0, 1.0],
    ));
    let time_str = format!(
        "{} / {}",
        format_mmss(deck.elapsed_secs),
        format_mmss(deck.duration_secs)
    );
    atlas.push_plain_text(
        out,
        &time_str,
        bar_x,
        bar_y + 9.0,
        7.4,
        viewport_scale,
        [0.74, 0.86, 0.98, 0.92],
        false,
    );

    // Transport buttons: Play/Pause, Stop, Loop
    let btns = [
        (
            HIT_ACTION_A,
            if deck.is_playing {
                "PAUSE"
            } else if deck.is_paused {
                "RESUME"
            } else {
                "PLAY"
            },
            deck.is_playing,
        ),
        (HIT_ACTION_B, "STOP", false),
        (
            HIT_ACTION_C,
            if deck.loop_enabled {
                "LOOP:ON"
            } else {
                "LOOP:OFF"
            },
            deck.loop_enabled,
        ),
    ];
    let mut bx = 304.0;
    for (hit_id, lbl, active) in btns {
        let bw = if hit_id == HIT_ACTION_C { 56.0 } else { 48.0 };
        let rect = [bx, deck_y + 18.0, bw, 20.0];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        let (bg, border) = if active {
            ([0.16, 0.34, 0.48, 0.95], [0.54, 0.92, 1.0, 1.0])
        } else {
            ([0.09, 0.12, 0.20, 0.90], [0.44, 0.56, 0.74, 0.78])
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            bx + 5.0,
            deck_y + 23.5,
            7.4,
            viewport_scale,
            [1.0, 1.0, 1.0, 1.0],
            true,
        );
        bx += bw + 4.0;
    }
}

/// Emits the Movie Theater cutscene list inside Gallery Hub.
pub fn push_movie_theater_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    items: &[GalleryListItemView<'_>],
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let start_y = 52.0;
    let row_h = 24.0;
    let gap = 3.0;
    if items.is_empty() {
        atlas.push_plain_text(
            out,
            "(No cutscene files found on disc)",
            18.0,
            start_y + 20.0,
            9.2,
            viewport_scale,
            [0.68, 0.74, 0.84, 0.88],
            true,
        );
        return;
    }
    let row_w = if items.len() > 7 {
        VIRTUAL_WIDTH - 36.0
    } else {
        VIRTUAL_WIDTH - 28.0
    };
    for (slot, item) in items.iter().take(7).enumerate() {
        let y = start_y + slot as f32 * (row_h + gap);
        let rect = [14.0, y, row_w, row_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });
        let (bg, border) = if item.selected {
            ([0.16, 0.28, 0.48, 0.96], [0.60, 0.92, 1.0, 1.0])
        } else {
            ([0.07, 0.10, 0.18, 0.88], [0.40, 0.52, 0.70, 0.70])
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, item.selected);
        let pri = atlas.truncate_plain_text(
            &format!("▶  {}", item.primary),
            row_w - 190.0,
            9.0,
            viewport_scale,
        );
        atlas.push_plain_text(
            out,
            &pri,
            24.0,
            y + 6.5,
            9.0,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        let sec = atlas.truncate_plain_text(item.secondary, 170.0, 7.6, viewport_scale);
        atlas.push_plain_text(
            out,
            &sec,
            14.0 + row_w - 178.0,
            y + 7.5,
            7.6,
            viewport_scale,
            [0.72, 0.86, 0.98, 0.92],
            false,
        );
    }
    if items.len() > 7 {
        let track_h = 7.0 * (row_h + gap) - gap;
        let tx = VIRTUAL_WIDTH - 14.0;
        out.push(QuadCommand::solid_hud(
            [tx, start_y, 3.5, track_h],
            [0.12, 0.16, 0.24, 0.85],
        ));
        let thumb_h = (track_h * (7.0 / items.len() as f32)).clamp(16.0, track_h);
        out.push(QuadCommand::solid_hud(
            [tx, start_y, 3.5, thumb_h],
            [0.52, 0.82, 1.0, 0.90],
        ));
    }
    atlas.push_plain_text(
        out,
        "Enter / Click: Play cutscene  |  Esc: Back",
        14.0,
        VIRTUAL_HEIGHT - 16.0,
        7.4,
        viewport_scale,
        [0.72, 0.82, 0.94, 0.88],
        true,
    );
}

/// Emits the Toradora Extras list view (`Card Album` or `Voice Gallery`) with right-hand preview card.
#[allow(clippy::too_many_arguments)]
pub fn push_toradora_extras_list_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    subtab_index: usize,
    items: &[GalleryListItemView<'_>],
    preview_tex_key: Option<&str>,
    preview_caption: &str,
    voice_rms: f32,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let subtabs = ["Card Album", "Voice Gallery", "Clock Mode"];
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, lbl) in subtabs.iter().enumerate() {
        let w = (atlas.measure_plain_width(lbl, 7.6, viewport_scale) + 14.0).max(84.0);
        let rect = [sx, sy, w, 15.0];
        hits.push(UiHitRect {
            index: HIT_SUBTAB_BASE + idx,
            rect,
        });
        let active = subtab_index == idx;
        let (bg, border) = if active {
            ([0.34, 0.18, 0.08, 0.96], [1.0, 0.74, 0.36, 1.0])
        } else {
            ([0.08, 0.09, 0.15, 0.86], [0.46, 0.42, 0.54, 0.65])
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            sx + 7.0,
            sy + 3.2,
            7.6,
            viewport_scale,
            [1.0, 0.95, 0.86, 1.0],
            false,
        );
        sx += w + 5.0;
    }

    // Left list (8 visible rows)
    let list_x = 12.0;
    let list_w = if items.len() > 8 { 208.0 } else { 216.0 };
    let list_y = 68.0;
    let row_h = 20.0;
    let gap = 2.5;
    for (slot, item) in items.iter().take(8).enumerate() {
        let y = list_y + slot as f32 * (row_h + gap);
        let rect = [list_x, y, list_w, row_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });
        let (bg, border) = if item.selected {
            ([0.32, 0.18, 0.10, 0.95], [1.0, 0.74, 0.38, 1.0])
        } else if item.active {
            ([0.14, 0.24, 0.34, 0.90], [0.56, 0.90, 1.0, 0.90])
        } else {
            ([0.07, 0.09, 0.16, 0.86], [0.38, 0.44, 0.58, 0.65])
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, item.selected);
        let fit = atlas.truncate_plain_text(item.primary, list_w - 14.0, 8.0, viewport_scale);
        atlas.push_plain_text(
            out,
            &fit,
            list_x + 7.0,
            y + 5.0,
            8.0,
            viewport_scale,
            [1.0, 0.97, 0.92, 1.0],
            true,
        );
    }
    if items.len() > 8 {
        let track_h = 8.0 * (row_h + gap) - gap;
        let tx = list_x + list_w + 4.0;
        out.push(QuadCommand::solid_hud(
            [tx, list_y, 3.5, track_h],
            [0.12, 0.14, 0.22, 0.85],
        ));
        let thumb_h = (track_h * (8.0 / items.len() as f32)).clamp(16.0, track_h);
        out.push(QuadCommand::solid_hud(
            [tx, list_y, 3.5, thumb_h],
            [1.0, 0.74, 0.38, 0.90],
        ));
    }

    // Right preview panel
    let px = 238.0;
    let py = 68.0;
    let pw = VIRTUAL_WIDTH - px - 12.0;
    let ph = 180.0;
    push_panel_box(
        out,
        [px, py, pw, ph],
        [0.05, 0.07, 0.12, 0.94],
        [0.90, 0.68, 0.36, 0.78],
        0.9,
        0.22,
        true,
    );

    if let Some(tex) = preview_tex_key {
        out.push(QuadCommand::textured_hud(
            tex,
            [px + 8.0, py + 8.0, pw - 16.0, ph - 36.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
    }

    let show_3d_controls = subtab_index == 0 && preview_tex_key.is_none();
    if show_3d_controls {
        let cap_fit = atlas.truncate_plain_text(preview_caption, pw - 14.0, 6.9, viewport_scale);
        atlas.push_plain_text(
            out,
            &cap_fit,
            px + 6.0,
            py + ph - 34.0,
            6.9,
            viewport_scale,
            [0.96, 0.92, 0.82, 0.96],
            true,
        );
        let ctrl_y = py + ph - 21.0;
        let ctrl_btns = [
            (HIT_ACTION_A, "◀YAW", 34.0),
            (HIT_ACTION_B, "YAW▶", 34.0),
            (HIT_ACTION_C, "Z+", 24.0),
            (HIT_ACTION_D, "Z-", 24.0),
            (HIT_ACTION_E, "MOT▶", 44.0),
            (HIT_ACTION_F, "PROP▶", 46.0),
        ];
        let mut bx = px + 5.0;
        for (hit_id, lbl, bw) in ctrl_btns {
            let rect = [bx, ctrl_y, bw, 16.0];
            hits.push(UiHitRect {
                index: hit_id,
                rect,
            });
            push_panel_box(
                out,
                rect,
                [0.16, 0.11, 0.10, 0.94],
                [0.95, 0.72, 0.38, 0.82],
                0.6,
                0.0,
                true,
            );
            atlas.push_plain_text(
                out,
                lbl,
                bx + 3.5,
                ctrl_y + 4.0,
                6.5,
                viewport_scale,
                [1.0, 0.96, 0.88, 1.0],
                true,
            );
            bx += bw + 3.0;
        }
    } else {
        let cap_fit = atlas.truncate_plain_text(preview_caption, pw - 16.0, 7.6, viewport_scale);
        atlas.push_plain_text(
            out,
            &cap_fit,
            px + 8.0,
            py + ph - 22.0,
            7.6,
            viewport_scale,
            [0.96, 0.92, 0.82, 0.96],
            true,
        );
    }
    if voice_rms > 0.01 {
        let bw = (voice_rms.clamp(0.0, 1.0) * (pw - 16.0)).max(4.0);
        out.push(QuadCommand::solid_hud(
            [px + 8.0, py + ph - 9.0, pw - 16.0, 4.0],
            [0.14, 0.18, 0.24, 0.9],
        ));
        out.push(QuadCommand::solid_hud(
            [px + 8.0, py + ph - 9.0, bw, 4.0],
            [0.48, 0.94, 0.82, 1.0],
        ));
    }
}

/// Emits the Gen 3.0 interactive Free Photo 3D Studio HUD overlay over the live 3D stage &
/// heroine render. When `view.hud_hidden` is `true`, only a faint corner restore pill is emitted.
pub fn push_gen3_free_photo_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &Gen3FreePhotoHudView<'_>,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    if view.hud_hidden {
        let pill = [VIRTUAL_WIDTH - 76.0, VIRTUAL_HEIGHT - 20.0, 68.0, 14.0];
        hits.push(UiHitRect {
            index: HIT_ACTION_M,
            rect: pill,
        });
        push_panel_box(
            out,
            pill,
            [0.03, 0.05, 0.10, 0.36],
            [0.62, 0.88, 1.0, 0.42],
            0.6,
            0.0,
            false,
        );
        atlas.push_plain_text(
            out,
            "SHOW HUD",
            pill[0] + 10.0,
            pill[1] + 3.2,
            6.6,
            viewport_scale,
            [0.92, 0.96, 1.0, 0.72],
            false,
        );
        return;
    }

    // Left selector drawer (`x=8..162`, leaving `x=168..480` open for the live 3D stage & heroine)
    let px = 8.0;
    let py = 48.0;
    let pw = 154.0;
    let ph = 188.0;
    push_panel_box(
        out,
        [px, py, pw, ph],
        [0.04, 0.06, 0.12, 0.82],
        [0.48, 0.78, 1.0, 0.76],
        0.9,
        0.24,
        true,
    );
    atlas.push_plain_text(
        out,
        "FREE PHOTO STUDIO",
        px + 8.0,
        py + 5.0,
        7.6,
        viewport_scale,
        [0.68, 0.92, 1.0, 0.98],
        true,
    );
    if !view.heroine_label.is_empty() {
        let hero_fit = atlas.truncate_plain_text(view.heroine_label, 52.0, 6.4, viewport_scale);
        let hw = atlas.measure_plain_width(&hero_fit, 6.4, viewport_scale);
        atlas.push_plain_text(
            out,
            &hero_fit,
            px + pw - hw - 7.0,
            py + 6.0,
            6.4,
            viewport_scale,
            [1.0, 0.86, 0.56, 0.94],
            false,
        );
    }

    let rows: [(&str, &str, usize, usize, usize, usize); 4] = [
        (
            "COSTUME",
            view.costume_label,
            view.costume_index,
            view.costume_count,
            HIT_ACTION_A,
            HIT_ACTION_B,
        ),
        (
            "STAGE",
            view.stage_label,
            view.stage_index,
            view.stage_count,
            HIT_ACTION_C,
            HIT_ACTION_D,
        ),
        (
            "MOTION",
            view.motion_label,
            view.motion_index,
            view.motion_count,
            HIT_ACTION_E,
            HIT_ACTION_F,
        ),
        (
            "EXPRESSION",
            view.expression_label,
            view.expression_index,
            view.expression_count,
            HIT_ACTION_G,
            HIT_ACTION_H,
        ),
    ];

    let mut ry = py + 19.0;
    let row_h = 33.5;
    for (row_idx, (title, value, idx, count, prev_id, next_id)) in rows.iter().enumerate() {
        let focused = view.focused_row == row_idx;
        let rect = [px + 6.0, ry, pw - 12.0, row_h];
        let (bg, border) = if focused {
            ([0.12, 0.24, 0.42, 0.92], [0.62, 0.92, 1.0, 0.98])
        } else {
            ([0.07, 0.10, 0.18, 0.80], [0.36, 0.48, 0.66, 0.64])
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, focused);
        let head = if *count > 0 {
            format!("{title}  {}/{count}", idx + 1)
        } else {
            format!("{title}  0/0")
        };
        atlas.push_plain_text(
            out,
            &head,
            rect[0] + 6.0,
            rect[1] + 3.0,
            6.5,
            viewport_scale,
            [0.72, 0.88, 1.0, 0.92],
            false,
        );

        let btn_w = 16.0;
        let btn_h = 15.0;
        let btn_y = rect[1] + 15.0;
        let prev_rect = [rect[0] + 4.0, btn_y, btn_w, btn_h];
        let next_rect = [rect[0] + rect[2] - btn_w - 4.0, btn_y, btn_w, btn_h];
        hits.push(UiHitRect {
            index: *prev_id,
            rect: prev_rect,
        });
        hits.push(UiHitRect {
            index: *next_id,
            rect: next_rect,
        });
        for (br, sym) in [(prev_rect, "◀"), (next_rect, "▶")] {
            push_panel_box(
                out,
                br,
                [0.10, 0.16, 0.28, 0.92],
                [0.54, 0.82, 1.0, 0.80],
                0.6,
                0.0,
                false,
            );
            atlas.push_plain_text(
                out,
                sym,
                br[0] + 4.2,
                br[1] + 3.2,
                6.8,
                viewport_scale,
                [1.0, 1.0, 1.0, 0.96],
                true,
            );
        }

        let val_max_w = (rect[2] - btn_w * 2.0 - 16.0).max(40.0);
        let val_fit = atlas.truncate_plain_text(value, val_max_w, 7.2, viewport_scale);
        let val_w = atlas.measure_plain_width(&val_fit, 7.2, viewport_scale);
        let val_x = prev_rect[0] + btn_w + ((val_max_w + 8.0) - val_w).max(0.0) * 0.5;
        atlas.push_plain_text(
            out,
            &val_fit,
            val_x,
            btn_y + 3.2,
            7.2,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        ry += row_h + 3.5;
    }

    // Compact live camera & mesh telemetry inside bottom of left drawer
    let cam_info = format!(
        "Y:{:.0}° P:{:.0}° Z:{:.1}",
        view.yaw_deg, view.pitch_deg, view.zoom_distance
    );
    atlas.push_plain_text(
        out,
        &cam_info,
        px + 8.0,
        ry + 1.0,
        6.8,
        viewport_scale,
        [0.82, 0.92, 1.0, 0.92],
        false,
    );
    let rig_status = match (view.has_actor_3d, view.has_stage_3d) {
        (true, true) => "3D Rig + Stage",
        (true, false) => "3D Rig Active",
        (false, true) => "3D Stage Only",
        (false, false) => "Studio Preview",
    };
    atlas.push_plain_text(
        out,
        rig_status,
        px + 8.0,
        ry + 10.5,
        6.3,
        viewport_scale,
        [0.64, 0.86, 0.78, 0.88],
        false,
    );

    // Bottom translucent camera toolbar
    let bar_y = VIRTUAL_HEIGHT - 26.0;
    push_panel_box(
        out,
        [8.0, bar_y, VIRTUAL_WIDTH - 16.0, 20.0],
        [0.04, 0.06, 0.12, 0.84],
        [0.46, 0.74, 0.98, 0.70],
        0.7,
        0.0,
        false,
    );
    atlas.push_plain_text(
        out,
        "Drag: Orbit | R-Drag: Pan | H: Photo Mode",
        14.0,
        bar_y + 6.0,
        6.5,
        viewport_scale,
        [0.78, 0.88, 0.98, 0.92],
        false,
    );

    let turn_lbl = if view.auto_turntable {
        "TURN:ON"
    } else {
        "TURN:OFF"
    };
    let buttons = [
        (HIT_ACTION_I, "◀ORB", 34.0, false),
        (HIT_ACTION_J, "ORB▶", 34.0, false),
        (HIT_ACTION_K, "Z-", 22.0, false),
        (HIT_ACTION_L, "Z+", 22.0, false),
        (HIT_ACTION_N, turn_lbl, 46.0, view.auto_turntable),
        (HIT_ACTION_O, "RESET", 34.0, false),
        (HIT_ACTION_M, "HIDE HUD", 48.0, false),
    ];
    let total_btn_w: f32 =
        buttons.iter().map(|(_, _, w, _)| *w).sum::<f32>() + (buttons.len() - 1) as f32 * 3.0;
    let mut bx = VIRTUAL_WIDTH - 12.0 - total_btn_w;
    for (hit_id, lbl, bw, active) in buttons {
        let rect = [bx, bar_y + 3.0, bw, 14.0];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        let (bg, border) = if active {
            ([0.16, 0.34, 0.48, 0.96], [0.56, 0.92, 1.0, 1.0])
        } else if hit_id == HIT_ACTION_M {
            ([0.24, 0.18, 0.10, 0.92], [1.0, 0.78, 0.44, 0.90])
        } else {
            ([0.09, 0.14, 0.24, 0.92], [0.48, 0.68, 0.90, 0.80])
        };
        push_panel_box(out, rect, bg, border, 0.6, 0.0, active);
        let tw = atlas.measure_plain_width(lbl, 6.2, viewport_scale);
        atlas.push_plain_text(
            out,
            lbl,
            bx + (bw - tw).max(2.0) * 0.5,
            bar_y + 6.2,
            6.2,
            viewport_scale,
            [1.0, 0.98, 0.94, 1.0],
            true,
        );
        bx += bw + 3.0;
    }
}

/// Emits the Gen 3.0 SNS Timeline Browser tab inside Gallery Hub with route subtabs,
/// schedule/event metadata strip, and scrollable post cards using CJK+ASCII word wrapping.
pub fn push_gen3_sns_browser_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &Gen3SnsBrowserView<'_>,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    // Route subtabs row (`y = 48`)
    let mut sx = 12.0;
    let sy = 48.0;
    for r in view.routes {
        let lbl = format!("{} ({})", r.label, r.post_count);
        let w = (atlas.measure_plain_width(&lbl, 7.0, viewport_scale) + 12.0).max(58.0);
        let rect = [sx, sy, w, 15.0];
        hits.push(UiHitRect {
            index: HIT_SUBTAB_BASE + r.index,
            rect,
        });
        let (bg, border, col) = if r.selected {
            (
                [0.16, 0.30, 0.50, 0.96],
                [0.60, 0.90, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.07, 0.10, 0.18, 0.86],
                [0.36, 0.46, 0.64, 0.65],
                [0.78, 0.86, 0.95, 0.92],
            )
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, r.selected);
        atlas.push_plain_text(
            out,
            &lbl,
            sx + 6.0,
            sy + 3.6,
            7.0,
            viewport_scale,
            col,
            true,
        );
        sx += w + 4.0;
    }

    // Schedule / event metadata strip (`y = 66`)
    let strip_rect = [12.0, 66.0, VIRTUAL_WIDTH - 24.0, 14.5];
    push_panel_box(
        out,
        strip_rect,
        [0.05, 0.08, 0.15, 0.90],
        [0.34, 0.50, 0.72, 0.60],
        0.6,
        0.0,
        false,
    );
    let sum_fit = atlas.truncate_plain_text(view.schedule_summary, 200.0, 6.4, viewport_scale);
    atlas.push_plain_text(
        out,
        &sum_fit,
        18.0,
        69.2,
        6.4,
        viewport_scale,
        [0.76, 0.88, 1.0, 0.94],
        false,
    );
    let mut bx = 224.0;
    for badge in view.event_badges.iter().take(4) {
        let b_fit = atlas.truncate_plain_text(badge, 72.0, 6.0, viewport_scale);
        let bw = (atlas.measure_plain_width(&b_fit, 6.0, viewport_scale) + 8.0).min(78.0);
        if bx + bw > VIRTUAL_WIDTH - 16.0 {
            break;
        }
        push_panel_box(
            out,
            [bx, 68.0, bw, 10.5],
            [0.14, 0.22, 0.36, 0.92],
            [0.48, 0.76, 0.98, 0.76],
            0.5,
            0.0,
            false,
        );
        atlas.push_plain_text(
            out,
            &b_fit,
            bx + 4.0,
            69.8,
            6.0,
            viewport_scale,
            [0.92, 0.96, 1.0, 0.96],
            false,
        );
        bx += bw + 3.0;
    }

    // Scrollable post timeline region (`y = 84..248`)
    let list_x = 12.0;
    let list_y = 84.0;
    let list_w = VIRTUAL_WIDTH - 32.0;
    let view_bottom = 248.0;
    let start_idx = view.scroll_index.min(view.posts.len().saturating_sub(1));

    let mut cy = list_y;
    let mut drawn = 0usize;
    if view.posts.is_empty() {
        atlas.push_plain_text(
            out,
            "(No SNS timeline posts loaded for this route)",
            20.0,
            list_y + 18.0,
            8.4,
            viewport_scale,
            [0.68, 0.76, 0.86, 0.88],
            true,
        );
    } else {
        for post in view.posts.iter().skip(start_idx) {
            let body_max_w = list_w - 50.0;
            let wrapped = atlas.wrap_lines(post.body_text, body_max_w, 7.4, viewport_scale);
            let shown_lines = wrapped.len().clamp(1, 5);
            let has_tags = !post.meta_tags.is_empty();
            let card_h =
                (22.0 + shown_lines as f32 * 10.2 + if has_tags { 12.5 } else { 0.0 }).max(38.0);
            if drawn > 0 && cy + card_h > view_bottom {
                break;
            }
            let effective_h = card_h.min(view_bottom - cy);
            let rect = [list_x, cy, list_w, effective_h];
            push_panel_box(
                out,
                rect,
                [0.06, 0.09, 0.16, 0.92],
                [
                    post.accent_rgb[0],
                    post.accent_rgb[1],
                    post.accent_rgb[2],
                    0.70,
                ],
                0.75,
                0.14,
                false,
            );
            // Left accent stripe
            out.push(QuadCommand::solid_hud(
                [list_x, cy, 2.5, effective_h],
                [
                    post.accent_rgb[0],
                    post.accent_rgb[1],
                    post.accent_rgb[2],
                    0.95,
                ],
            ));

            // Avatar thumbnail or colored speaker monogram badge
            let av_x = list_x + 7.0;
            let av_y = cy + 6.0;
            let av_s = 26.0;
            if let Some(tex_key) = post.avatar_tex_key {
                out.push(QuadCommand::textured_hud(
                    tex_key,
                    [av_x, av_y, av_s, av_s],
                    [1.0, 1.0, 1.0, 1.0],
                ));
                push_border_frame(
                    out,
                    [av_x, av_y, av_s, av_s],
                    0.7,
                    [
                        post.accent_rgb[0],
                        post.accent_rgb[1],
                        post.accent_rgb[2],
                        0.85,
                    ],
                );
            } else {
                push_panel_box(
                    out,
                    [av_x, av_y, av_s, av_s],
                    [
                        post.accent_rgb[0] * 0.30,
                        post.accent_rgb[1] * 0.30,
                        post.accent_rgb[2] * 0.30,
                        0.96,
                    ],
                    [
                        post.accent_rgb[0],
                        post.accent_rgb[1],
                        post.accent_rgb[2],
                        0.92,
                    ],
                    0.8,
                    0.0,
                    false,
                );
                let mw = atlas.measure_plain_width(post.speaker_monogram, 9.0, viewport_scale);
                atlas.push_plain_text(
                    out,
                    post.speaker_monogram,
                    av_x + (av_s - mw) * 0.5,
                    av_y + 7.2,
                    9.0,
                    viewport_scale,
                    [1.0, 0.98, 0.96, 1.0],
                    true,
                );
            }

            // Card header: speaker name + kind badge + thread id
            let content_x = av_x + av_s + 8.0;
            let sp_fit = atlas.truncate_plain_text(post.speaker_name, 130.0, 7.8, viewport_scale);
            let sp_w = atlas.push_plain_text(
                out,
                &sp_fit,
                content_x,
                cy + 4.5,
                7.8,
                viewport_scale,
                [1.0, 0.98, 0.94, 1.0],
                true,
            );
            if !post.kind_badge.is_empty() {
                let kb_w = (atlas.measure_plain_width(post.kind_badge, 5.8, viewport_scale) + 7.0)
                    .min(62.0);
                let kb_x = content_x + sp_w + 6.0;
                push_panel_box(
                    out,
                    [kb_x, cy + 4.5, kb_w, 9.5],
                    [
                        post.accent_rgb[0] * 0.28,
                        post.accent_rgb[1] * 0.28,
                        post.accent_rgb[2] * 0.28,
                        0.92,
                    ],
                    [
                        post.accent_rgb[0],
                        post.accent_rgb[1],
                        post.accent_rgb[2],
                        0.80,
                    ],
                    0.5,
                    0.0,
                    false,
                );
                atlas.push_plain_text(
                    out,
                    post.kind_badge,
                    kb_x + 3.5,
                    cy + 6.0,
                    5.8,
                    viewport_scale,
                    [0.95, 0.98, 1.0, 0.96],
                    false,
                );
            }
            if !post.thread_id.is_empty() {
                let th_fit = atlas.truncate_plain_text(post.thread_id, 110.0, 6.0, viewport_scale);
                let th_w = atlas.measure_plain_width(&th_fit, 6.0, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &th_fit,
                    list_x + list_w - th_w - 7.0,
                    cy + 5.8,
                    6.0,
                    viewport_scale,
                    [0.64, 0.78, 0.92, 0.86],
                    false,
                );
            }

            // Wrapped post body lines
            let mut ly = cy + 16.5;
            for (li, line) in wrapped.iter().take(shown_lines).enumerate() {
                let text = if li + 1 == shown_lines && wrapped.len() > shown_lines {
                    atlas.truncate_plain_text(&format!("{line}…"), body_max_w, 7.4, viewport_scale)
                } else {
                    line.clone()
                };
                atlas.push_plain_text(
                    out,
                    &text,
                    content_x,
                    ly,
                    7.4,
                    viewport_scale,
                    [0.92, 0.95, 1.0, 0.96],
                    false,
                );
                ly += 10.2;
            }

            // Optional metadata tags row
            if has_tags && ly + 10.0 <= cy + effective_h {
                let mut tx = content_x;
                for tag in post.meta_tags.iter().take(4) {
                    let t_fit = atlas.truncate_plain_text(tag, 92.0, 5.8, viewport_scale);
                    let tw =
                        (atlas.measure_plain_width(&t_fit, 5.8, viewport_scale) + 8.0).min(98.0);
                    if tx + tw > list_x + list_w - 6.0 {
                        break;
                    }
                    push_panel_box(
                        out,
                        [tx, ly + 1.0, tw, 9.5],
                        [0.10, 0.14, 0.24, 0.90],
                        [0.42, 0.60, 0.82, 0.70],
                        0.5,
                        0.0,
                        false,
                    );
                    atlas.push_plain_text(
                        out,
                        &t_fit,
                        tx + 4.0,
                        ly + 2.4,
                        5.8,
                        viewport_scale,
                        [0.78, 0.90, 1.0, 0.92],
                        false,
                    );
                    tx += tw + 3.0;
                }
            }

            cy += effective_h + 4.0;
            drawn += 1;
        }
    }

    // Proportional scrollbar
    let track_x = VIRTUAL_WIDTH - 14.0;
    let track_h = view_bottom - list_y;
    out.push(QuadCommand::solid_hud(
        [track_x, list_y, 3.5, track_h],
        [0.10, 0.14, 0.22, 0.86],
    ));
    let total = view.posts.len().max(1);
    let thumb_h = (track_h * (drawn.max(1) as f32 / total as f32)).clamp(16.0, track_h);
    let max_idx = total.saturating_sub(1).max(1) as f32;
    let frac = (start_idx as f32 / max_idx).clamp(0.0, 1.0);
    let thumb_y = list_y + (track_h - thumb_h) * frac;
    out.push(QuadCommand::solid_hud(
        [track_x, thumb_y, 3.5, thumb_h],
        [0.52, 0.84, 1.0, 0.94],
    ));

    // Footer bar with position readout and Up/Down scroll buttons
    let fy = VIRTUAL_HEIGHT - 19.0;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 19.0],
        [0.05, 0.08, 0.14, 0.94],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 0.8],
        [0.44, 0.70, 0.96, 0.50],
    ));
    let end_idx = (start_idx + drawn).min(view.total_posts_in_route);
    let foot = if view.total_posts_in_route == 0 {
        "Left/Right: Route  |  Esc: Back".to_string()
    } else {
        format!(
            "Posts {}-{} / {}  —  Up/Down/Wheel/Drag: Scroll  |  Left/Right: Route",
            start_idx + 1,
            end_idx.max(start_idx + 1),
            view.total_posts_in_route
        )
    };
    let foot_fit = atlas.truncate_plain_text(&foot, VIRTUAL_WIDTH - 96.0, 6.8, viewport_scale);
    atlas.push_plain_text(
        out,
        &foot_fit,
        12.0,
        fy + 5.6,
        6.8,
        viewport_scale,
        [0.78, 0.88, 0.98, 0.94],
        false,
    );

    let scroll_btns = [(HIT_ACTION_A, "▲ UP", 34.0), (HIT_ACTION_B, "▼ DN", 34.0)];
    let mut sbx = VIRTUAL_WIDTH - 82.0;
    for (hit_id, lbl, bw) in scroll_btns {
        let rect = [sbx, fy + 2.5, bw, 14.0];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        push_panel_box(
            out,
            rect,
            [0.10, 0.16, 0.28, 0.92],
            [0.52, 0.80, 1.0, 0.82],
            0.6,
            0.0,
            false,
        );
        atlas.push_plain_text(
            out,
            lbl,
            sbx + 5.5,
            fy + 6.0,
            6.2,
            viewport_scale,
            [1.0, 1.0, 1.0, 0.96],
            true,
        );
        sbx += bw + 4.0;
    }
}

/// Emits the live Toradora MotionPortrait Clock Mode HUD overlay, designed to layer cleanly
/// over the clock backdrop and live bust render!
pub fn push_toradora_clock_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ToradoraClockView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    let mut hits = Vec::new();

    // Top-left digital clock card
    let card = [12.0, 12.0, 198.0, 74.0];
    push_panel_box(
        out,
        card,
        [0.08, 0.06, 0.10, 0.84],
        [1.0, 0.72, 0.36, 0.92],
        1.0,
        0.28,
        true,
    );
    atlas.push_plain_text(
        out,
        "MP CLOCK MODE",
        card[0] + 10.0,
        card[1] + 6.0,
        7.6,
        viewport_scale,
        [1.0, 0.82, 0.48, 0.96],
        true,
    );
    atlas.push_plain_text(
        out,
        view.time_hms,
        card[0] + 10.0,
        card[1] + 20.0,
        22.0,
        viewport_scale,
        [1.0, 0.99, 0.95, 1.0],
        true,
    );
    atlas.push_plain_text(
        out,
        view.date_ymd,
        card[0] + 10.0,
        card[1] + 52.0,
        8.6,
        viewport_scale,
        [0.82, 0.90, 1.0, 0.95],
        false,
    );

    // Bottom control strip: Character Switcher, Voice Chime, Back
    let bar_y = VIRTUAL_HEIGHT - 30.0;
    out.push(QuadCommand::solid_hud(
        [0.0, bar_y, VIRTUAL_WIDTH, 30.0],
        [0.05, 0.06, 0.11, 0.86],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, bar_y, VIRTUAL_WIDTH, 0.9],
        [1.0, 0.72, 0.36, 0.55],
    ));

    let char_lbl = format!(
        "Bust ({}/{}): {}",
        view.character_index + 1,
        view.character_count.max(1),
        view.character_name
    );
    let char_fit = atlas.truncate_plain_text(&char_lbl, 226.0, 8.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &char_fit,
        12.0,
        bar_y + 5.0,
        8.2,
        viewport_scale,
        [1.0, 0.95, 0.82, 1.0],
        true,
    );
    if let Some(v) = view.voice_label {
        let v_fit = atlas.truncate_plain_text(&format!("Voice: {v}"), 158.0, 7.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &v_fit,
            12.0,
            bar_y + 16.5,
            7.2,
            viewport_scale,
            [0.68, 0.92, 1.0, 0.92],
            false,
        );
    }

    let btns = [
        (HIT_ACTION_A, "◀ CHAR", 52.0),
        (HIT_ACTION_B, "CHAR ▶", 52.0),
        (HIT_ACTION_C, "VOICE ♪", 58.0),
        (HIT_BACK, "BACK", 46.0),
    ];
    let mut bx = VIRTUAL_WIDTH - 224.0;
    for (id, lbl, w) in btns {
        let rect = [bx, bar_y + 5.0, w, 20.0];
        hits.push(UiHitRect { index: id, rect });
        push_panel_box(
            out,
            rect,
            [0.14, 0.10, 0.16, 0.92],
            [0.95, 0.72, 0.38, 0.86],
            0.8,
            0.0,
            true,
        );
        atlas.push_plain_text(
            out,
            lbl,
            bx + 6.0,
            bar_y + 10.5,
            7.4,
            viewport_scale,
            [1.0, 0.97, 0.90, 1.0],
            true,
        );
        bx += w + 4.0;
    }

    if view.voice_rms > 0.02 {
        let mw = (view.voice_rms.clamp(0.0, 1.0) * 60.0).max(3.0);
        out.push(QuadCommand::solid_hud(
            [176.0, bar_y + 18.0, 62.0, 4.0],
            [0.14, 0.20, 0.28, 0.9],
        ));
        out.push(QuadCommand::solid_hud(
            [177.0, bar_y + 19.0, mw, 2.0],
            [0.48, 0.96, 0.86, 1.0],
        ));
    }

    hits
}

/// Emits the native Settings overlay in virtual `480×272` space, returning interactive row hit
/// rects (plus Back). Slider track geometry matches [`SETTINGS_SLIDER_X`] and [`SETTINGS_SLIDER_W`].
pub fn push_settings_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rows: &[SettingsRowView<'_>],
    footer_note: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.09, 0.96],
    ));
    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        "SETTINGS",
        "Left/Right or Click: Adjust  |  Esc: Save & Back",
        viewport_scale,
        &mut hits,
    );

    const VISIBLE_ROWS: usize = 9;
    let total = rows.len();
    let start_y = 28.0;
    let row_h = 21.5;
    let gap = 2.5;
    let needs_scroll = total > VISIBLE_ROWS;
    let row_w = if needs_scroll {
        VIRTUAL_WIDTH - 40.0
    } else {
        VIRTUAL_WIDTH - 32.0
    };
    let selected_pos = rows.iter().position(|r| r.selected).unwrap_or(0);
    let scroll_start = if needs_scroll {
        selected_pos
            .saturating_sub(VISIBLE_ROWS / 2)
            .min(total - VISIBLE_ROWS)
    } else {
        0
    };

    for (slot, row) in rows
        .iter()
        .skip(scroll_start)
        .take(VISIBLE_ROWS)
        .enumerate()
    {
        let y = start_y + slot as f32 * (row_h + gap);
        let rect = [16.0, y, row_w, row_h];
        hits.push(UiHitRect {
            index: row.index,
            rect,
        });
        let (bg, border) = if row.selected {
            ([0.14, 0.26, 0.46, 0.96], [0.60, 0.90, 1.0, 1.0])
        } else {
            ([0.07, 0.10, 0.17, 0.88], [0.36, 0.48, 0.66, 0.68])
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, row.selected);
        if row.selected {
            out.push(QuadCommand::solid_hud(
                [rect[0], rect[1], 3.0, row_h],
                [0.52, 0.92, 1.0, 1.0],
            ));
        }

        let lbl_fit = atlas.truncate_plain_text(row.label, 192.0, 8.4, viewport_scale);
        atlas.push_plain_text(
            out,
            &lbl_fit,
            rect[0] + 10.0,
            y + 5.5,
            8.4,
            viewport_scale,
            [0.95, 0.97, 1.0, 1.0],
            true,
        );

        if let Some(fill) = row.bar_fill {
            let f = fill.clamp(0.0, 1.0);
            let bx = SETTINGS_SLIDER_X;
            let bw = SETTINGS_SLIDER_W;
            let by = y + 8.2;
            push_panel_box(
                out,
                [bx, by, bw, 5.2],
                [0.09, 0.13, 0.22, 0.96],
                [0.36, 0.50, 0.70, 0.72],
                0.6,
                0.0,
                false,
            );
            out.push(QuadCommand::solid_hud(
                [bx, by, bw * f, 5.2],
                if row.selected {
                    [0.48, 0.90, 1.0, 1.0]
                } else {
                    [0.36, 0.72, 0.92, 0.95]
                },
            ));
            // Crisp knob marker centered on current slider value
            let knob_x = bx + bw * f - 2.6;
            push_panel_box(
                out,
                [knob_x, by - 2.4, 5.2, 10.0],
                [0.92, 0.97, 1.0, 1.0],
                [0.24, 0.56, 0.84, 0.95],
                0.6,
                0.0,
                false,
            );
            let val_fit = atlas.truncate_plain_text(row.value_text, 84.0, 8.2, viewport_scale);
            atlas.push_plain_text(
                out,
                &val_fit,
                bx + bw + 12.0,
                y + 5.5,
                8.2,
                viewport_scale,
                [0.86, 0.96, 1.0, 1.0],
                true,
            );
        } else {
            let val_fit = atlas.truncate_plain_text(
                row.value_text,
                (row_w - 224.0).max(60.0),
                8.2,
                viewport_scale,
            );
            atlas.push_plain_text(
                out,
                &val_fit,
                SETTINGS_SLIDER_X,
                y + 5.5,
                8.2,
                viewport_scale,
                [0.72, 0.96, 0.84, 1.0],
                true,
            );
        }
    }

    if needs_scroll {
        let track_x = VIRTUAL_WIDTH - 16.0;
        let track_y = start_y;
        let track_h = VISIBLE_ROWS as f32 * (row_h + gap) - gap;
        out.push(QuadCommand::solid_hud(
            [track_x, track_y, 4.0, track_h],
            [0.10, 0.14, 0.22, 0.85],
        ));
        let thumb_h = (track_h * (VISIBLE_ROWS as f32 / total as f32)).max(16.0);
        let max_scroll = (total - VISIBLE_ROWS).max(1) as f32;
        let thumb_y = track_y + (track_h - thumb_h) * (scroll_start as f32 / max_scroll);
        out.push(QuadCommand::solid_hud(
            [track_x, thumb_y, 4.0, thumb_h],
            [0.48, 0.82, 1.0, 0.92],
        ));
    }

    let fy = VIRTUAL_HEIGHT - 19.0;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 19.0],
        [0.05, 0.08, 0.14, 0.94],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 0.8],
        [0.44, 0.70, 0.96, 0.50],
    ));
    let foot_fit =
        atlas.truncate_plain_text(footer_note, VIRTUAL_WIDTH - 32.0, 7.3, viewport_scale);
    atlas.push_plain_text(
        out,
        &foot_fit,
        16.0,
        fy + 5.0,
        7.3,
        viewport_scale,
        [0.76, 0.86, 0.98, 0.92],
        true,
    );

    hits
}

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

#[allow(clippy::too_many_arguments)]
fn push_clipped_hline(
    out: &mut Vec<QuadCommand>,
    x1: f32,
    x2: f32,
    y: f32,
    thickness: f32,
    cx: f32,
    cy: f32,
    cw: f32,
    ch: f32,
    color: [f32; 4],
) {
    if y < cy || y > cy + ch {
        return;
    }
    let lo = x1.min(x2).max(cx);
    let hi = x1.max(x2).min(cx + cw);
    if hi > lo {
        out.push(QuadCommand::solid_hud(
            [lo, y - thickness * 0.5, hi - lo, thickness],
            color,
        ));
    }
}

#[allow(clippy::too_many_arguments)]
fn push_clipped_vline(
    out: &mut Vec<QuadCommand>,
    x: f32,
    y1: f32,
    y2: f32,
    thickness: f32,
    cx: f32,
    cy: f32,
    cw: f32,
    ch: f32,
    color: [f32; 4],
) {
    if x < cx || x > cx + cw {
        return;
    }
    let lo = y1.min(y2).max(cy);
    let hi = y1.max(y2).min(cy + ch);
    if hi > lo {
        out.push(QuadCommand::solid_hud(
            [x - thickness * 0.5, lo, thickness, hi - lo],
            color,
        ));
    }
}

fn format_mmss(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::JapaneseFont;

    #[test]
    fn builds_title_flowchart_gallery_and_settings_overlays() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();

        let title_hits = push_title_screen_ui(
            &mut quads,
            &mut atlas,
            &TitleScreenView {
                game_title: "Oreimo Portable",
                subtitle: "ULJS-00358 • Gen 2.0",
                backdrop_tex_key: Some("tt_bg"),
                logo_tex_key: Some("sg_title_logo"),
                logo_aspect: 2.2,
                items: &[
                    TitleMenuItemView {
                        index: 0,
                        label: "New Game",
                        enabled: true,
                        selected: true,
                    },
                    TitleMenuItemView {
                        index: 1,
                        label: "Continue",
                        enabled: false,
                        selected: false,
                    },
                ],
                footer_hint: "Enter: Confirm",
            },
            2.0,
        );
        assert_eq!(title_hits.len(), 2);

        let flow_hits = push_flowchart_overlay_ui(
            &mut quads,
            &mut atlas,
            &FlowchartOverlayView {
                header_title: "ROUTE FLOWCHART",
                progress_label: "1 / 2 visited",
                nodes: &[
                    FlowchartNodeView {
                        index: 0,
                        id: "CH_000",
                        title: "俺の妹",
                        script_stem: "AKYO_0000A",
                        column: 0,
                        row: 0,
                        kind_tag: "START",
                        accent_rgb: [0.4, 0.9, 0.6],
                        unlocked: true,
                        visited: true,
                        selected: true,
                    },
                    FlowchartNodeView {
                        index: 1,
                        id: "CH_001",
                        title: "バーストする部屋",
                        script_stem: "AKYO_0010A",
                        column: 1,
                        row: 0,
                        kind_tag: "CHAPTER",
                        accent_rgb: [0.5, 0.8, 1.0],
                        unlocked: false,
                        visited: false,
                        selected: false,
                    },
                ],
                edges: &[FlowchartEdgeView {
                    from_idx: 0,
                    to_idx: 1,
                }],
                scroll_x: 0.0,
                scroll_y: 0.0,
                selected_detail_title: "俺の妹",
                selected_detail_meta: "AKYO_0000A",
                selected_unlocked: true,
            },
            2.0,
        );
        // Back + 2 nodes + Jump button
        assert_eq!(flow_hits.len(), 4);

        let mut gal_hits = push_gallery_header_ui(
            &mut quads,
            &mut atlas,
            &[("CG Gallery", true), ("Music", false)],
            "3 / 10",
            2.0,
        );
        push_cg_gallery_grid_ui(
            &mut quads,
            &mut atlas,
            &[CgCardView {
                index: 0,
                title: "CG 1",
                variant_count: 2,
                thumb_tex_key: None,
                unlocked: true,
                selected: true,
            }],
            "Page 1/1",
            2.0,
            &mut gal_hits,
        );
        assert!(gal_hits.len() >= 4);

        let set_hits = push_settings_overlay_ui(
            &mut quads,
            &mut atlas,
            &[SettingsRowView {
                index: 0,
                label: "Master Volume",
                value_text: "85%",
                bar_fill: Some(0.85),
                selected: true,
            }],
            "settings.json",
            2.0,
        );
        assert_eq!(set_hits.len(), 2);
        assert!(quads.len() > 40);
    }

    #[test]
    fn long_title_wraps_across_two_lines_without_hard_mid_word_truncation() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();
        let long_title = "Chronicles of the Very Long Visual Novel Portable Edition";
        let hits = push_title_screen_ui(
            &mut quads,
            &mut atlas,
            &TitleScreenView {
                game_title: long_title,
                subtitle: "DEMO-00001",
                backdrop_tex_key: Some("bg"),
                logo_tex_key: None,
                logo_aspect: 2.0,
                items: &[TitleMenuItemView {
                    index: 0,
                    label: "Start",
                    enabled: true,
                    selected: true,
                }],
                footer_hint: "Enter: Confirm",
            },
            2.0,
        );
        assert_eq!(hits.len(), 1);
        // Bottom-right card spans x in [212..470]; footer starts at 256.
        // Verify two distinct glyph Y rows exist inside the title card (y in [205..238]).
        let mut row_ys: Vec<i32> = quads
            .iter()
            .filter(|q| {
                matches!(q.texture, crate::compositor::TextureRef::GlyphAtlas)
                    && q.rect[0] >= 218.0
                    && q.rect[1] >= 200.0
                    && q.rect[1] < 236.0
            })
            .map(|q| (q.rect[1] * 2.0).round() as i32)
            .collect();
        row_ys.sort();
        row_ys.dedup();
        assert!(
            row_ys.len() >= 2,
            "expected wrapped 2-line title inside card, found Y rows: {row_ys:?}"
        );
    }

    #[test]
    fn confirm_dialog_and_save_slot_v2_return_expected_hit_rects() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();

        let confirm_hits = push_confirm_dialog_ui(
            &mut quads,
            &mut atlas,
            &ConfirmDialogView {
                title: "Delete Save?",
                message: "This will permanently remove slot 1.",
                confirm_label: "Delete",
                cancel_label: "Cancel",
                selected_confirm: false,
                destructive: true,
            },
            2.0,
        );
        assert_eq!(confirm_hits.len(), 2);
        assert_eq!(confirm_hits[0].index, HIT_CONFIRM_CANCEL);
        assert_eq!(confirm_hits[1].index, HIT_CONFIRM_OK);

        let rows = [LoadSlotRowView {
            index: 3,
            label: "Slot 3",
            summary: "Chapter 1",
            disc_id: "DEMO-00001",
            chapter_title: "Prologue",
            play_time: "00:12:34",
            dialogue_preview: "A sample preview line for save slot rendering.",
            thumb_tex_key: None,
            populated: true,
            selected: true,
        }];
        let extras = [SaveSlotCardExtras {
            saved_at_label: "2026-12-25 12:30",
            allow_delete: true,
        }];
        let slot_hits = push_save_load_slot_overlay_v2(
            &mut quads, &mut atlas, false, true, &rows, &extras, 0, 3, 2.0,
        );
        // Back + Toggle + Delete + Card + Prev + Next = 6
        assert!(slot_hits.iter().any(|h| h.index == HIT_DELETE_BASE + 3));
        assert!(slot_hits.iter().any(|h| h.index == 3));
        let del_pos = slot_hits
            .iter()
            .position(|h| h.index == HIT_DELETE_BASE + 3)
            .unwrap();
        let card_pos = slot_hits.iter().position(|h| h.index == 3).unwrap();
        assert!(
            del_pos < card_pos,
            "delete hit rect must precede card rect for forward hit-testing"
        );
        assert_eq!(SETTINGS_SLIDER_X, 224.0);
        assert_eq!(SETTINGS_SLIDER_W, 136.0);

        // Settings overlay windows 14 rows cleanly around selection without overflowing footer.
        let labels = [
            "R0", "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10", "R11", "R12", "R13",
        ];
        let srows: Vec<SettingsRowView<'_>> = labels
            .iter()
            .enumerate()
            .map(|(i, &lbl)| SettingsRowView {
                index: i,
                label: lbl,
                value_text: "ON",
                bar_fill: None,
                selected: i == 13,
            })
            .collect();
        let sh =
            push_settings_overlay_ui(&mut quads, &mut atlas, &srows, "Settings auto-saved", 2.0);
        assert!(sh.iter().any(|h| h.index == 13));
        assert!(!sh.iter().any(|h| h.index == 0));
        let row13 = sh.iter().find(|h| h.index == 13).unwrap();
        assert!(
            row13.rect[1] + row13.rect[3] <= VIRTUAL_HEIGHT - 19.0,
            "last visible settings row must stay above footer bar"
        );
    }

    #[test]
    fn flowchart_rightmost_column_and_connectors_clear_vertical_scrollbar() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();
        let nodes: Vec<FlowchartNodeView<'_>> = (0..6)
            .flat_map(|row| {
                (0..5).map(move |col| FlowchartNodeView {
                    index: row * 5 + col,
                    id: "CH_00",
                    title: "A Long Chapter Title That Must Clamp",
                    script_stem: "S000",
                    column: col,
                    row,
                    kind_tag: "CHAPTER",
                    accent_rgb: [0.5, 0.8, 1.0],
                    unlocked: true,
                    visited: true,
                    selected: row == 0 && col == 3,
                })
            })
            .collect();
        let edges: Vec<FlowchartEdgeView> = (0..4)
            .map(|col| FlowchartEdgeView {
                from_idx: col,
                to_idx: col + 1,
            })
            .collect();
        let hits = push_flowchart_overlay_ui(
            &mut quads,
            &mut atlas,
            &FlowchartOverlayView {
                header_title: "ROUTE FLOWCHART",
                progress_label: "1 / 30",
                nodes: &nodes,
                edges: &edges,
                scroll_x: 0.0,
                scroll_y: 0.0,
                selected_detail_title: "Detail",
                selected_detail_meta: "Meta",
                selected_unlocked: true,
            },
            2.0,
        );
        // Column 4 starts at x = 20 + 4*124 = 516 (offscreen), so only cols 0..=3 appear in hits.
        assert!(hits
            .iter()
            .filter(|h| h.index < 30)
            .all(|h| h.rect[0] + h.rect[2] <= 462.0));
        assert!(hits
            .iter()
            .filter(|h| h.index < 30)
            .all(|h| h.rect[1] + h.rect[3] <= 214.0));
        // No card border or text inside the graph canvas vertical band (y in 26..214) crosses x = 462.0
        // (except the scrollbar itself at x = 468.0).
        for q in &quads {
            let [x, y, w, h] = q.rect;
            if (26.0..214.0).contains(&y) && h < 190.0 {
                let is_scrollbar = (x - 468.0).abs() < 0.01 && (w - 3.0).abs() < 0.01;
                if !is_scrollbar {
                    assert!(
                        x + w <= 462.01,
                        "flowchart quad crossed canvas_right (462.0): rect={:?}",
                        q.rect
                    );
                }
            }
        }
    }

    #[test]
    fn disabled_title_buttons_have_readable_contrast() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();
        push_title_screen_ui(
            &mut quads,
            &mut atlas,
            &TitleScreenView {
                game_title: "Demo",
                subtitle: "DEMO-00001",
                backdrop_tex_key: Some("bg"),
                logo_tex_key: None,
                logo_aspect: 2.0,
                items: &[TitleMenuItemView {
                    index: 0,
                    label: "Continue",
                    enabled: false,
                    selected: false,
                }],
                footer_hint: "Enter",
            },
            2.0,
        );
        assert!(quads.iter().any(|q| q.color == [0.06, 0.08, 0.13, 0.64]));
        assert!(quads.iter().any(|q| q.color == [0.34, 0.40, 0.50, 0.55]));
        assert!(quads.iter().any(|q| q.color == [0.64, 0.70, 0.80, 0.92]));
    }

    #[test]
    fn gen3_free_photo_and_sns_browser_emit_expected_hits_and_fit_480x272() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();
        let tabs = [
            ("CG Gallery", false),
            ("Music & Cast", false),
            ("Movie Theater", false),
            ("Free Photo", true),
            ("SNS Timeline", false),
        ];
        let mut fp_hits =
            push_gallery_header_overlay_ui(&mut quads, &mut atlas, &tabs, "Gen 3.0", 2.0);
        assert!(fp_hits
            .iter()
            .filter(|h| h.index >= HIT_TAB_BASE && h.index < HIT_SUBTAB_BASE)
            .all(|h| h.rect[0] + h.rect[2] <= VIRTUAL_WIDTH));

        push_gen3_free_photo_ui(
            &mut quads,
            &mut atlas,
            &Gen3FreePhotoHudView {
                costume_label: "School Uniform",
                heroine_label: "Kirino",
                costume_index: 0,
                costume_count: 3,
                stage_label: "Classroom",
                stage_index: 0,
                stage_count: 2,
                motion_label: "IDLE_A",
                motion_index: 0,
                motion_count: 4,
                expression_label: "Smile",
                expression_index: 1,
                expression_count: 8,
                yaw_deg: 24.0,
                pitch_deg: 2.0,
                zoom_distance: 8.0,
                auto_turntable: false,
                hud_hidden: false,
                focused_row: 0,
                has_stage_3d: true,
                has_actor_3d: true,
            },
            2.0,
            &mut fp_hits,
        );
        assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_A));
        assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_M));
        assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_O));

        // Hide HUD photo mode emits only the faint SHOW HUD restore pill
        let mut hidden_hits = Vec::new();
        let mut hidden_quads = Vec::new();
        push_gen3_free_photo_ui(
            &mut hidden_quads,
            &mut atlas,
            &Gen3FreePhotoHudView {
                costume_label: "School Uniform",
                heroine_label: "Kirino",
                costume_index: 0,
                costume_count: 3,
                stage_label: "Classroom",
                stage_index: 0,
                stage_count: 2,
                motion_label: "IDLE_A",
                motion_index: 0,
                motion_count: 4,
                expression_label: "Smile",
                expression_index: 1,
                expression_count: 8,
                yaw_deg: 0.0,
                pitch_deg: 0.0,
                zoom_distance: 8.0,
                auto_turntable: false,
                hud_hidden: true,
                focused_row: 0,
                has_stage_3d: true,
                has_actor_3d: true,
            },
            2.0,
            &mut hidden_hits,
        );
        assert_eq!(hidden_hits.len(), 1);
        assert_eq!(hidden_hits[0].index, HIT_ACTION_M);

        // SNS Timeline Browser
        let mut sns_hits = Vec::new();
        let mut sns_quads = Vec::new();
        let routes = [
            Gen3SnsRouteTabView {
                index: 0,
                label: "Kirino",
                post_count: 10,
                selected: true,
            },
            Gen3SnsRouteTabView {
                index: 1,
                label: "Kuroneko",
                post_count: 8,
                selected: false,
            },
        ];
        let tags = vec!["M4".to_string(), "B 4/1-4/15".to_string()];
        let badges = vec!["B 4/1-4/15".to_string()];
        let posts = [Gen3SnsPostCardView {
            index: 0,
            kind_badge: "SELECT",
            speaker_name: "Kirino",
            speaker_monogram: "KI",
            accent_rgb: [0.98, 0.56, 0.24],
            avatar_tex_key: None,
            body_text: "Synthetic multi-word test post verifying clean wrapping across the SNS timeline card layout.",
            thread_id: "TH_0_0",
            meta_tags: &tags,
        }];
        push_gen3_sns_browser_ui(
            &mut sns_quads,
            &mut atlas,
            &Gen3SnsBrowserView {
                routes: &routes,
                posts: &posts,
                scroll_index: 0,
                total_posts_in_route: 1,
                schedule_summary: "Schedule: 2 | B-Events: 1 | SA-Events: 0",
                event_badges: &badges,
            },
            2.0,
            &mut sns_hits,
        );
        assert!(sns_hits.iter().any(|h| h.index == HIT_SUBTAB_BASE));
        assert!(sns_hits.iter().any(|h| h.index == HIT_SUBTAB_BASE + 1));
        assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_A));
        assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_B));
    }
}
