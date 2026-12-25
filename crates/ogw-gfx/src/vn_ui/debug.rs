use super::{push_border_frame, TouchHudButton, TouchHudHitRect, UiHitRect};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;

/// One warning or error in the inspector's recent diagnostics.
#[derive(Clone, Copy)]
pub struct DebugDiagnosticView<'a> {
    pub is_error: bool,
    pub message: &'a str,
}

/// Read-only snapshot of the active disc, VM and presentation state.
/// Supply trace and diagnostics oldest first. Summary rows include their own
/// labels (e.g. "BG", "Live2D", "Voice") and have room for about 50 ASCII chars.
#[derive(Default)]
pub struct DebugInspectorView<'a> {
    pub disc_id: &'a str,
    pub generation: &'a str,
    pub script_stem: &'a str,
    pub pc: usize,
    pub fps: f32,
    pub frame_ms: f32,
    pub errors: usize,
    pub warnings: usize,
    pub trace: &'a [String],
    pub layers: &'a [String],
    pub actors: &'a [String],
    pub audio: &'a [String],
    pub diagnostics: &'a [DebugDiagnosticView<'a>],
}

/// Keep a single row within its column, even for long paths and CJK text.
pub(super) fn inspector_text<'a>(
    atlas: &GlyphAtlas,
    text: &'a str,
    width: f32,
    scale: f32,
) -> std::borrow::Cow<'a, str> {
    let advance = |ch| atlas.font().advance_px(ch, 8.0 * scale) / scale;
    let mut remaining = width;
    let mut end = 0;
    let ellipsis = advance('…');
    for (i, ch) in text.char_indices() {
        remaining -= advance(ch);
        if remaining < 0.0 || ch.is_control() {
            return format!("{}…", &text[..end]).into();
        }
        if remaining >= ellipsis {
            end = i + ch.len_utf8();
        }
    }
    text.into()
}

/// Draw a non-interactive inspector below the touch bar and above the dialogue
/// nameplate. Emit interactive menus afterwards to keep their controls visible.
pub fn push_debug_inspector_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &DebugInspectorView<'_>,
    viewport_scale: f32,
) {
    const TEXT: [f32; 4] = [0.91, 0.94, 1.0, 1.0];
    const ACCENT: [f32; 4] = [0.49, 0.88, 1.0, 1.0];
    const MUTED: [f32; 4] = [0.68, 0.75, 0.84, 1.0];
    const ERROR: [f32; 4] = [1.0, 0.48, 0.46, 1.0];
    const WARN: [f32; 4] = [1.0, 0.76, 0.31, 1.0];
    let scale = viewport_scale.max(0.75);
    let pc = format!(" @ {}", view.pc);
    let pc_width = atlas.measure_plain_width(&pc, 8.0, scale);
    let mut label = |out: &mut Vec<QuadCommand>, text: &str, x, y, width, color| {
        let text = inspector_text(atlas, text, width, scale);
        atlas.push_plain_text(out, &text, x, y, 8.0, scale, color, false)
    };

    out.push(QuadCommand::solid_hud(
        [6.0, 24.0, 468.0, 140.0],
        [0.025, 0.04, 0.075, 0.78],
    ));
    out.push(QuadCommand::solid_hud(
        [6.0, 24.0, 468.0, 16.0],
        [0.08, 0.15, 0.24, 0.86],
    ));
    out.push(QuadCommand::solid_hud(
        [233.0, 44.0, 0.75, 116.0],
        [0.45, 0.68, 0.87, 0.46],
    ));
    label(out, view.disc_id, 12.0, 28.0, 55.0, ACCENT);
    label(out, view.generation, 70.0, 28.0, 41.0, MUTED);
    let stem_width = label(out, view.script_stem, 114.0, 28.0, 151.0 - pc_width, TEXT);
    label(out, &pc, 114.0 + stem_width, 28.0, pc_width + 1.0, ACCENT);
    let timing = format!("{:.1} FPS   {:.1} ms", view.fps, view.frame_ms);
    label(out, &timing, 270.0, 28.0, 96.0, TEXT);
    for (x, name, count, tint) in [
        (370.0, "ERR", view.errors, ERROR),
        (421.0, "WARN", view.warnings, WARN),
    ] {
        let color = if count == 0 { MUTED } else { tint };
        out.push(QuadCommand::solid_hud(
            [x, 26.0, 48.0, 12.0],
            [color[0], color[1], color[2], 0.15],
        ));
        label(out, &format!("{name} {count}"), x + 3.0, 28.0, 43.0, color);
    }

    label(
        out,
        "IR  /  VARIABLES  /  BRANCHES",
        12.0,
        43.0,
        216.0,
        ACCENT,
    );
    let trace = &view.trace[view.trace.len().saturating_sub(12)..];
    for (i, line) in trace.iter().enumerate() {
        let y = 53.0 + 9.0 * i as f32;
        let latest = i + 1 == trace.len();
        if latest {
            out.push(QuadCommand::solid_hud(
                [9.0, y - 0.5, 221.0, 9.0],
                [0.18, 0.53, 0.75, 0.32],
            ));
        }
        label(
            out,
            line,
            12.0,
            y,
            216.0,
            if latest { ACCENT } else { TEXT },
        );
    }
    if trace.is_empty() {
        label(out, "Waiting for events", 12.0, 53.0, 216.0, MUTED);
    }

    label(
        out,
        "LAYERS  /  ACTORS  /  AUDIO",
        239.0,
        43.0,
        230.0,
        ACCENT,
    );
    let groups = [
        (view.layers, "No layers", TEXT),
        (view.actors, "No actors", [0.8, 0.76, 1.0, 1.0]),
        (view.audio, "Audio idle", [0.59, 0.93, 0.79, 1.0]),
    ];
    // Each group can use up to three rows plus any space left by shorter groups.
    let mut spare = 9 - groups
        .iter()
        .map(|(rows, _, _)| rows.len().clamp(1, 3))
        .sum::<usize>();
    let mut y = 53.0;
    for (rows, empty, color) in groups {
        if rows.is_empty() {
            label(out, empty, 239.0, y, 230.0, MUTED);
            y += 9.0;
        }
        let extra = spare.min(rows.len().saturating_sub(3));
        spare -= extra;
        for row in rows.iter().take(3 + extra) {
            label(out, row, 239.0, y, 230.0, color);
            y += 9.0;
        }
    }

    let recent = &view.diagnostics[view.diagnostics.len().saturating_sub(3)..];
    for (i, entry) in recent.iter().enumerate() {
        let y = 134.0 + 9.0 * i as f32;
        let (name, color) = if entry.is_error {
            ("ERR", ERROR)
        } else {
            ("WARN", WARN)
        };
        out.push(QuadCommand::solid_hud(
            [237.0, y - 0.5, 234.0, 9.0],
            [color[0], color[1], color[2], 0.13],
        ));
        label(out, name, 239.0, y, 24.0, color);
        label(out, entry.message, 264.0, y, 204.0, color);
    }
}

/// Labeled bounding box in virtual `480×272` coordinates for the visual debug wireframe overlay.
#[derive(Debug, Clone, PartialEq)]
pub struct VisualDebugBox {
    pub label: String,
    pub rect: [f32; 4],
}

/// Snapshot of live interactive hit-rects, actor bounding boxes, and UI QA geometry violations
/// rendered by [`push_visual_debug_bounds_ui`] when `Shift+F10` is toggled on.
pub struct VisualDebugBoundsView<'a> {
    pub ui_hit_rects: &'a [UiHitRect],
    pub touch_hud_hits: &'a [TouchHudHitRect],
    pub actor_bounds: &'a [VisualDebugBox],
    pub qa_flags: &'a [crate::frame_qa::VisualQaFlag],
    /// Optional active `(dialogue_box_rect, nameplate_rect)` guide wireframes matching the
    /// live Legacy/Modern dialogue layout; `None` when no dialogue box is visible.
    pub dialogue_guide_rects: Option<([f32; 4], [f32; 4])>,
}

fn touch_hud_button_label(button: TouchHudButton) -> &'static str {
    match button {
        TouchHudButton::Menu => "Menu",
        TouchHudButton::Auto => "Auto",
        TouchHudButton::SkipRead => "Skip",
        TouchHudButton::Backlog => "Log",
        TouchHudButton::QuickSave => "QS",
        TouchHudButton::QuickLoad => "QL",
        TouchHudButton::HideUi => "Hide",
        TouchHudButton::SwitchDisc => "Disc",
    }
}

fn clamp_debug_rect(rect: [f32; 4], margin: f32) -> Option<[f32; 4]> {
    let [x, y, w, h] = rect;
    if !x.is_finite() || !y.is_finite() || !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0
    {
        return None;
    }
    let m = margin.max(0.25);
    let max_x = (VIRTUAL_WIDTH - m).max(m);
    let max_y = (VIRTUAL_HEIGHT - m).max(m);
    let x0 = x.clamp(m, max_x);
    let y0 = y.clamp(m, max_y);
    let x1 = (x + w).clamp(m, max_x);
    let y1 = (y + h).clamp(m, max_y);
    if x1 <= x0 || y1 <= y0 {
        None
    } else {
        Some([x0, y0, x1 - x0, y1 - y0])
    }
}

#[allow(clippy::too_many_arguments)]
fn push_debug_tag(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    text: &str,
    anchor_x: f32,
    anchor_y: f32,
    align_right: bool,
    accent: [f32; 4],
    viewport_scale: f32,
) {
    let font_size = 5.8;
    let max_text_w = 176.0;
    let fitted = atlas.truncate_plain_text(text, max_text_w, font_size, viewport_scale);
    if fitted.is_empty() {
        return;
    }
    let tw = atlas.measure_plain_width(&fitted, font_size, viewport_scale);
    let pill_w = (tw + 5.0).min(VIRTUAL_WIDTH - 4.0);
    let pill_h = 8.4;
    let raw_x = if align_right {
        anchor_x - pill_w
    } else {
        anchor_x
    };
    let tx = if raw_x.is_finite() {
        raw_x.clamp(1.5, (VIRTUAL_WIDTH - pill_w - 1.5).max(1.5))
    } else {
        1.5
    };
    let ty = if anchor_y.is_finite() {
        anchor_y.clamp(1.5, (VIRTUAL_HEIGHT - pill_h - 1.5).max(1.5))
    } else {
        1.5
    };
    out.push(QuadCommand::solid_hud(
        [tx, ty, pill_w, pill_h],
        [0.02, 0.04, 0.08, 0.84],
    ));
    push_border_frame(
        out,
        [tx, ty, pill_w, pill_h],
        0.4,
        [accent[0], accent[1], accent[2], accent[3] * 0.85],
    );
    atlas.push_plain_text(
        out,
        &fitted,
        tx + 2.5,
        ty + 1.0,
        font_size,
        viewport_scale,
        accent,
        false,
    );
}

/// Draws color-coded debug wireframes and compact coordinate tags in virtual `480×272` space.
pub fn push_visual_debug_bounds_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &VisualDebugBoundsView<'_>,
    viewport_scale: f32,
) {
    const GREEN: [f32; 4] = [0.25, 0.92, 0.45, 0.85];
    const GREEN_INNER: [f32; 4] = [0.25, 0.92, 0.45, 0.55];
    const AMBER: [f32; 4] = [1.0, 0.72, 0.18, 0.92];
    const CYAN: [f32; 4] = [0.18, 0.88, 1.0, 0.92];
    const RED: [f32; 4] = [1.0, 0.22, 0.24, 0.98];
    const RED_FILL: [f32; 4] = [1.0, 0.22, 0.24, 0.16];

    // 1. Green: virtual 480×272 safe-area border, title-safe margin, and active dialogue guides.
    push_border_frame(out, [1.0, 1.0, 478.0, 270.0], 0.75, GREEN);
    push_border_frame(out, [12.0, 12.0, 456.0, 248.0], 0.5, GREEN_INNER);
    if let Some((box_rect, nameplate_rect)) = view.dialogue_guide_rects {
        push_border_frame(out, box_rect, 0.65, GREEN);
        push_border_frame(out, nameplate_rect, 0.55, GREEN);
    }

    // 2. Amber: active 2D portrait / Live2D / MotionPortrait / 3D actor bounding boxes.
    for actor in view.actor_bounds {
        let [x, y, w, h] = actor.rect;
        if let Some(clamped) = clamp_debug_rect(actor.rect, 0.75) {
            push_border_frame(out, clamped, 0.75, AMBER);
        }
        let tag_y = if y >= 11.0 { y - 9.0 } else { y + 1.5 };
        let tag = format!("{} {:.0},{:.0} {:.0}×{:.0}", actor.label, x, y, w, h);
        push_debug_tag(out, atlas, &tag, x, tag_y, false, AMBER, viewport_scale);
    }

    // 3. Cyan: interactive UI hit-rects and mobile touch HUD button rects.
    for hit in view.ui_hit_rects {
        let [x, y, _, _] = hit.rect;
        if let Some(clamped) = clamp_debug_rect(hit.rect, 0.75) {
            push_border_frame(out, clamped, 0.75, CYAN);
        }
        let tag_y = if y >= 11.0 { y - 9.0 } else { y + 1.5 };
        let tag = format!("#{} {:.0},{:.0}", hit.index, x, y);
        push_debug_tag(out, atlas, &tag, x, tag_y, false, CYAN, viewport_scale);
    }
    for hud in view.touch_hud_hits {
        let [x, y, _, h] = hud.rect;
        if let Some(clamped) = clamp_debug_rect(hud.rect, 0.75) {
            push_border_frame(out, clamped, 0.75, CYAN);
        }
        let tag_y = if y >= 11.0 { y - 9.0 } else { y + h + 1.5 };
        let tag = format!("HUD:{}", touch_hud_button_label(hud.button));
        push_debug_tag(out, atlas, &tag, x, tag_y, false, CYAN, viewport_scale);
    }

    // 4. Red: active UI layout QA violations with thicker border and faint fill tint.
    for flag in view.qa_flags {
        let Some(rect) = flag.rect else {
            continue;
        };
        if let Some(clamped) = clamp_debug_rect(rect, 1.25) {
            out.push(QuadCommand::solid_hud(clamped, RED_FILL));
            push_border_frame(out, clamped, 1.25, RED);
            let tag_y = if clamped[1] >= 12.0 {
                clamped[1] - 9.5
            } else {
                clamped[1] + 2.0
            };
            push_debug_tag(
                out,
                atlas,
                &flag.code,
                clamped[0],
                tag_y,
                false,
                RED,
                viewport_scale,
            );
        } else {
            push_debug_tag(
                out,
                atlas,
                &flag.code,
                rect[0],
                rect[1],
                false,
                RED,
                viewport_scale,
            );
        }
    }

    // 5. Top-left legend chip + optional top-right QA summary pill.
    let total_hits = view.ui_hit_rects.len() + view.touch_hud_hits.len();
    let legend = format!(
        "DEBUG BOUNDS  HIT:{}  ACT:{}  QA:{}",
        total_hits,
        view.actor_bounds.len(),
        view.qa_flags.len()
    );
    push_debug_tag(out, atlas, &legend, 3.0, 3.0, false, GREEN, viewport_scale);

    if !view.qa_flags.is_empty() {
        let summary = format!("QA: {} flags", view.qa_flags.len());
        push_debug_tag(
            out,
            atlas,
            &summary,
            VIRTUAL_WIDTH - 3.0,
            3.0,
            true,
            RED,
            viewport_scale,
        );
    }
}
