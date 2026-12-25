use ogw_script::DialogueLine;

use super::{push_panel_box, UiHitRect};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, TextRenderOptions};

/// View model passed to `build_vn_ui_quads` for a dialogue box frame.
pub struct DialogueBoxView<'a> {
    pub speaker: Option<&'a str>,
    pub line: &'a DialogueLine,
    pub revealed_chars: usize,
    pub typewriter_complete: bool,
    pub is_notice: bool,
    pub already_read: bool,
    pub window_alpha: f32,
    pub auto_mode: bool,
    pub skip_read_mode: bool,
    pub voice_mouth_open: f32,
    /// Optional left horizontal inset inside the dialogue box (e.g. for Gen 3.0 `window_face`).
    pub text_left_inset: f32,
}

/// Single choice option for `build_choice_menu_quads`.
pub struct ChoiceButtonView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub visited: bool,
    pub enabled: bool,
    pub selected: bool,
}

/// Single O.I.S. choice icon option.
pub struct OisChoiceButtonView {
    pub index: usize,
    pub icon_id: u32,
    pub visited: bool,
    pub selected: bool,
}

/// Active Tsukkomi timed prompt HUD view.
pub struct TsukkomiHudView {
    pub rect: [i32; 4],
    pub progress: f32,
}

/// Emits crisp HiDPI dialogue box, speaker nameplate, ruby-formatted dialogue text, and status badges
/// in virtual `480×272` PSP space using default [`TextRenderOptions`].
pub fn push_dialogue_box_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DialogueBoxView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
) {
    push_dialogue_box_ui_with_options(
        out,
        atlas,
        view,
        viewport_scale,
        blink_phase,
        TextRenderOptions::default(),
    );
}

/// Emits crisp HiDPI dialogue box, speaker nameplate, ruby-formatted dialogue text, and status badges
/// with configurable [`TextRenderOptions`] (ruby toggle/scale, font scale, line height).
pub fn push_dialogue_box_ui_with_options(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DialogueBoxView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
    options: TextRenderOptions,
) {
    let alpha = view.window_alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 {
        return;
    }

    let box_x = 12.0;
    let box_y = 188.0;
    let box_w = VIRTUAL_WIDTH - 24.0;
    let box_h = 76.0;

    let border_col = if view.is_notice {
        [0.95, 0.78, 0.32, 0.88 * alpha]
    } else if view.already_read {
        [0.44, 0.76, 0.98, 0.80 * alpha]
    } else {
        [0.70, 0.82, 0.96, 0.80 * alpha]
    };
    let bg_col = if view.is_notice {
        [0.14, 0.11, 0.05, 0.88 * alpha]
    } else {
        [0.05, 0.07, 0.13, 0.84 * alpha]
    };

    push_panel_box(
        out,
        [box_x, box_y, box_w, box_h],
        bg_col,
        border_col,
        1.0,
        0.32 * alpha,
        true,
    );
    // Subtle top accent bar inside dialogue panel
    out.push(QuadCommand::solid_hud(
        [box_x, box_y, box_w, 1.5],
        [border_col[0], border_col[1], border_col[2], 0.92 * alpha],
    ));

    // Speaker nameplate pill above the dialogue box (left-aligned, truncated cleanly)
    let pill_h = 16.5;
    let pill_y = box_y - pill_h - 1.5;
    if let Some(speaker) = view.speaker {
        let name_size = 10.0;
        let max_pill_w = 220.0;
        let label =
            atlas.truncate_plain_text(speaker, max_pill_w - 20.0, name_size, viewport_scale);
        let text_w = atlas.measure_plain_width(&label, name_size, viewport_scale);
        let pill_w = (text_w + 20.0).clamp(58.0, max_pill_w);
        let pill_x = box_x + 4.0;

        push_panel_box(
            out,
            [pill_x, pill_y, pill_w, pill_h],
            [0.07, 0.11, 0.20, 0.92 * alpha],
            border_col,
            1.0,
            0.26 * alpha,
            true,
        );
        atlas.push_plain_text(
            out,
            &label,
            pill_x + 10.0,
            pill_y + 2.8,
            name_size,
            viewport_scale,
            [1.0, 0.96, 0.84, alpha],
            true,
        );
    }

    // Status pills (AUTO / SKIP / 既読 / voice meter) sit cleanly ABOVE the dialogue box,
    // right-aligned on the nameplate row so they NEVER overlap line 1 of dialogue text.
    let mut badge_x = box_x + box_w - 4.0;
    let badge_h = 12.0;
    let badge_y = box_y - badge_h - 2.0;
    let badge_size = 7.0;
    let mut push_badge = |label: &str, col: [f32; 4]| {
        let w = atlas.measure_plain_width(label, badge_size, viewport_scale) + 9.0;
        badge_x -= w + 3.0;
        push_panel_box(
            out,
            [badge_x, badge_y, w, badge_h],
            [col[0] * 0.20, col[1] * 0.20, col[2] * 0.20, 0.90 * alpha],
            [col[0], col[1], col[2], 0.78 * alpha],
            0.7,
            0.22 * alpha,
            false,
        );
        atlas.push_plain_text(
            out,
            label,
            badge_x + 4.5,
            badge_y + 2.1,
            badge_size,
            viewport_scale,
            [col[0], col[1], col[2], alpha],
            false,
        );
    };

    if view.auto_mode {
        push_badge("AUTO", [0.45, 0.95, 0.62, 1.0]);
    }
    if view.skip_read_mode {
        push_badge("SKIP", [1.0, 0.78, 0.35, 1.0]);
    }
    if view.already_read {
        push_badge("既読", [0.55, 0.82, 1.0, 1.0]);
    }
    if view.voice_mouth_open > 0.05 {
        let bar_w = (view.voice_mouth_open.clamp(0.0, 1.0) * 18.0).max(2.0);
        badge_x -= 25.0;
        push_panel_box(
            out,
            [badge_x, badge_y + 3.0, 21.0, 6.0],
            [0.08, 0.14, 0.24, 0.88 * alpha],
            [0.45, 0.86, 0.96, 0.68 * alpha],
            0.6,
            0.0,
            false,
        );
        out.push(QuadCommand::solid_hud(
            [badge_x + 1.5, badge_y + 4.5, bar_w, 3.0],
            [0.45, 0.92, 0.98, 0.95 * alpha],
        ));
    }

    // Subtle framed portrait inset for Gen 3.0 window_face bust
    let left_inset = view.text_left_inset.max(0.0);
    if left_inset > 4.0 {
        let frame_rect = [
            box_x + 5.0,
            box_y + 5.0,
            (left_inset - 2.0).max(8.0),
            box_h - 10.0,
        ];
        push_panel_box(
            out,
            frame_rect,
            [0.03, 0.05, 0.10, 0.45 * alpha],
            [border_col[0], border_col[1], border_col[2], 0.42 * alpha],
            0.7,
            0.0,
            false,
        );
        out.push(QuadCommand::solid_hud(
            [box_x + left_inset + 6.0, box_y + 7.0, 1.0, box_h - 14.0],
            [border_col[0], border_col[1], border_col[2], 0.35 * alpha],
        ));
    }

    // Rich dialogue text with ruby/furigana, line breaks, kinsoku wrapping, and typewriter reveal
    let text_x = box_x + 12.0 + left_inset;
    let text_y = box_y + 11.0;
    let max_text_w = (box_w - 28.0 - left_inset).max(60.0);
    let text_color = if view.is_notice {
        [1.0, 0.95, 0.75, alpha]
    } else {
        [0.98, 0.99, 1.0, alpha]
    };

    atlas.push_dialogue_line_with_options(
        out,
        view.line,
        text_x,
        text_y,
        max_text_w,
        11.0,
        viewport_scale,
        text_color,
        Some(view.revealed_chars),
        options,
    );

    // Smooth animated bounce + alpha pulse on advance prompt once typewriter completes
    if view.typewriter_complete {
        let bounce_y = (blink_phase * 4.2).sin() * 1.4;
        let pulse = 0.48 + 0.52 * (blink_phase * 4.2).cos().abs();
        atlas.push_plain_text(
            out,
            "▼",
            box_x + box_w - 15.0,
            box_y + box_h - 14.5 + bounce_y,
            8.5,
            viewport_scale,
            [0.70, 0.92, 1.0, pulse * alpha],
            true,
        );
    }
}

/// Emits interactive choice menu buttons (marking visited options from `zz2.tmp`)
/// and returns virtual `480×272` hit-test rectangles for mouse interaction.
pub fn push_choice_menu_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    buttons: &[ChoiceButtonView<'_>],
    is_debug_menu: bool,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    if buttons.is_empty() {
        return Vec::new();
    }

    // Subtle dim backdrop so choices read cleanly over bright artwork
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.03, 0.06, 0.42],
    ));

    let count = buttons.len();
    let btn_w = if is_debug_menu { 344.0 } else { 316.0 };
    let btn_h = if count > 5 { 21.0 } else { 25.0 };
    let gap = if count > 5 { 4.0 } else { 6.0 };
    let total_h = count as f32 * btn_h + (count.saturating_sub(1)) as f32 * gap;
    let start_y = ((180.0 - total_h) * 0.5).max(16.0);
    let start_x = (VIRTUAL_WIDTH - btn_w) * 0.5;

    let mut hit_rects = Vec::with_capacity(count);
    for (row, btn) in buttons.iter().enumerate() {
        let y = start_y + row as f32 * (btn_h + gap);
        let rect = [start_x, y, btn_w, btn_h];
        hit_rects.push(UiHitRect {
            index: btn.index,
            rect,
        });

        let (bg, border, text_col) = if !btn.enabled {
            (
                [0.07, 0.08, 0.12, 0.60],
                [0.34, 0.38, 0.44, 0.48],
                [0.54, 0.58, 0.64, 0.68],
            )
        } else if btn.selected {
            (
                [0.14, 0.27, 0.46, 0.94],
                [0.56, 0.88, 1.0, 0.98],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else if btn.visited {
            (
                [0.07, 0.10, 0.16, 0.84],
                [0.44, 0.55, 0.70, 0.68],
                [0.72, 0.80, 0.88, 0.90],
            )
        } else {
            (
                [0.06, 0.09, 0.17, 0.88],
                [0.58, 0.70, 0.86, 0.82],
                [0.95, 0.97, 1.0, 0.98],
            )
        };

        push_panel_box(out, rect, bg, border, 1.0, 0.26, true);
        if btn.selected && btn.enabled {
            out.push(QuadCommand::solid_hud(
                [start_x, y, 3.0, btn_h],
                [0.52, 0.92, 1.0, 1.0],
            ));
        }

        // Right-aligned [済] pill badge when already visited (never concatenated inline)
        let badge_reserve = if btn.visited {
            let bw = 22.0;
            let bh = 12.0;
            let bx = start_x + btn_w - bw - 6.0;
            let by = y + (btn_h - bh) * 0.5;
            push_panel_box(
                out,
                [bx, by, bw, bh],
                [0.10, 0.20, 0.30, 0.90],
                [0.50, 0.78, 0.98, 0.82],
                0.7,
                0.0,
                false,
            );
            atlas.push_plain_text(
                out,
                "済",
                bx + 7.2,
                by + 2.0,
                7.2,
                viewport_scale,
                [0.68, 0.88, 1.0, 0.96],
                false,
            );
            bw + 12.0
        } else {
            8.0
        };

        let font_size = if count > 5 { 9.2 } else { 10.2 };
        let prefix = format!("{}. ", row + 1);
        let raw_label = format!("{prefix}{}", btn.label);
        let max_lbl_w = (btn_w - 18.0 - badge_reserve).max(40.0);
        let fitted = atlas.truncate_plain_text(&raw_label, max_lbl_w, font_size, viewport_scale);
        let ty = y + (btn_h - font_size) * 0.45;
        atlas.push_plain_text(
            out,
            &fitted,
            start_x + 12.0,
            ty,
            font_size,
            viewport_scale,
            text_col,
            true,
        );
    }
    hit_rects
}

/// Emits Oreimo O.I.S. icon choice HUD cards and returns hit-test rects.
pub fn push_ois_choice_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    options: &[OisChoiceButtonView],
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    if options.is_empty() {
        return Vec::new();
    }
    let card_w = 104.0;
    let card_h = 34.0;
    let gap = 10.0;
    let total_w = options.len() as f32 * card_w + (options.len().saturating_sub(1)) as f32 * gap;
    let start_x = (VIRTUAL_WIDTH - total_w) * 0.5;
    let y = 132.0;

    let mut hits = Vec::with_capacity(options.len());
    for (i, opt) in options.iter().enumerate() {
        let x = start_x + i as f32 * (card_w + gap);
        let rect = [x, y, card_w, card_h];
        hits.push(UiHitRect {
            index: opt.index,
            rect,
        });
        let (bg, border) = if opt.selected {
            ([0.22, 0.14, 0.36, 0.94], [1.0, 0.55, 0.82, 1.0])
        } else if opt.visited {
            ([0.10, 0.10, 0.16, 0.80], [0.55, 0.55, 0.68, 0.65])
        } else {
            ([0.12, 0.10, 0.22, 0.88], [0.88, 0.48, 0.72, 0.85])
        };
        push_panel_box(out, rect, bg, border, 1.0, 0.24, true);
        let label = if opt.visited {
            format!("O.I.S. #{} [済]", opt.icon_id)
        } else {
            format!("O.I.S. #{}", opt.icon_id)
        };
        atlas.push_plain_text(
            out,
            &label,
            x + 10.0,
            y + 11.0,
            9.5,
            viewport_scale,
            [1.0, 0.95, 0.98, 1.0],
            true,
        );
    }
    hits
}

/// Emits a subtle O.I.S. Live2D `hit*.txt` interaction feedback badge when a character zone is tapped.
pub fn push_ois_hit_indicator_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    zone_label: &str,
    alpha: f32,
    viewport_scale: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 {
        return;
    }
    let text = format!("O.I.S. Touch: {zone_label}");
    let tw = atlas.measure_plain_width(&text, 8.2, viewport_scale);
    let w = (tw + 14.0).clamp(80.0, 200.0);
    let x = (VIRTUAL_WIDTH - w) * 0.5;
    let y = 34.0;
    push_panel_box(
        out,
        [x, y, w, 14.0],
        [0.16, 0.06, 0.16, 0.86 * a],
        [1.0, 0.52, 0.80, 0.85 * a],
        0.9,
        0.18 * a,
        false,
    );
    atlas.push_plain_text(
        out,
        &text,
        x + 7.0,
        y + 2.5,
        8.2,
        viewport_scale,
        [1.0, 0.94, 0.98, a],
        true,
    );
}

/// Emits Oreimo Tsukkomi timed prompt HUD (hit rectangle outline + countdown bar).
pub fn push_tsukkomi_hud(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &TsukkomiHudView,
    viewport_scale: f32,
    pulse_phase: f32,
) {
    let [rx, ry, rw, rh] = view.rect;
    let rect = if rw > 0 && rh > 0 {
        [rx as f32, ry as f32, rw as f32, rh as f32]
    } else {
        [150.0, 64.0, 180.0, 96.0]
    };
    let pulse = 0.6 + 0.4 * (pulse_phase * 8.0).sin().abs();
    let border = [1.0, 0.32, 0.48, pulse];

    // 2px pulsing target outline around hit rect
    out.push(QuadCommand::solid_hud(
        [rect[0], rect[1], rect[2], 2.0],
        border,
    ));
    out.push(QuadCommand::solid_hud(
        [rect[0], rect[1] + rect[3] - 2.0, rect[2], 2.0],
        border,
    ));
    out.push(QuadCommand::solid_hud(
        [rect[0], rect[1], 2.0, rect[3]],
        border,
    ));
    out.push(QuadCommand::solid_hud(
        [rect[0] + rect[2] - 2.0, rect[1], 2.0, rect[3]],
        border,
    ));

    // Top prompt & countdown bar
    let bar_w = 180.0;
    let bar_x = (VIRTUAL_WIDTH - bar_w) * 0.5;
    let bar_y = 14.0;
    out.push(QuadCommand::solid_hud(
        [bar_x - 4.0, bar_y - 2.0, bar_w + 8.0, 22.0],
        [0.14, 0.04, 0.08, 0.88],
    ));
    atlas.push_plain_text(
        out,
        "ツッコミ! (Click / Space)",
        bar_x + 4.0,
        bar_y,
        9.5,
        viewport_scale,
        [1.0, 0.88, 0.42, 1.0],
        true,
    );
    out.push(QuadCommand::solid_hud(
        [bar_x, bar_y + 13.0, bar_w, 4.0],
        [0.25, 0.10, 0.14, 0.9],
    ));
    out.push(QuadCommand::solid_hud(
        [
            bar_x,
            bar_y + 13.0,
            bar_w * view.progress.clamp(0.0, 1.0),
            4.0,
        ],
        [1.0, 0.36, 0.52, 1.0],
    ));
}
