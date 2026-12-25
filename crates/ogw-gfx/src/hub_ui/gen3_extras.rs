use super::{
    HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E, HIT_ACTION_F,
    HIT_ACTION_G, HIT_ACTION_H, HIT_ACTION_I, HIT_ACTION_J, HIT_ACTION_K, HIT_ACTION_L,
    HIT_ACTION_M, HIT_ACTION_N, HIT_ACTION_O, HIT_ACTION_P, HIT_ACTION_Q, HIT_ACTION_R,
    HIT_SUBTAB_BASE,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::vn_ui::{push_border_frame, push_panel_box, UiHitRect};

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
    pub accessory_label: &'a str,
    pub accessory_index: usize,
    pub accessory_count: usize,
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
    pub filter_index: usize,
    pub filter_counts: [usize; 4],
    pub schedule_summary: &'a str,
    pub event_badges: &'a [String],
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
    let py = 46.0;
    let pw = 154.0;
    let ph = 195.0;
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
        py + 4.5,
        7.4,
        viewport_scale,
        [0.68, 0.92, 1.0, 0.98],
        true,
    );
    if !view.heroine_label.is_empty() {
        let hero_fit = atlas.truncate_plain_text(view.heroine_label, 52.0, 6.2, viewport_scale);
        let hw = atlas.measure_plain_width(&hero_fit, 6.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &hero_fit,
            px + pw - hw - 7.0,
            py + 5.2,
            6.2,
            viewport_scale,
            [1.0, 0.86, 0.56, 0.94],
            false,
        );
    }

    let rows: [(&str, &str, usize, usize, usize, usize); 5] = [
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
        (
            "ACCESSORY",
            view.accessory_label,
            view.accessory_index,
            view.accessory_count,
            HIT_ACTION_Q,
            HIT_ACTION_R,
        ),
    ];

    let mut ry = py + 16.5;
    let row_h = 28.5;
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
            rect[1] + 2.2,
            6.1,
            viewport_scale,
            [0.72, 0.88, 1.0, 0.92],
            false,
        );

        let btn_w = 15.0;
        let btn_h = 13.5;
        let btn_y = rect[1] + 12.2;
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
                br[0] + 3.8,
                br[1] + 2.8,
                6.5,
                viewport_scale,
                [1.0, 1.0, 1.0, 0.96],
                true,
            );
        }

        let val_max_w = (rect[2] - btn_w * 2.0 - 16.0).max(40.0);
        let val_fit = atlas.truncate_plain_text(value, val_max_w, 6.8, viewport_scale);
        let val_w = atlas.measure_plain_width(&val_fit, 6.8, viewport_scale);
        let val_x = prev_rect[0] + btn_w + ((val_max_w + 8.0) - val_w).max(0.0) * 0.5;
        atlas.push_plain_text(
            out,
            &val_fit,
            val_x,
            btn_y + 2.6,
            6.8,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        ry += row_h + 2.5;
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
        ry + 1.5,
        6.4,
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
        6.0,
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

    let turn_lbl = if view.auto_turntable {
        "TURN:ON"
    } else {
        "TURN:OFF"
    };
    let buttons = [
        (HIT_ACTION_I, "◀ORB", 31.0, false),
        (HIT_ACTION_J, "ORB▶", 31.0, false),
        (HIT_ACTION_K, "Z-", 19.0, false),
        (HIT_ACTION_L, "Z+", 19.0, false),
        (HIT_ACTION_N, turn_lbl, 44.0, view.auto_turntable),
        (HIT_ACTION_O, "RESET", 30.0, false),
        (HIT_ACTION_P, "SNAP", 28.0, false),
        (HIT_ACTION_M, "HIDE HUD", 42.0, false),
    ];
    let btn_gap = 2.5;
    let total_btn_w: f32 =
        buttons.iter().map(|(_, _, w, _)| *w).sum::<f32>() + (buttons.len() - 1) as f32 * btn_gap;
    let mut bx = VIRTUAL_WIDTH - 12.0 - total_btn_w;
    let hint_max_w = (bx - 18.0).max(40.0);
    let hint_fit = atlas.truncate_plain_text(
        "Drag: Orbit | H: HUD | P: Snap",
        hint_max_w,
        6.1,
        viewport_scale,
    );
    atlas.push_plain_text(
        out,
        &hint_fit,
        13.0,
        bar_y + 6.4,
        6.1,
        viewport_scale,
        [0.78, 0.88, 0.98, 0.92],
        false,
    );
    for (hit_id, lbl, bw, active) in buttons {
        let rect = [bx, bar_y + 3.0, bw, 14.0];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        let (bg, border) = if active {
            ([0.16, 0.34, 0.48, 0.96], [0.56, 0.92, 1.0, 1.0])
        } else if hit_id == HIT_ACTION_P {
            ([0.12, 0.32, 0.24, 0.94], [0.48, 0.94, 0.72, 0.94])
        } else if hit_id == HIT_ACTION_M {
            ([0.24, 0.18, 0.10, 0.92], [1.0, 0.78, 0.44, 0.90])
        } else {
            ([0.09, 0.14, 0.24, 0.92], [0.48, 0.68, 0.90, 0.80])
        };
        push_panel_box(out, rect, bg, border, 0.6, 0.0, active);
        let tw = atlas.measure_plain_width(lbl, 6.0, viewport_scale);
        atlas.push_plain_text(
            out,
            lbl,
            bx + (bw - tw).max(1.5) * 0.5,
            bar_y + 6.4,
            6.0,
            viewport_scale,
            [1.0, 0.98, 0.94, 1.0],
            true,
        );
        bx += bw + btn_gap;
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

    // Filter pills (`HIT_ACTION_C..=F`) + compact schedule/event metadata strip (`y = 65`)
    let filter_defs = [
        (HIT_ACTION_C, "All", view.filter_counts[0], 0usize),
        (HIT_ACTION_D, "Choices", view.filter_counts[1], 1),
        (HIT_ACTION_E, "Events", view.filter_counts[2], 2),
        (HIT_ACTION_F, "Photos", view.filter_counts[3], 3),
    ];
    let mut fx = 12.0;
    let fy_strip = 64.5;
    for (hit_id, label, count, f_idx) in filter_defs {
        let txt = format!("{label} ({count})");
        let bw = (atlas.measure_plain_width(&txt, 6.1, viewport_scale) + 9.0).max(38.0);
        let rect = [fx, fy_strip, bw, 14.5];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        let active = view.filter_index == f_idx;
        let (bg, border, col) = if active {
            (
                [0.14, 0.34, 0.44, 0.96],
                [0.52, 0.94, 0.98, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.06, 0.09, 0.16, 0.88],
                [0.34, 0.46, 0.64, 0.65],
                [0.78, 0.86, 0.95, 0.92],
            )
        };
        push_panel_box(out, rect, bg, border, 0.65, 0.0, active);
        let tw = atlas.measure_plain_width(&txt, 6.1, viewport_scale);
        atlas.push_plain_text(
            out,
            &txt,
            fx + (bw - tw).max(2.0) * 0.5,
            fy_strip + 3.8,
            6.1,
            viewport_scale,
            col,
            active,
        );
        fx += bw + 3.0;
    }

    let strip_x = (fx + 3.0).min(VIRTUAL_WIDTH - 96.0);
    let strip_w = (VIRTUAL_WIDTH - 12.0 - strip_x).max(84.0);
    push_panel_box(
        out,
        [strip_x, fy_strip, strip_w, 14.5],
        [0.05, 0.08, 0.15, 0.90],
        [0.34, 0.50, 0.72, 0.60],
        0.6,
        0.0,
        false,
    );
    let sum_max_w = (strip_w - 12.0).max(40.0);
    let sum_fit = atlas.truncate_plain_text(view.schedule_summary, sum_max_w, 5.9, viewport_scale);
    let sum_w = atlas.push_plain_text(
        out,
        &sum_fit,
        strip_x + 5.0,
        fy_strip + 4.0,
        5.9,
        viewport_scale,
        [0.76, 0.88, 1.0, 0.94],
        false,
    );
    let mut bx = strip_x + sum_w + 10.0;
    for badge in view.event_badges.iter().take(2) {
        let b_fit = atlas.truncate_plain_text(badge, 62.0, 5.6, viewport_scale);
        let bw = (atlas.measure_plain_width(&b_fit, 5.6, viewport_scale) + 7.0).min(66.0);
        if bx + bw > VIRTUAL_WIDTH - 16.0 {
            break;
        }
        push_panel_box(
            out,
            [bx, fy_strip + 2.0, bw, 10.5],
            [0.14, 0.22, 0.36, 0.92],
            [0.48, 0.76, 0.98, 0.76],
            0.5,
            0.0,
            false,
        );
        atlas.push_plain_text(
            out,
            &b_fit,
            bx + 3.5,
            fy_strip + 3.8,
            5.6,
            viewport_scale,
            [0.92, 0.96, 1.0, 0.96],
            false,
        );
        bx += bw + 3.0;
    }

    // Scrollable post timeline region (`y = 82..248`)
    let list_x = 12.0;
    let list_y = 82.0;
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
