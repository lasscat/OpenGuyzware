use ogw_script::DialogueLine;

use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;

/// Interactive hit-test rectangle in virtual `480×272` coordinates for mouse hover/click.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiHitRect {
    pub index: usize,
    pub rect: [f32; 4],
}

impl UiHitRect {
    pub fn contains(&self, vx: f32, vy: f32) -> bool {
        vx >= self.rect[0]
            && vx <= self.rect[0] + self.rect[2]
            && vy >= self.rect[1]
            && vy <= self.rect[1] + self.rect[3]
    }
}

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

/// Single rolling backlog line view.
pub struct BacklogLineView<'a> {
    pub speaker: Option<&'a str>,
    pub line: &'a DialogueLine,
    pub voiced: bool,
}

/// Emits crisp HiDPI dialogue box, speaker nameplate, ruby-formatted dialogue text, and status badges
/// in virtual `480×272` PSP space.
pub fn push_dialogue_box_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DialogueBoxView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
) {
    let alpha = view.window_alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 {
        return;
    }

    let box_x = 12.0;
    let box_y = 188.0;
    let box_w = VIRTUAL_WIDTH - 24.0;
    let box_h = 76.0;

    // Outer subtle glow border + dark translucent VN panel
    let border_col = if view.is_notice {
        [0.95, 0.78, 0.32, 0.85 * alpha]
    } else if view.already_read {
        [0.42, 0.72, 0.96, 0.75 * alpha]
    } else {
        [0.72, 0.82, 0.96, 0.78 * alpha]
    };
    let bg_col = if view.is_notice {
        [0.14, 0.11, 0.05, 0.88 * alpha]
    } else {
        [0.05, 0.07, 0.13, 0.84 * alpha]
    };

    out.push(QuadCommand::solid_hud(
        [box_x - 1.0, box_y - 1.0, box_w + 2.0, box_h + 2.0],
        border_col,
    ));
    out.push(QuadCommand::solid_hud([box_x, box_y, box_w, box_h], bg_col));
    // Subtle top accent bar
    out.push(QuadCommand::solid_hud(
        [box_x, box_y, box_w, 1.5],
        [border_col[0], border_col[1], border_col[2], 0.9 * alpha],
    ));

    // Speaker nameplate pill above the dialogue box
    if let Some(speaker) = view.speaker {
        let name_size = 10.5;
        let text_w = atlas.measure_plain_width(speaker, name_size, viewport_scale);
        let pill_w = (text_w + 20.0).clamp(58.0, 220.0);
        let pill_h = 18.0;
        let pill_x = box_x + 4.0;
        let pill_y = box_y - pill_h - 2.0;

        out.push(QuadCommand::solid_hud(
            [pill_x - 1.0, pill_y - 1.0, pill_w + 2.0, pill_h + 2.0],
            border_col,
        ));
        out.push(QuadCommand::solid_hud(
            [pill_x, pill_y, pill_w, pill_h],
            [0.09, 0.13, 0.24, 0.92 * alpha],
        ));
        atlas.push_plain_text(
            out,
            speaker,
            pill_x + 10.0,
            pill_y + 3.0,
            name_size,
            viewport_scale,
            [1.0, 0.96, 0.84, alpha],
            true,
        );
    }

    // Status pills (top-right inside dialogue box): AUTO / SKIP / READ / VOICE
    let mut badge_x = box_x + box_w - 6.0;
    let badge_y = box_y + 4.0;
    let badge_size = 7.2;
    let mut push_badge = |label: &str, col: [f32; 4]| {
        let w = atlas.measure_plain_width(label, badge_size, viewport_scale) + 8.0;
        badge_x -= w + 3.0;
        out.push(QuadCommand::solid_hud(
            [badge_x, badge_y, w, 10.5],
            [col[0] * 0.28, col[1] * 0.28, col[2] * 0.28, 0.85 * alpha],
        ));
        atlas.push_plain_text(
            out,
            label,
            badge_x + 4.0,
            badge_y + 1.4,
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
        badge_x -= 24.0;
        out.push(QuadCommand::solid_hud(
            [badge_x, badge_y + 3.0, 20.0, 4.5],
            [0.15, 0.22, 0.34, 0.8 * alpha],
        ));
        out.push(QuadCommand::solid_hud(
            [badge_x + 1.0, badge_y + 4.0, bar_w, 2.5],
            [0.45, 0.92, 0.98, 0.95 * alpha],
        ));
    }

    // Rich dialogue text with ruby/furigana, line breaks, emphasis, and typewriter reveal
    let text_x = box_x + 12.0;
    let text_y = box_y + 10.0;
    let max_text_w = box_w - 26.0;
    let text_color = if view.is_notice {
        [1.0, 0.95, 0.75, alpha]
    } else {
        [0.98, 0.99, 1.0, alpha]
    };

    atlas.push_dialogue_line(
        out,
        view.line,
        text_x,
        text_y,
        max_text_w,
        11.0,
        viewport_scale,
        text_color,
        Some(view.revealed_chars),
    );

    // Blinking advance prompt indicator in bottom-right corner once typewriter completes
    if view.typewriter_complete {
        let pulse = 0.45 + 0.55 * (blink_phase * 5.0).sin().abs();
        atlas.push_plain_text(
            out,
            "▼",
            box_x + box_w - 15.0,
            box_y + box_h - 14.0,
            8.5,
            viewport_scale,
            [0.75, 0.92, 1.0, pulse * alpha],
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
        [0.02, 0.03, 0.06, 0.38],
    ));

    let count = buttons.len();
    let btn_w = if is_debug_menu { 340.0 } else { 310.0 };
    let btn_h = if count > 5 { 21.0 } else { 25.0 };
    let gap = if count > 5 { 4.0 } else { 6.0 };
    let total_h = count as f32 * btn_h + (count.saturating_sub(1)) as f32 * gap;
    let start_y = ((184.0 - total_h) * 0.5).max(16.0);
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
                [0.08, 0.09, 0.12, 0.55],
                [0.35, 0.38, 0.44, 0.45],
                [0.55, 0.58, 0.62, 0.65],
            )
        } else if btn.selected {
            (
                [0.14, 0.25, 0.44, 0.94],
                [0.55, 0.85, 1.0, 0.98],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else if btn.visited {
            (
                [0.08, 0.10, 0.16, 0.82],
                [0.45, 0.55, 0.68, 0.65],
                [0.68, 0.76, 0.84, 0.85],
            )
        } else {
            (
                [0.07, 0.10, 0.18, 0.88],
                [0.58, 0.68, 0.85, 0.80],
                [0.95, 0.97, 1.0, 0.98],
            )
        };

        out.push(QuadCommand::solid_hud(
            [start_x - 1.0, y - 1.0, btn_w + 2.0, btn_h + 2.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));

        let prefix = format!("{}. ", row + 1);
        let full_label = if btn.visited {
            format!("{prefix}{}  [済]", btn.label)
        } else {
            format!("{prefix}{}", btn.label)
        };
        let font_size = if count > 5 { 9.5 } else { 10.5 };
        let ty = y + (btn_h - font_size) * 0.45;
        atlas.push_plain_text(
            out,
            &full_label,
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
        out.push(QuadCommand::solid_hud(
            [x - 1.0, y - 1.0, card_w + 2.0, card_h + 2.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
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

/// Emits a sleek top chapter or system unlock banner.
pub fn push_banner_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    text: &str,
    alpha: f32,
    viewport_scale: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 || text.is_empty() {
        return;
    }
    let font_size = 10.5;
    let tw = atlas.measure_plain_width(text, font_size, viewport_scale);
    let w = (tw + 28.0).clamp(110.0, VIRTUAL_WIDTH - 32.0);
    let h = 21.0;
    let x = (VIRTUAL_WIDTH - w) * 0.5;
    let y = 10.0;

    out.push(QuadCommand::solid_hud(
        [x - 1.0, y - 1.0, w + 2.0, h + 2.0],
        [0.75, 0.85, 1.0, 0.7 * a],
    ));
    out.push(QuadCommand::solid_hud(
        [x, y, w, h],
        [0.05, 0.08, 0.16, 0.86 * a],
    ));
    atlas.push_plain_text(
        out,
        text,
        x + (w - tw) * 0.5,
        y + 4.5,
        font_size,
        viewport_scale,
        [1.0, 0.98, 0.92, a],
        true,
    );
}

/// Emits the PMF cutscene handoff card when `OP 706` (`MOVIE_PLAY`) triggers.
pub fn push_movie_handoff_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    filename: &str,
    skippable: bool,
    viewport_scale: f32,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.03, 0.05, 0.92],
    ));
    let card = [70.0, 86.0, 340.0, 96.0];
    out.push(QuadCommand::solid_hud(
        [card[0] - 1.0, card[1] - 1.0, card[2] + 2.0, card[3] + 2.0],
        [0.55, 0.78, 1.0, 0.85],
    ));
    out.push(QuadCommand::solid_hud(card, [0.06, 0.09, 0.16, 0.96]));

    atlas.push_plain_text(
        out,
        "PMF Cutscene Handoff",
        card[0] + 18.0,
        card[1] + 14.0,
        12.0,
        viewport_scale,
        [0.65, 0.88, 1.0, 1.0],
        true,
    );
    atlas.push_plain_text(
        out,
        filename,
        card[0] + 18.0,
        card[1] + 38.0,
        11.0,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );
    let hint = if skippable {
        "Press Space / Enter / Click to continue (skippable)"
    } else {
        "Press Space / Enter / Click to continue past cutscene"
    };
    atlas.push_plain_text(
        out,
        hint,
        card[0] + 18.0,
        card[1] + 66.0,
        8.8,
        viewport_scale,
        [0.78, 0.84, 0.92, 0.92],
        true,
    );
}

/// Emits the full-viewport scrollable dialogue backlog overlay.
pub fn push_backlog_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    entries: &[BacklogLineView<'_>],
    scroll_from_bottom: usize,
    viewport_scale: f32,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.08, 0.92],
    ));

    // Header bar
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, 22.0],
        [0.08, 0.12, 0.22, 0.96],
    ));
    atlas.push_plain_text(
        out,
        &format!(
            "BACKLOG ({} lines)  —  Up/Down/Wheel: Scroll  |  B / Esc: Close",
            entries.len()
        ),
        12.0,
        5.5,
        8.5,
        viewport_scale,
        [0.75, 0.88, 1.0, 1.0],
        true,
    );

    if entries.is_empty() {
        atlas.push_plain_text(
            out,
            "(No dialogue history yet)",
            165.0,
            128.0,
            10.5,
            viewport_scale,
            [0.7, 0.75, 0.82, 0.85],
            true,
        );
        return;
    }

    let visible_slots = 5usize;
    let max_scroll = entries.len().saturating_sub(visible_slots);
    let clamped_scroll = scroll_from_bottom.min(max_scroll);
    let end = entries.len().saturating_sub(clamped_scroll);
    let start = end.saturating_sub(visible_slots);

    let mut y = 28.0;
    let row_h = 46.0;
    for item in &entries[start..end] {
        out.push(QuadCommand::solid_hud(
            [12.0, y, VIRTUAL_WIDTH - 24.0, row_h - 4.0],
            [0.07, 0.10, 0.18, 0.86],
        ));
        let spk = item.speaker.unwrap_or("—");
        let spk_label = if item.voiced {
            format!("♪ {spk}")
        } else {
            spk.to_string()
        };
        atlas.push_plain_text(
            out,
            &spk_label,
            18.0,
            y + 3.0,
            8.5,
            viewport_scale,
            [1.0, 0.92, 0.65, 1.0],
            true,
        );
        atlas.push_dialogue_line(
            out,
            item.line,
            18.0,
            y + 13.0,
            VIRTUAL_WIDTH - 40.0,
            9.2,
            viewport_scale,
            [0.94, 0.96, 1.0, 0.96],
            None,
        );
        y += row_h;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::JapaneseFont;

    #[test]
    fn builds_dialogue_choice_tsukkomi_and_backlog_quads() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let line = DialogueLine::parse("桐乃「《人生相談：じんせいそうだん》があるの」");
        let mut quads = Vec::new();

        push_dialogue_box_ui(
            &mut quads,
            &mut atlas,
            &DialogueBoxView {
                speaker: Some("桐乃"),
                line: &line,
                revealed_chars: 10,
                typewriter_complete: true,
                is_notice: false,
                already_read: true,
                window_alpha: 1.0,
                auto_mode: true,
                skip_read_mode: false,
                voice_mouth_open: 0.7,
            },
            2.0,
            0.5,
        );
        assert!(quads.len() > 10);

        let hits = push_choice_menu_ui(
            &mut quads,
            &mut atlas,
            &[
                ChoiceButtonView {
                    index: 0,
                    label: "話を聞く",
                    visited: true,
                    enabled: true,
                    selected: true,
                },
                ChoiceButtonView {
                    index: 1,
                    label: "断る",
                    visited: false,
                    enabled: true,
                    selected: false,
                },
            ],
            false,
            2.0,
        );
        assert_eq!(hits.len(), 2);
        assert!(hits[0].contains(240.0, hits[0].rect[1] + 5.0));

        push_tsukkomi_hud(
            &mut quads,
            &mut atlas,
            &TsukkomiHudView {
                rect: [100, 60, 120, 80],
                progress: 0.6,
            },
            2.0,
            1.0,
        );
        push_banner_ui(&mut quads, &mut atlas, "プロローグ", 1.0, 2.0);
        push_movie_handoff_ui(&mut quads, &mut atlas, "OIP_OP.pmf", true, 2.0);
        push_backlog_overlay_ui(
            &mut quads,
            &mut atlas,
            &[BacklogLineView {
                speaker: Some("桐乃"),
                line: &line,
                voiced: true,
            }],
            0,
            2.0,
        );
        assert!(quads.len() > 50);
    }
}
