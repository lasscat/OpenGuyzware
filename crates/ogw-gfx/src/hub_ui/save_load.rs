use super::{
    push_overlay_header_styled, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_CONFIRM_CANCEL,
    HIT_CONFIRM_OK, HIT_DELETE_BASE,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::ui_skin::{push_skinned_panel_box, push_sprite_slice, UiRenderStyle};
use crate::vn_ui::{push_border_frame, push_panel_box, UiHitRect};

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

/// Emits a centered modal confirmation dialog with keyboard/pointer selection highlight
/// (Modern mode wrapper).
pub fn push_confirm_dialog_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ConfirmDialogView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_confirm_dialog_ui_styled(out, atlas, view, viewport_scale, &UiRenderStyle::modern())
}

/// Emits a centered modal confirmation dialog styled with [`UiRenderStyle`].
pub fn push_confirm_dialog_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ConfirmDialogView<'_>,
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    if let Some(skin) = style.active_legacy_skin() {
        let pal = skin.palette;
        let scrim_alpha = if pal.is_light_surface { 0.42 } else { 0.56 };
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [
                pal.backdrop_tint[0],
                pal.backdrop_tint[1],
                pal.backdrop_tint[2],
                scrim_alpha,
            ],
        ));

        let card_w = 276.0;
        let msg_lines = atlas.wrap_lines(view.message, card_w - 28.0, 8.6, viewport_scale);
        let shown_lines = msg_lines.len().clamp(1, 4);
        let card_h = 68.0 + shown_lines as f32 * 12.5;
        let card_x = (VIRTUAL_WIDTH - card_w) * 0.5;
        let card_y = (VIRTUAL_HEIGHT - card_h) * 0.5;

        let accent_rgb = if view.destructive {
            pal.destructive_rgb
        } else {
            pal.accent_rgb
        };
        let has_bg_slice = skin.confirm_dialog_bg.is_some();
        push_skinned_panel_box(
            out,
            [card_x, card_y, card_w, card_h],
            skin.confirm_dialog_bg.as_ref(),
            1.0,
            pal.panel_fill,
            [accent_rgb[0], accent_rgb[1], accent_rgb[2], 0.96],
            1.1,
            if has_bg_slice { 0.0 } else { 0.28 },
            !has_bg_slice && !pal.is_light_surface,
        );

        let title_fit = atlas.truncate_plain_text(view.title, card_w - 24.0, 9.4, viewport_scale);
        if has_bg_slice {
            out.push(QuadCommand::solid_hud(
                [card_x + 10.0, card_y + 19.0, card_w - 20.0, 1.0],
                [accent_rgb[0], accent_rgb[1], accent_rgb[2], 0.65],
            ));
            atlas.push_plain_text_styled(
                out,
                &title_fit,
                card_x + 12.0,
                card_y + 5.0,
                9.4,
                viewport_scale,
                pal.body_text,
                pal.body_shadow,
            );
        } else {
            let hdr_rgb = if view.destructive {
                [
                    pal.destructive_rgb[0] * 0.85,
                    pal.destructive_rgb[1] * 0.85,
                    pal.destructive_rgb[2] * 0.85,
                ]
            } else {
                [pal.header_fill[0], pal.header_fill[1], pal.header_fill[2]]
            };
            out.push(QuadCommand::solid_hud(
                [card_x, card_y, card_w, 20.0],
                [hdr_rgb[0], hdr_rgb[1], hdr_rgb[2], 0.94],
            ));
            let title_col = if view.destructive {
                [1.0, 0.98, 0.96, 1.0]
            } else {
                pal.header_text
            };
            let title_sh = if view.destructive {
                Some([0.0, 0.0, 0.0, 0.55])
            } else {
                pal.header_shadow
            };
            atlas.push_plain_text_styled(
                out,
                &title_fit,
                card_x + 12.0,
                card_y + 5.0,
                9.4,
                viewport_scale,
                title_col,
                title_sh,
            );
        }

        let mut my = card_y + 28.0;
        for line in msg_lines.iter().take(4) {
            atlas.push_plain_text_styled(
                out,
                line,
                card_x + 14.0,
                my,
                8.6,
                viewport_scale,
                pal.body_text,
                pal.body_shadow,
            );
            my += 12.5;
        }

        let btn_w = 104.0;
        let btn_h = 22.0;
        let btn_y = card_y + card_h - btn_h - 10.0;
        let cancel_rect = [card_x + 22.0, btn_y, btn_w, btn_h];
        let ok_rect = [card_x + card_w - btn_w - 22.0, btn_y, btn_w, btn_h];

        let cancel_selected = !view.selected_confirm;
        let (c_fill, c_border, c_text) = if cancel_selected {
            (
                pal.panel_selected_fill,
                pal.panel_selected_border,
                pal.body_text,
            )
        } else {
            (pal.panel_fill, pal.panel_border, pal.body_text)
        };
        push_skinned_panel_box(
            out,
            cancel_rect,
            None,
            1.0,
            c_fill,
            c_border,
            0.9,
            0.12,
            !pal.is_light_surface,
        );
        let c_fit = atlas.truncate_plain_text(view.cancel_label, btn_w - 14.0, 8.6, viewport_scale);
        let c_tw = atlas.measure_plain_width(&c_fit, 8.6, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &c_fit,
            cancel_rect[0] + (btn_w - c_tw) * 0.5,
            btn_y + 5.8,
            8.6,
            viewport_scale,
            c_text,
            pal.body_shadow,
        );

        let ok_rgb = if view.destructive {
            pal.destructive_rgb
        } else {
            pal.confirm_accent_rgb
        };
        let (o_fill, o_border, o_text) = if view.selected_confirm {
            (
                [ok_rgb[0], ok_rgb[1], ok_rgb[2], 0.96],
                [
                    (ok_rgb[0] + 0.16).min(1.0),
                    (ok_rgb[1] + 0.16).min(1.0),
                    (ok_rgb[2] + 0.16).min(1.0),
                    1.0,
                ],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                pal.panel_fill,
                [ok_rgb[0], ok_rgb[1], ok_rgb[2], 0.85],
                pal.body_text,
            )
        };
        push_skinned_panel_box(
            out,
            ok_rect,
            None,
            1.0,
            o_fill,
            o_border,
            0.9,
            0.12,
            !pal.is_light_surface,
        );
        let o_fit =
            atlas.truncate_plain_text(view.confirm_label, btn_w - 14.0, 8.6, viewport_scale);
        let o_tw = atlas.measure_plain_width(&o_fit, 8.6, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &o_fit,
            ok_rect[0] + (btn_w - o_tw) * 0.5,
            btn_y + 5.8,
            8.6,
            viewport_scale,
            o_text,
            if view.selected_confirm {
                Some([0.0, 0.0, 0.0, 0.55])
            } else {
                pal.body_shadow
            },
        );

        return vec![
            UiHitRect {
                index: HIT_CONFIRM_CANCEL,
                rect: cancel_rect,
            },
            UiHitRect {
                index: HIT_CONFIRM_OK,
                rect: ok_rect,
            },
        ];
    }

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
/// and page indicator pills (Modern mode wrapper).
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
    push_save_load_slot_overlay_styled(
        out,
        atlas,
        is_save_mode,
        can_toggle_mode,
        rows,
        extras,
        page,
        total_pages,
        viewport_scale,
        &UiRenderStyle::modern(),
    )
}

/// Emits the Save/Load Slot overlay styled with [`UiRenderStyle`], keeping `160×90` thumbnails,
/// timestamps, pagination (`HIT_ACTION_B`/`C`), mode toggle (`HIT_ACTION_A`), Back (`HIT_BACK`),
/// and delete pill hit priority (`HIT_DELETE_BASE + index` before card rect).
#[allow(clippy::too_many_arguments)]
pub fn push_save_load_slot_overlay_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    is_save_mode: bool,
    can_toggle_mode: bool,
    rows: &[LoadSlotRowView<'_>],
    extras: &[SaveSlotCardExtras<'_>],
    page: usize,
    total_pages: usize,
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    let legacy_skin = style.active_legacy_skin();
    let has_native_bg = if let Some(skin) = legacy_skin {
        let bg_slice = if is_save_mode {
            skin.save_bg.as_ref().or(skin.load_bg.as_ref())
        } else {
            skin.load_bg.as_ref().or(skin.save_bg.as_ref())
        };
        if let Some(bg) = bg_slice {
            push_sprite_slice(out, [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT], bg, 1.0, 0);
            true
        } else {
            out.push(QuadCommand::solid_hud(
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [
                    skin.palette.backdrop_tint[0],
                    skin.palette.backdrop_tint[1],
                    skin.palette.backdrop_tint[2],
                    0.95,
                ],
            ));
            false
        }
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.03, 0.04, 0.09, 0.95],
        ));
        false
    };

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
    push_overlay_header_styled(
        out,
        atlas,
        header_title,
        subtitle,
        viewport_scale,
        &mut hits,
        style,
        has_native_bg,
    );

    // Optional Save <-> Load mode toggle button in header (when opened during gameplay)
    if can_toggle_mode {
        let toggle_rect = [VIRTUAL_WIDTH - 134.0, 3.0, 74.0, 15.0];
        hits.push(UiHitRect {
            index: HIT_ACTION_A,
            rect: toggle_rect,
        });
        let tlbl = if is_save_mode {
            "MODE: LOAD"
        } else {
            "MODE: SAVE"
        };
        if let Some(skin) = legacy_skin {
            let pal = skin.palette;
            let border_rgb = if is_save_mode {
                pal.accent_rgb
            } else {
                pal.secondary_accent_rgb
            };
            push_skinned_panel_box(
                out,
                toggle_rect,
                None,
                0.96,
                pal.panel_selected_fill,
                [border_rgb[0], border_rgb[1], border_rgb[2], 1.0],
                0.7,
                0.0,
                !pal.is_light_surface,
            );
            atlas.push_plain_text_styled(
                out,
                tlbl,
                toggle_rect[0] + 9.0,
                toggle_rect[1] + 3.5,
                7.2,
                viewport_scale,
                pal.body_text,
                pal.body_shadow,
            );
        } else {
            let (tbg, tborder) = if is_save_mode {
                ([0.14, 0.30, 0.46, 0.95], [0.56, 0.90, 1.0, 1.0])
            } else {
                ([0.32, 0.22, 0.10, 0.95], [1.0, 0.78, 0.42, 1.0])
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

        let (title_col, body_shadow, label_col, meta_col, muted_col, thumb_border) =
            if let Some(skin) = legacy_skin {
                let pal = skin.palette;
                let card_slice = if r.selected {
                    skin.save_card_selected
                        .as_ref()
                        .or(skin.save_card_frame.as_ref())
                } else {
                    skin.save_card_frame.as_ref()
                };
                let (bg, border, alpha, t_col) = if r.selected {
                    let b_rgb = if is_save_mode {
                        pal.secondary_accent_rgb
                    } else {
                        pal.accent_rgb
                    };
                    (
                        pal.panel_selected_fill,
                        [b_rgb[0], b_rgb[1], b_rgb[2], 1.0],
                        0.98,
                        pal.body_text,
                    )
                } else if !r.populated {
                    (
                        pal.panel_fill,
                        [
                            pal.panel_border[0],
                            pal.panel_border[1],
                            pal.panel_border[2],
                            pal.panel_border[3] * 0.72,
                        ],
                        if has_native_bg { 0.92 } else { 0.80 },
                        pal.muted_text,
                    )
                } else {
                    (
                        pal.panel_fill,
                        pal.panel_border,
                        if has_native_bg { 0.96 } else { 0.92 },
                        pal.body_text,
                    )
                };
                push_skinned_panel_box(
                    out,
                    rect,
                    card_slice,
                    alpha,
                    bg,
                    border,
                    0.9,
                    if card_slice.is_none() { 0.14 } else { 0.0 },
                    !pal.is_light_surface && card_slice.is_none(),
                );
                let l_col = if r.populated || is_save_mode {
                    [
                        pal.read_indicator_rgb[0],
                        pal.read_indicator_rgb[1],
                        pal.read_indicator_rgb[2],
                        1.0,
                    ]
                } else {
                    pal.muted_text
                };
                (
                    t_col,
                    pal.body_shadow,
                    l_col,
                    pal.body_text,
                    pal.muted_text,
                    border,
                )
            } else {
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
                let l_col = if is_save_mode && r.selected {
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
                };
                (
                    title_col,
                    Some([0.0, 0.0, 0.0, 0.72]),
                    l_col,
                    [0.78, 0.92, 0.86, 0.95],
                    [0.64, 0.76, 0.90, 0.88],
                    [0.46, 0.58, 0.76, 0.80],
                )
            };

        // Push delete pill hit rect BEFORE the card rect so forward `.find()` prioritizes delete.
        if r.populated && extra.allow_delete {
            let del_rect = [x + card_w - 24.0, y + card_h - 15.0, 20.0, 11.5];
            hits.push(UiHitRect {
                index: HIT_DELETE_BASE + r.index,
                rect: del_rect,
            });
            if let Some(skin) = legacy_skin {
                let drgb = skin.palette.destructive_rgb;
                push_skinned_panel_box(
                    out,
                    del_rect,
                    None,
                    0.96,
                    [drgb[0], drgb[1], drgb[2], 0.92],
                    [
                        (drgb[0] + 0.14).min(1.0),
                        (drgb[1] + 0.14).min(1.0),
                        (drgb[2] + 0.14).min(1.0),
                        0.95,
                    ],
                    0.6,
                    0.0,
                    false,
                );
                atlas.push_plain_text_styled(
                    out,
                    "DEL",
                    del_rect[0] + 3.0,
                    del_rect[1] + 2.2,
                    6.2,
                    viewport_scale,
                    [1.0, 0.96, 0.96, 1.0],
                    None,
                );
            } else {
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
                let no_prev_bg = legacy_skin.map_or([0.09, 0.13, 0.22, 0.96], |s| {
                    [
                        s.palette.panel_fill[0],
                        s.palette.panel_fill[1],
                        s.palette.panel_fill[2],
                        0.85,
                    ]
                });
                out.push(QuadCommand::solid_hud([tx, ty, tw, th], no_prev_bg));
                atlas.push_plain_text_styled(
                    out,
                    "NO PREVIEW",
                    tx + 20.0,
                    ty + 22.0,
                    7.2,
                    viewport_scale,
                    legacy_skin.map_or([0.64, 0.74, 0.88, 0.85], |_| muted_col),
                    if legacy_skin.is_some() {
                        body_shadow
                    } else {
                        None
                    },
                );
            }
        } else {
            let empty_bg = legacy_skin.map_or([0.04, 0.05, 0.09, 0.96], |s| {
                if s.palette.is_light_surface {
                    [0.88, 0.90, 0.91, 0.85]
                } else {
                    [0.04, 0.05, 0.09, 0.92]
                }
            });
            out.push(QuadCommand::solid_hud([tx, ty, tw, th], empty_bg));
            atlas.push_plain_text_styled(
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
                legacy_skin.map_or([0.46, 0.52, 0.62, 0.80], |_| muted_col),
                if legacy_skin.is_some() {
                    body_shadow
                } else {
                    None
                },
            );
        }
        push_border_frame(out, [tx, ty, tw, th], 0.8, thumb_border);

        // Right: Slot header, Disc ID, Chapter + Play Time, Preview, optional timestamp
        let rx = tx + tw + 6.0;
        let right_w = (x + card_w - rx - 5.0).max(40.0);
        let label_fit = atlas.truncate_plain_text(r.label, right_w - 48.0, 8.0, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &label_fit,
            rx,
            y + 5.5,
            8.0,
            viewport_scale,
            label_col,
            body_shadow,
        );

        if r.populated {
            if !r.disc_id.is_empty() {
                let disc_fit = atlas.truncate_plain_text(r.disc_id, 52.0, 6.6, viewport_scale);
                let dw = atlas.measure_plain_width(&disc_fit, 6.6, viewport_scale);
                atlas.push_plain_text_styled(
                    out,
                    &disc_fit,
                    x + card_w - dw - 5.0,
                    y + 6.2,
                    6.6,
                    viewport_scale,
                    muted_col,
                    None,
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
            atlas.push_plain_text_styled(
                out,
                &meta_fit,
                rx,
                y + 18.0,
                7.0,
                viewport_scale,
                meta_col,
                None,
            );

            let preview_src = if !r.dialogue_preview.is_empty() {
                r.dialogue_preview
            } else {
                r.summary
            };
            let wrapped_prev = atlas.wrap_lines(preview_src, right_w, 7.0, viewport_scale);
            if let Some(l1) = wrapped_prev.first() {
                atlas.push_plain_text_styled(
                    out,
                    l1,
                    rx,
                    y + 30.0,
                    7.0,
                    viewport_scale,
                    title_col,
                    None,
                );
            }
            if wrapped_prev.len() > 1 {
                let l2_raw = wrapped_prev[1..].join(" ");
                let l2_w = if extra.allow_delete && extra.saved_at_label.is_empty() {
                    right_w - 24.0
                } else {
                    right_w
                };
                let l2 = atlas.truncate_plain_text(&l2_raw, l2_w, 7.0, viewport_scale);
                atlas.push_plain_text_styled(
                    out,
                    &l2,
                    rx,
                    y + 41.0,
                    7.0,
                    viewport_scale,
                    title_col,
                    None,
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
                atlas.push_plain_text_styled(
                    out,
                    &stamp,
                    rx,
                    y + 53.5,
                    6.2,
                    viewport_scale,
                    muted_col,
                    None,
                );
            }
        } else {
            atlas.push_plain_text_styled(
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
                legacy_skin.map_or([0.52, 0.58, 0.68, 0.78], |_| muted_col),
                None,
            );
        }
    }

    // Bottom pagination & navigation footer with page pills
    let fy = VIRTUAL_HEIGHT - 22.0;
    let total_p = total_pages.max(1);
    let page_txt = format!("Page {}/{}  |  Esc: Back", page + 1, total_p);
    if let Some(skin) = legacy_skin {
        let pal = skin.palette;
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 22.0],
            [
                pal.footer_fill[0],
                pal.footer_fill[1],
                pal.footer_fill[2],
                if has_native_bg {
                    pal.footer_fill[3] * 0.85
                } else {
                    pal.footer_fill[3]
                },
            ],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 0.9],
            [
                pal.accent_rgb[0],
                pal.accent_rgb[1],
                pal.accent_rgb[2],
                0.65,
            ],
        ));
        atlas.push_plain_text_styled(
            out,
            &page_txt,
            12.0,
            fy + 6.0,
            7.4,
            viewport_scale,
            pal.footer_text,
            if pal.is_light_surface {
                None
            } else {
                pal.body_shadow
            },
        );
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 22.0],
            [0.05, 0.08, 0.15, 0.95],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 0.9],
            [0.44, 0.70, 0.96, 0.55],
        ));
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
    }

    // Compact page indicator dots/pills centered in footer
    if total_p > 1 {
        let dot_count = total_p.min(10);
        let dot_w = 10.0;
        let dot_gap = 4.0;
        let total_dw = dot_count as f32 * dot_w + (dot_count - 1) as f32 * dot_gap;
        let mut dx = (VIRTUAL_WIDTH - total_dw) * 0.5;
        let (dot_on, dot_off) =
            legacy_skin.map_or(([0.56, 0.90, 1.0, 1.0], [0.24, 0.32, 0.46, 0.85]), |s| {
                let p = s.palette;
                (
                    [p.accent_rgb[0], p.accent_rgb[1], p.accent_rgb[2], 1.0],
                    [p.muted_text[0], p.muted_text[1], p.muted_text[2], 0.45],
                )
            });
        for p_idx in 0..dot_count {
            let active = p_idx == page;
            out.push(QuadCommand::solid_hud(
                [dx, fy + 8.0, dot_w, 5.5],
                if active { dot_on } else { dot_off },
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
            if let Some(skin) = legacy_skin {
                let pal = skin.palette;
                push_skinned_panel_box(
                    out,
                    brect,
                    None,
                    0.96,
                    pal.panel_selected_fill,
                    pal.panel_selected_border,
                    0.7,
                    0.0,
                    !pal.is_light_surface,
                );
                atlas.push_plain_text_styled(
                    out,
                    lbl,
                    bx + 8.0,
                    fy + 6.5,
                    7.2,
                    viewport_scale,
                    pal.body_text,
                    pal.body_shadow,
                );
            } else {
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
