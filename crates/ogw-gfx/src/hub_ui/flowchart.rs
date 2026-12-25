use super::{push_overlay_header_styled, push_styled_scrollbar, HIT_ACTION_A};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::ui_skin::{push_skinned_panel_box, push_sprite_slice, UiRenderStyle};
use crate::vn_ui::{push_border_frame, push_panel_box, UiHitRect};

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

/// Emits the interactive **Route Flowchart** graph overlay in virtual `480×272` space with
/// node cards, directed edge connectors, lock badges, and bottom jump details (Modern wrapper).
pub fn push_flowchart_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &FlowchartOverlayView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_flowchart_overlay_ui_styled(out, atlas, view, viewport_scale, &UiRenderStyle::modern())
}

/// Emits the **Route Flowchart** graph overlay styled with [`UiRenderStyle`], keeping all nodes
/// and orthogonal edge connectors strictly clipped inside the inner graph viewport.
pub fn push_flowchart_overlay_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &FlowchartOverlayView<'_>,
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    let legacy_skin = style.active_legacy_skin();
    let has_native_bg = if let Some(skin) = legacy_skin {
        if let Some(ref bg) = skin.flowchart_bg {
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
            [0.03, 0.04, 0.08, 0.96],
        ));
        false
    };

    let mut hits = Vec::new();
    push_overlay_header_styled(
        out,
        atlas,
        view.header_title,
        view.progress_label,
        viewport_scale,
        &mut hits,
        style,
        has_native_bg,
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
    if let Some(skin) = legacy_skin {
        let pal = skin.palette;
        let veil_alpha = if has_native_bg { 0.56 } else { 0.90 };
        out.push(QuadCommand::solid_hud(
            [canvas_x, canvas_y, canvas_w, canvas_h],
            [
                pal.panel_fill[0],
                pal.panel_fill[1],
                pal.panel_fill[2],
                veil_alpha,
            ],
        ));
        push_border_frame(
            out,
            [canvas_x, canvas_y, canvas_w, canvas_h],
            0.7,
            [
                pal.panel_border[0],
                pal.panel_border[1],
                pal.panel_border[2],
                0.55,
            ],
        );
    } else {
        out.push(QuadCommand::solid_hud(
            [canvas_x, canvas_y, canvas_w, canvas_h],
            [0.04, 0.06, 0.11, 0.95],
        ));
    }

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

        let col = if let Some(skin) = legacy_skin {
            let pal = skin.palette;
            if a.selected || b.selected {
                [
                    pal.accent_rgb[0],
                    pal.accent_rgb[1],
                    pal.accent_rgb[2],
                    0.96,
                ]
            } else if a.unlocked && b.unlocked {
                [
                    pal.panel_border[0],
                    pal.panel_border[1],
                    pal.panel_border[2],
                    0.82,
                ]
            } else {
                [
                    pal.muted_text[0],
                    pal.muted_text[1],
                    pal.muted_text[2],
                    0.50,
                ]
            }
        } else if a.selected || b.selected {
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
        let (meta_col, title_col, title_shadow) = if let Some(skin) = legacy_skin {
            let pal = skin.palette;
            let (bg, border, alpha, t_col) = if n.selected {
                (
                    pal.panel_selected_fill,
                    pal.panel_selected_border,
                    0.98,
                    pal.body_text,
                )
            } else if n.unlocked {
                (pal.panel_fill, [ar, ag, ab, 0.90], 0.94, pal.body_text)
            } else {
                (
                    pal.panel_fill,
                    [
                        pal.muted_text[0],
                        pal.muted_text[1],
                        pal.muted_text[2],
                        0.60,
                    ],
                    0.76,
                    pal.muted_text,
                )
            };
            push_skinned_panel_box(
                out,
                clipped_rect,
                skin.flowchart_node_frame.as_ref(),
                alpha,
                bg,
                border,
                border_t,
                0.0,
                false,
            );
            if skin.flowchart_node_frame.is_some() && n.selected {
                push_border_frame(out, clipped_rect, border_t, pal.panel_selected_border);
            }
            let m_col = if pal.is_light_surface {
                [ar * 0.72, ag * 0.72, ab * 0.72, 0.98]
            } else {
                [ar.max(0.55), ag.max(0.55), ab.max(0.55), 0.95]
            };
            (m_col, t_col, pal.body_shadow)
        } else {
            let (bg, border, t_col) = if n.selected {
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
            (
                [ar.max(0.55), ag.max(0.55), ab.max(0.55), 0.95],
                t_col,
                Some([0.0, 0.0, 0.0, 0.72]),
            )
        };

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
                atlas.push_plain_text_styled(
                    out,
                    &top_fit,
                    nx + 6.0,
                    ny + 3.0,
                    6.8,
                    viewport_scale,
                    meta_col,
                    None,
                );
            }
            if ny + 14.0 >= canvas_top && ny + 24.0 <= canvas_bottom - border_t {
                let lbl = if n.unlocked { n.title } else { "???" };
                let lbl_fit = atlas.truncate_plain_text(lbl, text_avail_w, 7.8, viewport_scale);
                atlas.push_plain_text_styled(
                    out,
                    &lbl_fit,
                    nx + 6.0,
                    ny + 14.5,
                    7.8,
                    viewport_scale,
                    title_col,
                    title_shadow,
                );
            }
        }
    }

    // Horizontal & vertical scroll indicator bars inside flowchart canvas
    let max_col = view.nodes.iter().map(|n| n.column).max().unwrap_or(0);
    let max_row = view.nodes.iter().map(|n| n.row).max().unwrap_or(0);
    let content_w = (max_col + 1) as f32 * col_pitch + 24.0;
    let content_h = (max_row + 1) as f32 * row_pitch + 20.0;
    let (sb_track, sb_thumb) =
        legacy_skin.map_or(([0.12, 0.16, 0.24, 0.85], [0.52, 0.82, 1.0, 0.90]), |s| {
            let p = s.palette;
            (
                [p.panel_fill[0], p.panel_fill[1], p.panel_fill[2], 0.85],
                [p.accent_rgb[0], p.accent_rgb[1], p.accent_rgb[2], 0.92],
            )
        });
    if content_w > canvas_w {
        let track_w = canvas_w - 14.0;
        let tx = canvas_x + 4.0;
        let ty = canvas_y + canvas_h - 4.5;
        out.push(QuadCommand::solid_hud([tx, ty, track_w, 3.0], sb_track));
        let thumb_w = (track_w * (canvas_w / content_w)).clamp(20.0, track_w);
        let frac = (view.scroll_x / (content_w - canvas_w).max(1.0)).clamp(0.0, 1.0);
        out.push(QuadCommand::solid_hud(
            [tx + frac * (track_w - thumb_w), ty, thumb_w, 3.0],
            sb_thumb,
        ));
    }
    if content_h > canvas_h {
        let track_h = canvas_h - 12.0;
        let tx = canvas_x + canvas_w - 4.0;
        let ty = canvas_y + 4.0;
        let thumb_h = (track_h * (canvas_h / content_h)).clamp(18.0, track_h);
        let frac = (view.scroll_y / (content_h - canvas_h).max(1.0)).clamp(0.0, 1.0);
        push_styled_scrollbar(
            out,
            [tx, ty, 3.0, track_h],
            ty + frac * (track_h - thumb_h),
            thumb_h,
            legacy_skin.and_then(|s| s.scrollbar_track.as_ref()),
            legacy_skin.and_then(|s| s.scrollbar_thumb.as_ref()),
            sb_track,
            sb_thumb,
        );
    }

    // 3. Bottom detail bar for the highlighted node
    let foot_y = 226.0;
    let dt_fit = atlas.truncate_plain_text(
        view.selected_detail_title,
        VIRTUAL_WIDTH - 122.0,
        9.0,
        viewport_scale,
    );
    let dm_fit = atlas.truncate_plain_text(
        view.selected_detail_meta,
        VIRTUAL_WIDTH - 122.0,
        7.5,
        viewport_scale,
    );
    let jbtn = [VIRTUAL_WIDTH - 96.0, foot_y + 9.0, 82.0, 22.0];
    hits.push(UiHitRect {
        index: HIT_ACTION_A,
        rect: jbtn,
    });
    let jlbl = if view.selected_unlocked {
        "JUMP ▶"
    } else {
        "LOCKED"
    };

    if let Some(skin) = legacy_skin {
        let pal = skin.palette;
        out.push(QuadCommand::solid_hud(
            [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 40.0],
            [
                pal.footer_fill[0],
                pal.footer_fill[1],
                pal.footer_fill[2],
                if has_native_bg {
                    pal.footer_fill[3] * 0.90
                } else {
                    pal.footer_fill[3]
                },
            ],
        ));
        out.push(QuadCommand::solid_hud(
            [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 1.2],
            [
                pal.accent_rgb[0],
                pal.accent_rgb[1],
                pal.accent_rgb[2],
                0.80,
            ],
        ));
        atlas.push_plain_text_styled(
            out,
            &dt_fit,
            16.0,
            foot_y + 5.0,
            9.0,
            viewport_scale,
            pal.body_text,
            pal.body_shadow,
        );
        atlas.push_plain_text_styled(
            out,
            &dm_fit,
            16.0,
            foot_y + 20.0,
            7.5,
            viewport_scale,
            pal.muted_text,
            None,
        );

        let (jbg, jborder, jcol) = if view.selected_unlocked {
            (
                pal.panel_selected_fill,
                pal.panel_selected_border,
                pal.body_text,
            )
        } else {
            (pal.panel_fill, pal.panel_border, pal.muted_text)
        };
        push_skinned_panel_box(
            out,
            jbtn,
            None,
            1.0,
            jbg,
            jborder,
            0.9,
            0.12,
            !pal.is_light_surface,
        );
        atlas.push_plain_text_styled(
            out,
            jlbl,
            jbtn[0] + 18.0,
            jbtn[1] + 6.0,
            8.6,
            viewport_scale,
            jcol,
            pal.body_shadow,
        );
    } else {
        out.push(QuadCommand::solid_hud(
            [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 40.0],
            [0.07, 0.10, 0.18, 0.96],
        ));
        out.push(QuadCommand::solid_hud(
            [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 1.2],
            [0.48, 0.74, 0.98, 0.72],
        ));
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

        let (jbg, jborder) = if view.selected_unlocked {
            ([0.16, 0.36, 0.56, 0.95], [0.58, 0.92, 1.0, 1.0])
        } else {
            ([0.12, 0.12, 0.16, 0.78], [0.42, 0.42, 0.50, 0.65])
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
    }

    hits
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
