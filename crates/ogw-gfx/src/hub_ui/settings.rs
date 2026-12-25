use super::{
    push_overlay_header_styled, push_styled_scrollbar, SETTINGS_SLIDER_W, SETTINGS_SLIDER_X,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::ui_skin::{push_skinned_panel_box, push_sprite_slice, UiRenderStyle};
use crate::vn_ui::{push_panel_box, UiHitRect};

/// Interactive Settings row view model.
pub struct SettingsRowView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub value_text: &'a str,
    /// Optional `0.0..=1.0` fill bar (for volume sliders / speed / delay).
    pub bar_fill: Option<f32>,
    pub selected: bool,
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
    push_settings_overlay_ui_styled(
        out,
        atlas,
        rows,
        footer_note,
        viewport_scale,
        &UiRenderStyle::modern(),
    )
}

/// Emits the Settings overlay styled with [`UiRenderStyle`], preserving exact
/// [`SETTINGS_SLIDER_X`] (`224.0`) and [`SETTINGS_SLIDER_W`] (`136.0`) geometry for pointer
/// click/drag hit-testing.
pub fn push_settings_overlay_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rows: &[SettingsRowView<'_>],
    footer_note: &str,
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    let legacy_skin = style.active_legacy_skin();
    let has_native_bg = if let Some(skin) = legacy_skin {
        if let Some(ref bg) = skin.settings_bg {
            push_sprite_slice(out, [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT], bg, 1.0, 0);
            true
        } else {
            out.push(QuadCommand::solid_hud(
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [
                    skin.palette.backdrop_tint[0],
                    skin.palette.backdrop_tint[1],
                    skin.palette.backdrop_tint[2],
                    0.96,
                ],
            ));
            false
        }
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.03, 0.04, 0.09, 0.96],
        ));
        false
    };

    let mut hits = Vec::new();
    push_overlay_header_styled(
        out,
        atlas,
        "SETTINGS",
        "Left/Right or Click: Adjust  |  Esc: Save & Back",
        viewport_scale,
        &mut hits,
        style,
        has_native_bg,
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

        let (label_col, value_col, toggle_col, body_shadow) = if let Some(skin) = legacy_skin {
            let pal = skin.palette;
            let row_slice = if row.selected {
                skin.settings_row_selected
                    .as_ref()
                    .or(skin.settings_row_normal.as_ref())
            } else {
                skin.settings_row_normal.as_ref()
            };
            let (bg, border, alpha) = if row.selected {
                (pal.panel_selected_fill, pal.panel_selected_border, 0.96)
            } else {
                (pal.panel_fill, pal.panel_border, 0.88)
            };
            push_skinned_panel_box(
                out,
                rect,
                row_slice,
                alpha,
                bg,
                border,
                0.8,
                0.0,
                row.selected && !pal.is_light_surface && row_slice.is_none(),
            );
            if row.selected && skin.settings_row_selected.is_none() {
                out.push(QuadCommand::solid_hud(
                    [rect[0], rect[1], 3.0, row_h],
                    [pal.accent_rgb[0], pal.accent_rgb[1], pal.accent_rgb[2], 1.0],
                ));
            }
            (
                pal.body_text,
                pal.body_text,
                [
                    pal.read_indicator_rgb[0],
                    pal.read_indicator_rgb[1],
                    pal.read_indicator_rgb[2],
                    1.0,
                ],
                pal.body_shadow,
            )
        } else {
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
            (
                [0.95, 0.97, 1.0, 1.0],
                [0.86, 0.96, 1.0, 1.0],
                [0.72, 0.96, 0.84, 1.0],
                Some([0.0, 0.0, 0.0, 0.72]),
            )
        };

        let lbl_fit = atlas.truncate_plain_text(row.label, 192.0, 8.4, viewport_scale);
        atlas.push_plain_text_styled(
            out,
            &lbl_fit,
            rect[0] + 10.0,
            y + 5.5,
            8.4,
            viewport_scale,
            label_col,
            body_shadow,
        );

        if let Some(fill) = row.bar_fill {
            let f = fill.clamp(0.0, 1.0);
            let bx = SETTINGS_SLIDER_X;
            let bw = SETTINGS_SLIDER_W;
            let by = y + 8.2;

            if let Some(skin) = legacy_skin {
                let pal = skin.palette;
                if let Some(ref tr) = skin.settings_slider_track {
                    push_sprite_slice(out, [bx, by - 0.4, bw, 6.0], tr, 1.0, 0);
                    out.push(QuadCommand::solid_hud(
                        [bx, by + 0.6, bw * f, 4.0],
                        [
                            pal.accent_rgb[0],
                            pal.accent_rgb[1],
                            pal.accent_rgb[2],
                            if row.selected { 0.88 } else { 0.70 },
                        ],
                    ));
                } else {
                    let track_fill = if pal.is_light_surface {
                        [0.82, 0.85, 0.84, 0.92]
                    } else {
                        [0.09, 0.13, 0.22, 0.96]
                    };
                    push_panel_box(
                        out,
                        [bx, by, bw, 5.2],
                        track_fill,
                        pal.panel_border,
                        0.6,
                        0.0,
                        false,
                    );
                    out.push(QuadCommand::solid_hud(
                        [bx, by, bw * f, 5.2],
                        [
                            pal.accent_rgb[0],
                            pal.accent_rgb[1],
                            pal.accent_rgb[2],
                            if row.selected { 1.0 } else { 0.85 },
                        ],
                    ));
                }
                if let Some(ref kn) = skin.settings_slider_knob {
                    let knob_x = (bx + bw * f - 4.0).clamp(bx - 4.0, bx + bw - 4.0);
                    push_sprite_slice(out, [knob_x, by - 2.8, 8.0, 10.8], kn, 1.0, 0);
                } else {
                    let knob_x = bx + bw * f - 2.6;
                    push_panel_box(
                        out,
                        [knob_x, by - 2.4, 5.2, 10.0],
                        if pal.is_light_surface {
                            [1.0, 1.0, 1.0, 1.0]
                        } else {
                            [0.92, 0.97, 1.0, 1.0]
                        },
                        [pal.accent_rgb[0], pal.accent_rgb[1], pal.accent_rgb[2], 1.0],
                        0.7,
                        0.0,
                        false,
                    );
                }
            } else {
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
            }

            let val_fit = atlas.truncate_plain_text(row.value_text, 72.0, 8.2, viewport_scale);
            atlas.push_plain_text_styled(
                out,
                &val_fit,
                bx + bw + 12.0,
                y + 5.5,
                8.2,
                viewport_scale,
                value_col,
                body_shadow,
            );
        } else {
            let val_fit = atlas.truncate_plain_text(
                row.value_text,
                (row_w - 224.0).max(60.0),
                8.2,
                viewport_scale,
            );
            atlas.push_plain_text_styled(
                out,
                &val_fit,
                SETTINGS_SLIDER_X,
                y + 5.5,
                8.2,
                viewport_scale,
                toggle_col,
                body_shadow,
            );
        }
    }

    if needs_scroll {
        let track_x = VIRTUAL_WIDTH - 16.0;
        let track_y = start_y;
        let track_h = VISIBLE_ROWS as f32 * (row_h + gap) - gap;
        let thumb_h = (track_h * (VISIBLE_ROWS as f32 / total as f32)).max(16.0);
        let max_scroll = (total - VISIBLE_ROWS).max(1) as f32;
        let thumb_y = track_y + (track_h - thumb_h) * (scroll_start as f32 / max_scroll);
        if let Some(skin) = legacy_skin {
            let pal = skin.palette;
            push_styled_scrollbar(
                out,
                [track_x, track_y, 4.0, track_h],
                thumb_y,
                thumb_h,
                skin.scrollbar_track.as_ref(),
                skin.scrollbar_thumb.as_ref(),
                [
                    pal.panel_fill[0],
                    pal.panel_fill[1],
                    pal.panel_fill[2],
                    0.85,
                ],
                [
                    pal.accent_rgb[0],
                    pal.accent_rgb[1],
                    pal.accent_rgb[2],
                    0.92,
                ],
            );
        } else {
            push_styled_scrollbar(
                out,
                [track_x, track_y, 4.0, track_h],
                thumb_y,
                thumb_h,
                None,
                None,
                [0.10, 0.14, 0.22, 0.85],
                [0.48, 0.82, 1.0, 0.92],
            );
        }
    }

    let fy = VIRTUAL_HEIGHT - 19.0;
    let foot_fit =
        atlas.truncate_plain_text(footer_note, VIRTUAL_WIDTH - 32.0, 7.3, viewport_scale);
    if let Some(skin) = legacy_skin {
        let pal = skin.palette;
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 19.0],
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
            [0.0, fy, VIRTUAL_WIDTH, 0.8],
            [
                pal.accent_rgb[0],
                pal.accent_rgb[1],
                pal.accent_rgb[2],
                0.60,
            ],
        ));
        atlas.push_plain_text_styled(
            out,
            &foot_fit,
            16.0,
            fy + 5.0,
            7.3,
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
            [0.0, fy, VIRTUAL_WIDTH, 19.0],
            [0.05, 0.08, 0.14, 0.94],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, fy, VIRTUAL_WIDTH, 0.8],
            [0.44, 0.70, 0.96, 0.50],
        ));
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
    }

    hits
}
