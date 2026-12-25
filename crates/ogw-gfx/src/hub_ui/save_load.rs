use super::{
    push_overlay_header, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_CONFIRM_CANCEL,
    HIT_CONFIRM_OK, HIT_DELETE_BASE,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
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
