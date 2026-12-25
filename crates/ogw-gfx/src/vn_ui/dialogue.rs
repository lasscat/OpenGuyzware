use ogw_script::DialogueLine;

use super::{
    aspect_fit_width, clamp_rect_in_canvas, push_panel_box, rgb_with_alpha, scale_shadow_alpha,
    status_pill_colors, with_alpha, UiHitRect,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, TextRenderOptions};
use crate::ui_skin::{push_skinned_panel_box, push_sprite_slice, UiRenderStyle, UiSkinSet};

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
    push_dialogue_box_ui_styled(
        out,
        atlas,
        view,
        viewport_scale,
        blink_phase,
        options,
        &UiRenderStyle::modern(),
    );
}

/// Emits the dialogue box, speaker nameplate, status indicators, and advance cursor using the
/// active [`UiRenderStyle`] (native Legacy textures + palette when available, or Modern UI).
pub fn push_dialogue_box_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DialogueBoxView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
    options: TextRenderOptions,
    style: &UiRenderStyle<'_>,
) {
    if let Some(skin) = style.active_legacy_skin() {
        push_dialogue_box_legacy(out, atlas, view, viewport_scale, blink_phase, options, skin);
        return;
    }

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

fn push_dialogue_box_legacy(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DialogueBoxView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
    options: TextRenderOptions,
    skin: &UiSkinSet,
) {
    let alpha = view.window_alpha.clamp(0.0, 1.0);
    if alpha <= 0.01 {
        return;
    }

    let layout = skin.dialogue_layout;
    let pal = skin.palette;

    let win_slice = if view.is_notice {
        skin.dialogue_window_notice
            .as_ref()
            .or(skin.dialogue_window.as_ref())
    } else {
        skin.dialogue_window.as_ref()
    };
    let box_pad = if win_slice.is_some() { 0.0 } else { 1.0 };
    let box_rect = clamp_rect_in_canvas(
        [
            layout.box_rect[0],
            layout.box_rect[1],
            layout.box_rect[2].max(64.0),
            layout.box_rect[3].max(32.0),
        ],
        box_pad,
    );
    let [box_x, box_y, box_w, box_h] = box_rect;

    let border_col = if view.is_notice {
        rgb_with_alpha(pal.secondary_accent_rgb, pal.panel_border[3])
    } else if view.already_read {
        rgb_with_alpha(pal.read_indicator_rgb, pal.panel_border[3])
    } else {
        pal.panel_border
    };
    let fallback_shadow =
        if box_x + box_w <= VIRTUAL_WIDTH - 3.0 && box_y + box_h <= VIRTUAL_HEIGHT - 3.0 {
            if pal.is_light_surface {
                0.16
            } else {
                0.28
            }
        } else {
            0.0
        };
    push_skinned_panel_box(
        out,
        box_rect,
        win_slice,
        alpha,
        pal.panel_fill,
        border_col,
        1.0,
        fallback_shadow,
        true,
    );

    // Speaker nameplate (integrated art tab vs separate sprite/pill)
    if let Some(speaker) = view.speaker {
        let np_raw = [
            layout.nameplate_rect[0],
            layout.nameplate_rect[1],
            layout.nameplate_rect[2].max(30.0),
            layout.nameplate_rect[3].max(12.0),
        ];
        let np_rect = clamp_rect_in_canvas(np_raw, 1.0);
        let [np_x, np_y, np_w, np_h] = np_rect;
        let name_size = (np_h * 0.56).clamp(8.0, 10.5);
        let name_col = with_alpha(pal.nameplate_text, alpha);
        let name_shadow = scale_shadow_alpha(pal.nameplate_shadow, alpha);

        if layout.nameplate_integrated {
            let label = atlas.truncate_plain_text(
                speaker,
                (np_w - 8.0).max(16.0),
                name_size,
                viewport_scale,
            );
            let tw = atlas.measure_plain_width(&label, name_size, viewport_scale);
            let tx = (np_x + (np_w - tw) * 0.5).max(np_x + 4.0);
            let ty = np_y + (np_h - name_size) * 0.44;
            atlas.push_plain_text_styled(
                out,
                &label,
                tx,
                ty,
                name_size,
                viewport_scale,
                name_col,
                name_shadow,
            );
        } else if let Some(np_slice) = skin.dialogue_nameplate.as_ref() {
            push_sprite_slice(out, np_rect, np_slice, alpha, 0);
            let label = atlas.truncate_plain_text(
                speaker,
                (np_w - 14.0).max(16.0),
                name_size,
                viewport_scale,
            );
            let tw = atlas.measure_plain_width(&label, name_size, viewport_scale);
            let tx = (np_x + (np_w - tw) * 0.5).max(np_x + 7.0);
            let ty = np_y + (np_h - name_size) * 0.44;
            atlas.push_plain_text_styled(
                out,
                &label,
                tx,
                ty,
                name_size,
                viewport_scale,
                name_col,
                name_shadow,
            );
        } else {
            let max_pill_w = 220.0_f32.min((VIRTUAL_WIDTH - np_x - 3.0).max(40.0));
            let label = atlas.truncate_plain_text(
                speaker,
                (max_pill_w - 18.0).max(20.0),
                name_size,
                viewport_scale,
            );
            let tw = atlas.measure_plain_width(&label, name_size, viewport_scale);
            let pill_w = (tw + 18.0).clamp(np_w.min(58.0).min(max_pill_w), max_pill_w);
            let pill_shadow =
                if np_x + pill_w <= VIRTUAL_WIDTH - 3.0 && np_y + np_h <= VIRTUAL_HEIGHT - 3.0 {
                    if pal.is_light_surface {
                        0.14
                    } else {
                        0.24
                    }
                } else {
                    0.0
                };
            push_panel_box(
                out,
                [np_x, np_y, pill_w, np_h],
                with_alpha(pal.header_fill, alpha),
                with_alpha(border_col, alpha),
                1.0,
                pill_shadow,
                true,
            );
            atlas.push_plain_text_styled(
                out,
                &label,
                np_x + 9.0,
                np_y + (np_h - name_size) * 0.44,
                name_size,
                viewport_scale,
                name_col,
                name_shadow,
            );
        }
    }

    // Status indicators anchored cleanly at layout.status_row_pos (right-aligned)
    let badge_h = 12.0;
    let badge_y = layout.status_row_pos[1].clamp(2.0, VIRTUAL_HEIGHT - badge_h - 2.0);
    let mut badge_right_x = layout.status_row_pos[0].clamp(24.0, VIRTUAL_WIDTH - 2.0);
    let badge_size = 7.0;

    let push_badge_pill = |out: &mut Vec<QuadCommand>,
                           atlas: &mut GlyphAtlas,
                           right_x: &mut f32,
                           label: &str,
                           rgb: [f32; 3]| {
        let w = atlas.measure_plain_width(label, badge_size, viewport_scale) + 9.0;
        let bx = (*right_x - w).max(2.0);
        *right_x = (bx - 3.0).max(2.0);
        let (fill, border, fg) = status_pill_colors(rgb, pal.is_light_surface, alpha);
        push_panel_box(
            out,
            [bx, badge_y, w, badge_h],
            fill,
            border,
            0.7,
            0.0,
            false,
        );
        atlas.push_plain_text_styled(
            out,
            label,
            bx + 4.5,
            badge_y + 2.1,
            badge_size,
            viewport_scale,
            fg,
            None,
        );
    };

    let push_status_sprite =
        |out: &mut Vec<QuadCommand>, right_x: &mut f32, slice: &crate::ui_skin::UiSpriteSlice| {
            let sh = 13.0;
            let sw = aspect_fit_width(slice, sh, 20.0, 112.0);
            let sx = (*right_x - sw).max(2.0);
            let sy = (badge_y - 0.5).clamp(2.0, VIRTUAL_HEIGHT - sh - 2.0);
            *right_x = (sx - 3.0).max(2.0);
            push_sprite_slice(out, [sx, sy, sw, sh], slice, alpha, 0);
        };

    if view.auto_mode && view.skip_read_mode {
        if let Some(s) = skin.status_auto_skip.as_ref() {
            push_status_sprite(out, &mut badge_right_x, s);
        } else {
            if let Some(s) = skin.status_auto.as_ref() {
                push_status_sprite(out, &mut badge_right_x, s);
            } else {
                push_badge_pill(
                    out,
                    atlas,
                    &mut badge_right_x,
                    "AUTO",
                    pal.confirm_accent_rgb,
                );
            }
            if let Some(s) = skin.status_skip.as_ref() {
                push_status_sprite(out, &mut badge_right_x, s);
            } else {
                push_badge_pill(
                    out,
                    atlas,
                    &mut badge_right_x,
                    "SKIP",
                    pal.secondary_accent_rgb,
                );
            }
        }
    } else if view.auto_mode {
        if let Some(s) = skin.status_auto.as_ref() {
            push_status_sprite(out, &mut badge_right_x, s);
        } else {
            push_badge_pill(
                out,
                atlas,
                &mut badge_right_x,
                "AUTO",
                pal.confirm_accent_rgb,
            );
        }
    } else if view.skip_read_mode {
        if let Some(s) = skin.status_skip.as_ref() {
            push_status_sprite(out, &mut badge_right_x, s);
        } else {
            push_badge_pill(
                out,
                atlas,
                &mut badge_right_x,
                "SKIP",
                pal.secondary_accent_rgb,
            );
        }
    }

    if view.already_read {
        push_badge_pill(
            out,
            atlas,
            &mut badge_right_x,
            "既読",
            pal.read_indicator_rgb,
        );
    }

    if view.voice_mouth_open > 0.05 {
        let mw = 21.0;
        let mx = (badge_right_x - mw).max(2.0);
        let bar_w = (view.voice_mouth_open.clamp(0.0, 1.0) * 18.0).max(2.0);
        let (fill, border, fg) = status_pill_colors(pal.accent_rgb, pal.is_light_surface, alpha);
        push_panel_box(
            out,
            [mx, badge_y + 3.0, mw, 6.0],
            fill,
            border,
            0.6,
            0.0,
            false,
        );
        out.push(QuadCommand::solid_hud(
            [mx + 1.5, badge_y + 4.5, bar_w, 3.0],
            with_alpha(fg, 0.95),
        ));
    }

    // Gen 3.0 window_face portrait inset frame
    let left_inset = view.text_left_inset.max(0.0);
    if left_inset > 4.0 {
        let raw_wf = if layout.window_face_rect[2] > 4.0 && layout.window_face_rect[3] > 4.0 {
            layout.window_face_rect
        } else {
            [
                box_x + 5.0,
                box_y + 5.0,
                (left_inset - 2.0).max(8.0),
                (box_h - 10.0).max(8.0),
            ]
        };
        let wf_rect = clamp_rect_in_canvas(raw_wf, 1.0);
        push_skinned_panel_box(
            out,
            wf_rect,
            skin.window_face_frame.as_ref(),
            alpha,
            with_alpha(pal.panel_fill, 0.45),
            with_alpha(border_col, 0.45),
            0.7,
            0.0,
            false,
        );
    }

    // Rich dialogue text calibrated to the active skin palette
    let [pad_l, pad_t, pad_r, _pad_b] = layout.text_padding;
    let text_x = (box_x + pad_l.max(0.0) + left_inset).min(VIRTUAL_WIDTH - 64.0);
    let text_y = (box_y + pad_t.max(0.0)).min(VIRTUAL_HEIGHT - 16.0);
    let max_text_w = (box_w - pad_l.max(0.0) - pad_r.max(0.0) - left_inset)
        .max(60.0)
        .min((VIRTUAL_WIDTH - text_x - 2.0).max(60.0));
    let text_color = with_alpha(
        if view.is_notice {
            pal.notice_text
        } else {
            pal.dialogue_text
        },
        alpha,
    );
    let styled_opts = TextRenderOptions {
        shadow_color: scale_shadow_alpha(pal.dialogue_shadow, alpha),
        ..options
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
        styled_opts,
    );

    // Advance wait cursor (animated native sprite strip or pulsing accent chevron)
    if view.typewriter_complete {
        if let Some(cursor) = skin.dialogue_wait_cursor.as_ref() {
            let cw = layout.wait_cursor_size[0].clamp(4.0, 48.0);
            let ch = layout.wait_cursor_size[1].clamp(4.0, 48.0);
            let cx = layout.wait_cursor_pos[0].clamp(0.0, VIRTUAL_WIDTH - cw);
            let cy = layout.wait_cursor_pos[1].clamp(0.0, VIRTUAL_HEIGHT - ch);
            let frame_idx = (blink_phase.max(0.0) * 6.0).floor() as usize;
            let pulse = 0.78 + 0.22 * (blink_phase * 4.2).cos().abs();
            push_sprite_slice(out, [cx, cy, cw, ch], cursor, pulse * alpha, frame_idx);
        } else {
            let bounce_y = (blink_phase * 4.2).sin() * 1.4;
            let pulse = 0.48 + 0.52 * (blink_phase * 4.2).cos().abs();
            let cx = layout.wait_cursor_pos[0].clamp(0.0, VIRTUAL_WIDTH - 10.0);
            let cy = (layout.wait_cursor_pos[1] + bounce_y).clamp(0.0, VIRTUAL_HEIGHT - 10.0);
            atlas.push_plain_text_styled(
                out,
                "▼",
                cx,
                cy,
                8.5,
                viewport_scale,
                rgb_with_alpha(pal.accent_rgb, pulse * alpha),
                scale_shadow_alpha(pal.dialogue_shadow, pulse * alpha),
            );
        }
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
    push_choice_menu_ui_styled(
        out,
        atlas,
        buttons,
        is_debug_menu,
        viewport_scale,
        &UiRenderStyle::modern(),
    )
}

/// Emits interactive choice menu buttons using the active [`UiRenderStyle`].
pub fn push_choice_menu_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    buttons: &[ChoiceButtonView<'_>],
    is_debug_menu: bool,
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    if buttons.is_empty() {
        return Vec::new();
    }

    if let Some(skin) = style.active_legacy_skin() {
        return push_choice_menu_legacy(out, atlas, buttons, is_debug_menu, viewport_scale, skin);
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

fn push_choice_menu_legacy(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    buttons: &[ChoiceButtonView<'_>],
    is_debug_menu: bool,
    viewport_scale: f32,
    skin: &UiSkinSet,
) -> Vec<UiHitRect> {
    let pal = skin.palette;

    // Lighter backdrop dim preserves vibrant scene artwork behind native choice bars
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.0, 0.0, 0.0, 0.24],
    ));

    let count = buttons.len();
    let compact = count > 4;
    let btn_w = if is_debug_menu { 344.0 } else { 316.0 };
    let mut btn_h = if count > 5 { 21.0 } else { 27.0 };
    let mut gap = if count > 5 { 4.0 } else { 6.0 };
    let max_bottom = (skin.dialogue_layout.box_rect[1] - 4.0).clamp(60.0, VIRTUAL_HEIGHT - 16.0);
    let mut total_h = count as f32 * btn_h + (count.saturating_sub(1)) as f32 * gap;
    let mut start_y = ((180.0 - total_h) * 0.5).max(16.0);
    if start_y + total_h > max_bottom {
        let avail_h = (max_bottom - 16.0).max(14.0);
        let gaps = count.saturating_sub(1) as f32;
        gap = gap.min(4.0);
        btn_h = ((avail_h - gaps * gap) / count.max(1) as f32).clamp(14.0, btn_h);
        total_h = count as f32 * btn_h + gaps * gap;
        start_y = ((max_bottom - total_h) * 0.5).max(16.0);
    }
    let start_x = (VIRTUAL_WIDTH - btn_w) * 0.5;

    let mut hit_rects = Vec::with_capacity(count);
    for (row, btn) in buttons.iter().enumerate() {
        let y = start_y + row as f32 * (btn_h + gap);
        let rect = [start_x, y, btn_w, btn_h];
        hit_rects.push(UiHitRect {
            index: btn.index,
            rect,
        });

        let slice = if !btn.enabled {
            skin.choice_disabled
                .as_ref()
                .or(if compact {
                    skin.choice_compact_normal.as_ref()
                } else {
                    None
                })
                .or(skin.choice_normal.as_ref())
        } else if btn.selected {
            if compact {
                skin.choice_compact_selected
                    .as_ref()
                    .or(skin.choice_selected.as_ref())
            } else {
                skin.choice_selected.as_ref()
            }
        } else if btn.visited {
            skin.choice_visited
                .as_ref()
                .or(if compact {
                    skin.choice_compact_normal.as_ref()
                } else {
                    None
                })
                .or(skin.choice_normal.as_ref())
        } else if compact {
            skin.choice_compact_normal
                .as_ref()
                .or(skin.choice_normal.as_ref())
        } else {
            skin.choice_normal.as_ref()
        };

        let (bg, border, text_col) = if !btn.enabled {
            (
                with_alpha(pal.panel_fill, 0.65),
                with_alpha(pal.muted_text, 0.55),
                pal.choice_disabled_text,
            )
        } else if btn.selected {
            (
                pal.panel_selected_fill,
                pal.panel_selected_border,
                pal.choice_selected_text,
            )
        } else if btn.visited {
            (
                with_alpha(pal.panel_fill, 0.86),
                with_alpha(pal.panel_border, 0.68),
                pal.choice_visited_text,
            )
        } else {
            (pal.panel_fill, pal.panel_border, pal.choice_text)
        };

        let fallback_shadow = if pal.is_light_surface { 0.14 } else { 0.24 };
        push_skinned_panel_box(
            out,
            rect,
            slice,
            if btn.enabled { 1.0 } else { 0.72 },
            bg,
            border,
            1.0,
            fallback_shadow,
            true,
        );

        let mut text_left_pad = 12.0;
        if btn.selected && btn.enabled {
            if let Some(cur) = skin.cursor_sprite.as_ref() {
                let ch = (btn_h * 0.50).clamp(9.0, 14.0);
                let cw = aspect_fit_width(cur, ch, 9.0, 18.0);
                let cy = y + (btn_h - ch) * 0.5;
                if start_x >= cw + 5.0 {
                    let cx = (start_x - cw - 3.0).clamp(2.0, VIRTUAL_WIDTH - cw - 2.0);
                    push_sprite_slice(out, [cx, cy, cw, ch], cur, 1.0, 0);
                } else {
                    let cx = (start_x + 4.0).clamp(2.0, VIRTUAL_WIDTH - cw - 2.0);
                    push_sprite_slice(out, [cx, cy, cw, ch], cur, 1.0, 0);
                    text_left_pad = 4.0 + cw + 4.0;
                }
            } else if slice.is_none() {
                out.push(QuadCommand::solid_hud(
                    [start_x, y, 3.0, btn_h],
                    rgb_with_alpha(pal.accent_rgb, 1.0),
                ));
            }
        }

        // Right-aligned [済] pill badge when already visited
        let badge_reserve = if btn.visited {
            let bw = 22.0;
            let bh = 12.0;
            let bx = start_x + btn_w - bw - 6.0;
            let by = y + (btn_h - bh) * 0.5;
            let (p_fill, p_border, p_fg) =
                status_pill_colors(pal.read_indicator_rgb, pal.is_light_surface, 1.0);
            push_panel_box(out, [bx, by, bw, bh], p_fill, p_border, 0.7, 0.0, false);
            atlas.push_plain_text_styled(
                out,
                "済",
                bx + 7.2,
                by + 2.0,
                7.2,
                viewport_scale,
                p_fg,
                None,
            );
            bw + 12.0
        } else {
            8.0
        };

        let font_size = if count > 5 { 9.2 } else { 10.2 };
        let prefix = format!("{}. ", row + 1);
        let raw_label = format!("{prefix}{}", btn.label);
        let max_lbl_w = (btn_w - text_left_pad - 6.0 - badge_reserve).max(40.0);
        let fitted = atlas.truncate_plain_text(&raw_label, max_lbl_w, font_size, viewport_scale);
        let ty = y + (btn_h - font_size) * 0.45;
        atlas.push_plain_text_styled(
            out,
            &fitted,
            start_x + text_left_pad,
            ty,
            font_size,
            viewport_scale,
            text_col,
            pal.choice_shadow,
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
    push_ois_choice_ui_styled(
        out,
        atlas,
        options,
        viewport_scale,
        &UiRenderStyle::modern(),
    )
}

/// Emits O.I.S. icon choice cards using the active [`UiRenderStyle`].
pub fn push_ois_choice_ui_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    options: &[OisChoiceButtonView],
    viewport_scale: f32,
    style: &UiRenderStyle<'_>,
) -> Vec<UiHitRect> {
    if options.is_empty() {
        return Vec::new();
    }
    if let Some(skin) = style.active_legacy_skin() {
        return push_ois_choice_legacy(out, atlas, options, viewport_scale, skin);
    }
    let count = options.len();
    let max_row_w = VIRTUAL_WIDTH - 20.0;
    let gap = if count > 4 { 6.0 } else { 10.0 };
    let card_w =
        ((max_row_w - (count.saturating_sub(1)) as f32 * gap) / count as f32).clamp(44.0, 104.0);
    let card_h = 34.0;
    let total_w = count as f32 * card_w + (count.saturating_sub(1)) as f32 * gap;
    let start_x = ((VIRTUAL_WIDTH - total_w) * 0.5).max(8.0);
    let y = 132.0;

    let mut hits = Vec::with_capacity(count);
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
        let raw_label = if opt.visited {
            format!("O.I.S. #{} [済]", opt.icon_id)
        } else {
            format!("O.I.S. #{}", opt.icon_id)
        };
        let font_size = if count > 4 { 8.0 } else { 9.5 };
        let pad_x = if count > 4 { 5.0 } else { 10.0 };
        let fitted = atlas.truncate_plain_text(
            &raw_label,
            (card_w - pad_x * 2.0).max(20.0),
            font_size,
            viewport_scale,
        );
        atlas.push_plain_text(
            out,
            &fitted,
            x + pad_x,
            y + 11.0,
            font_size,
            viewport_scale,
            [1.0, 0.95, 0.98, 1.0],
            true,
        );
    }
    hits
}

fn push_ois_choice_legacy(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    options: &[OisChoiceButtonView],
    viewport_scale: f32,
    skin: &UiSkinSet,
) -> Vec<UiHitRect> {
    let pal = skin.palette;
    let count = options.len();
    let gap = if count > 4 { 6.0 } else { 10.0 };
    let max_card_w =
        ((VIRTUAL_WIDTH - 24.0 - (count.saturating_sub(1)) as f32 * gap) / count as f32).max(24.0);
    let card_w = 104.0_f32.min(max_card_w);
    let card_h = 34.0;
    let total_w = count as f32 * card_w + (count.saturating_sub(1)) as f32 * gap;
    let start_x = (VIRTUAL_WIDTH - total_w) * 0.5;
    let y = 132.0;

    let has_native_ois = skin.ois_icons.is_some() || skin.ois_focus.is_some();
    let mut hits = Vec::with_capacity(count);

    for (i, opt) in options.iter().enumerate() {
        let x = start_x + i as f32 * (card_w + gap);
        let rect = [x, y, card_w, card_h];
        hits.push(UiHitRect {
            index: opt.index,
            rect,
        });

        let (bg, border, text_col) = if opt.selected {
            (
                pal.panel_selected_fill,
                pal.panel_selected_border,
                pal.choice_selected_text,
            )
        } else if opt.visited {
            (
                with_alpha(pal.panel_fill, 0.80),
                with_alpha(pal.panel_border, 0.62),
                pal.choice_visited_text,
            )
        } else {
            (pal.panel_fill, pal.panel_border, pal.choice_text)
        };

        if has_native_ois {
            if opt.selected {
                if let Some(focus) = skin.ois_focus.as_ref() {
                    let focus_rect =
                        clamp_rect_in_canvas([x - 3.0, y - 3.0, card_w + 6.0, card_h + 6.0], 0.0);
                    push_sprite_slice(out, focus_rect, focus, 0.96, 0);
                }
            }
            push_panel_box(
                out,
                rect,
                with_alpha(bg, 0.88),
                border,
                1.0,
                if pal.is_light_surface { 0.14 } else { 0.22 },
                true,
            );
            let mut tx = x + 10.0;
            if let Some(icons) = skin.ois_icons.as_ref() {
                let icon_sz = (card_h - 10.0).min(card_w * 0.42).max(14.0);
                let icon_rect = [x + 6.0, y + (card_h - icon_sz) * 0.5, icon_sz, icon_sz];
                push_sprite_slice(
                    out,
                    icon_rect,
                    icons,
                    if opt.visited && !opt.selected {
                        0.72
                    } else {
                        1.0
                    },
                    opt.icon_id as usize,
                );
                tx = icon_rect[0] + icon_rect[2] + 6.0;
            }
            let raw = if opt.visited {
                format!("#{} 済", opt.icon_id)
            } else {
                format!("#{}", opt.icon_id)
            };
            let max_tw = (x + card_w - tx - 6.0).max(18.0);
            let label = atlas.truncate_plain_text(&raw, max_tw, 9.2, viewport_scale);
            atlas.push_plain_text_styled(
                out,
                &label,
                tx,
                y + 11.2,
                9.2,
                viewport_scale,
                text_col,
                pal.choice_shadow,
            );
        } else {
            push_panel_box(
                out,
                rect,
                bg,
                border,
                1.0,
                if pal.is_light_surface { 0.14 } else { 0.24 },
                true,
            );
            let raw = if opt.visited {
                format!("O.I.S. #{} [済]", opt.icon_id)
            } else {
                format!("O.I.S. #{}", opt.icon_id)
            };
            let label =
                atlas.truncate_plain_text(&raw, (card_w - 16.0).max(20.0), 9.2, viewport_scale);
            atlas.push_plain_text_styled(
                out,
                &label,
                x + 8.0,
                y + 11.2,
                9.2,
                viewport_scale,
                text_col,
                pal.choice_shadow,
            );
        }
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
    push_tsukkomi_hud_styled(
        out,
        atlas,
        view,
        viewport_scale,
        pulse_phase,
        &UiRenderStyle::modern(),
    );
}

/// Emits Tsukkomi timed prompt HUD using the active [`UiRenderStyle`].
pub fn push_tsukkomi_hud_styled(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &TsukkomiHudView,
    viewport_scale: f32,
    pulse_phase: f32,
    style: &UiRenderStyle<'_>,
) {
    if let Some(skin) = style.active_legacy_skin() {
        let pal = skin.palette;
        let [rx, ry, rw, rh] = view.rect;
        let raw_rect = if rw > 0 && rh > 0 {
            [rx as f32, ry as f32, rw as f32, rh as f32]
        } else {
            [150.0, 64.0, 180.0, 96.0]
        };
        let rect = clamp_rect_in_canvas(raw_rect, 2.0);
        let pulse = 0.6 + 0.4 * (pulse_phase * 8.0).sin().abs();
        let border = rgb_with_alpha(pal.accent_rgb, pulse);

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

        let bar_w = 180.0;
        let bar_x = (VIRTUAL_WIDTH - bar_w) * 0.5;
        let bar_y = 14.0;
        push_panel_box(
            out,
            [bar_x - 4.0, bar_y - 2.0, bar_w + 8.0, 22.0],
            pal.panel_fill,
            rgb_with_alpha(pal.accent_rgb, 0.92),
            1.0,
            if pal.is_light_surface { 0.14 } else { 0.24 },
            true,
        );
        atlas.push_plain_text_styled(
            out,
            "ツッコミ! (Click / Space)",
            bar_x + 4.0,
            bar_y,
            9.5,
            viewport_scale,
            pal.body_text,
            pal.body_shadow,
        );
        let track_col = if pal.is_light_surface {
            with_alpha(pal.muted_text, 0.35)
        } else {
            with_alpha(pal.panel_border, 0.35)
        };
        out.push(QuadCommand::solid_hud(
            [bar_x, bar_y + 13.0, bar_w, 4.0],
            track_col,
        ));
        out.push(QuadCommand::solid_hud(
            [
                bar_x,
                bar_y + 13.0,
                bar_w * view.progress.clamp(0.0, 1.0),
                4.0,
            ],
            rgb_with_alpha(pal.accent_rgb, 1.0),
        ));
        return;
    }
    let [rx, ry, rw, rh] = view.rect;
    let raw_rect = if rw > 0 && rh > 0 {
        [rx as f32, ry as f32, rw as f32, rh as f32]
    } else {
        [150.0, 64.0, 180.0, 96.0]
    };
    let rect = clamp_rect_in_canvas(raw_rect, 2.0);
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
