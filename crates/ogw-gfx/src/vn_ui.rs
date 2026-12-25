use ogw_script::DialogueLine;

use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, TextRenderOptions};

/// Draws a clean 4-edge perimeter border frame around `rect` without filling the interior,
/// preventing double-composited border bleed-through under translucent panels.
pub fn push_border_frame(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    thickness: f32,
    color: [f32; 4],
) {
    let t = thickness.max(0.25);
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 || color[3] <= 0.001 {
        return;
    }
    // Top and bottom span across corners; left and right fill between them (zero corner overlap).
    out.push(QuadCommand::solid_hud(
        [x - t, y - t, w + t * 2.0, t],
        color,
    ));
    out.push(QuadCommand::solid_hud(
        [x - t, y + h, w + t * 2.0, t],
        color,
    ));
    out.push(QuadCommand::solid_hud([x - t, y, t, h], color));
    out.push(QuadCommand::solid_hud([x + w, y, t, h], color));
}

/// Draws a translucent UI panel with an optional non-overlapping drop shadow (right/bottom edge
/// strips), clean 4-edge perimeter border, and optional subtle top specular highlight strip.
#[allow(clippy::too_many_arguments)]
pub fn push_panel_box(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    fill: [f32; 4],
    border: [f32; 4],
    border_thickness: f32,
    shadow_alpha: f32,
    top_highlight: bool,
) {
    let [x, y, w, h] = rect;
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    if shadow_alpha > 0.005 {
        let s = 2.0;
        let sc = [0.0, 0.0, 0.0, shadow_alpha.clamp(0.0, 1.0)];
        // Right and bottom exterior drop-shadow strips avoid darkening translucent panel fill.
        out.push(QuadCommand::solid_hud(
            [x + w + border_thickness, y + s, s, h + border_thickness],
            sc,
        ));
        out.push(QuadCommand::solid_hud(
            [x + s, y + h + border_thickness, w, s],
            sc,
        ));
    }
    out.push(QuadCommand::solid_hud(rect, fill));
    if top_highlight && h > 4.0 {
        out.push(QuadCommand::solid_hud(
            [x, y, w, 1.0],
            [1.0, 1.0, 1.0, 0.14 * fill[3].clamp(0.0, 1.0)],
        ));
    }
    push_border_frame(out, rect, border_thickness, border);
}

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

/// Single rolling backlog line view.
pub struct BacklogLineView<'a> {
    pub speaker: Option<&'a str>,
    pub line: &'a DialogueLine,
    pub voiced: bool,
}

/// Interactive backlog entry view supporting clickable voiced replay and active playback state.
pub struct BacklogEntryView<'a> {
    pub entry_index: usize,
    pub speaker: Option<&'a str>,
    pub line: &'a DialogueLine,
    pub voiced: bool,
    pub is_playing: bool,
}

/// Single Toradora `OP 803` MotionPortrait conversation topic view.
pub struct MpTopicItemView<'a> {
    pub index: usize,
    pub title: &'a str,
    pub selected: bool,
}

/// Single Toradora `OP 803` intensity / dialogue approach option view.
pub struct MpTopicOptionView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub selected: bool,
}

/// View model for Toradora's `OP 803` MotionPortrait topic & intensity selection UI.
pub struct MpTopicMenuView<'a> {
    pub emotion_label: &'a str,
    pub topics: &'a [MpTopicItemView<'a>],
    pub expanded_topic_title: Option<&'a str>,
    pub options: &'a [MpTopicOptionView<'a>],
}

/// Town map pin view (`OP 1102`).
pub struct TownMapPinView<'a> {
    pub name: &'a str,
    pub x: i32,
    pub y: i32,
}

/// Inventory item view (`ItemList.csv.gz` + `OP 904`).
pub struct InventoryItemView<'a> {
    pub name: &'a str,
    pub description: &'a str,
}

/// View model for Toradora's top HUD (date, `placename.txt.gz` location, inventory, town map pins).
pub struct ToradoraHudView<'a> {
    pub calendar_date: Option<(u8, u8, u8)>,
    pub location_name: Option<&'a str>,
    pub inventory: &'a [InventoryItemView<'a>],
    pub inventory_open: bool,
    pub map_overlay_active: bool,
    pub map_pins: &'a [TownMapPinView<'a>],
    pub map_event_labels: &'a [&'a str],
}

/// View model for Oreimo `OP 1600` (clue/chat) and `OP 1700` (mail/BBS) document popups.
pub struct OreimoDocumentView<'a> {
    pub is_mail_bbs: bool,
    pub title: Option<&'a str>,
    pub author: Option<&'a str>,
    pub date: Option<&'a str>,
    pub lines: &'a [String],
}

/// Action identifier for buttons in the slim mobile touch HUD bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TouchHudButton {
    Menu,
    Auto,
    SkipRead,
    Backlog,
    QuickSave,
    QuickLoad,
    HideUi,
    SwitchDisc,
}

/// Interactive hit-test rectangle for a mobile touch HUD bar button in virtual `480×272` space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TouchHudHitRect {
    pub button: TouchHudButton,
    pub rect: [f32; 4],
}

impl TouchHudHitRect {
    pub fn contains(&self, vx: f32, vy: f32) -> bool {
        vx >= self.rect[0]
            && vx <= self.rect[0] + self.rect[2]
            && vy >= self.rect[1]
            && vy <= self.rect[1] + self.rect[3]
    }
}

/// View model for the slim mobile touch HUD bar (Android / touch devices).
pub struct MobileTouchHudView<'a> {
    pub auto_mode: bool,
    pub skip_read_mode: bool,
    pub backlog_open: bool,
    pub disc_label: Option<&'a str>,
    pub can_switch_disc: bool,
}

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
fn inspector_text<'a>(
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

/// Emits a sleek, compact top chapter or system unlock ribbon.
pub fn push_banner_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    text: &str,
    alpha: f32,
    viewport_scale: f32,
) {
    push_banner_ui_at(out, atlas, text, alpha, None, 5.0, viewport_scale);
}

/// Emits a sleek, compact chapter or system unlock ribbon at an optional left edge (`None` =
/// horizontally centered) and explicit virtual `y` position.
#[allow(clippy::too_many_arguments)]
pub fn push_banner_ui_at(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    text: &str,
    alpha: f32,
    left_x: Option<f32>,
    y: f32,
    viewport_scale: f32,
) {
    let a = alpha.clamp(0.0, 1.0);
    if a <= 0.01 || text.is_empty() {
        return;
    }
    let font_size = 9.0;
    let max_text_w = match left_x {
        Some(lx) => (VIRTUAL_WIDTH - lx - 38.0).max(64.0),
        None => VIRTUAL_WIDTH - 64.0,
    };
    let fitted = atlas.truncate_plain_text(text, max_text_w, font_size, viewport_scale);
    let tw = atlas.measure_plain_width(&fitted, font_size, viewport_scale);
    let max_w = match left_x {
        Some(lx) => (VIRTUAL_WIDTH - lx - 12.0).max(96.0),
        None => VIRTUAL_WIDTH - 32.0,
    };
    let w = (tw + 26.0).clamp(96.0, max_w);
    let h = 16.5;
    let x = match left_x {
        Some(lx) => lx,
        None => (VIRTUAL_WIDTH - w) * 0.5,
    };

    push_panel_box(
        out,
        [x, y, w, h],
        [0.04, 0.07, 0.14, 0.86 * a],
        [0.64, 0.82, 1.0, 0.72 * a],
        0.8,
        0.22 * a,
        true,
    );
    out.push(QuadCommand::solid_hud(
        [x, y, 2.5, h],
        [0.54, 0.86, 1.0, 0.90 * a],
    ));
    out.push(QuadCommand::solid_hud(
        [x + w - 2.5, y, 2.5, h],
        [0.54, 0.86, 1.0, 0.90 * a],
    ));
    atlas.push_plain_text(
        out,
        &fitted,
        x + (w - tw) * 0.5,
        y + 3.5,
        font_size,
        viewport_scale,
        [1.0, 0.98, 0.92, a],
        true,
    );
}

/// Emits the cutscene playback overlay card when a movie trigger fires without an active video decoder.
pub fn push_movie_handoff_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    filename: &str,
    skippable: bool,
    viewport_scale: f32,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.03, 0.05, 0.90],
    ));
    let card = [70.0, 86.0, 340.0, 96.0];
    push_panel_box(
        out,
        card,
        [0.05, 0.08, 0.15, 0.95],
        [0.52, 0.78, 1.0, 0.86],
        1.0,
        0.38,
        true,
    );

    atlas.push_plain_text(
        out,
        "Cutscene Playback",
        card[0] + 18.0,
        card[1] + 14.0,
        12.0,
        viewport_scale,
        [0.65, 0.88, 1.0, 1.0],
        true,
    );
    let fitted_name = atlas.truncate_plain_text(filename, card[2] - 36.0, 10.5, viewport_scale);
    atlas.push_plain_text(
        out,
        &fitted_name,
        card[0] + 18.0,
        card[1] + 38.0,
        10.5,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );
    let hint = if skippable {
        "Press Space / Enter / Click to skip cutscene"
    } else {
        "Press Space / Enter / Click to continue"
    };
    atlas.push_plain_text(
        out,
        hint,
        card[0] + 18.0,
        card[1] + 66.0,
        8.6,
        viewport_scale,
        [0.78, 0.84, 0.92, 0.92],
        true,
    );
}

/// Emits the full-viewport scrollable dialogue backlog overlay (non-interactive wrapper).
pub fn push_backlog_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    entries: &[BacklogLineView<'_>],
    scroll_from_bottom: usize,
    viewport_scale: f32,
) {
    let wrapped: Vec<BacklogEntryView<'_>> = entries
        .iter()
        .enumerate()
        .map(|(i, e)| BacklogEntryView {
            entry_index: i,
            speaker: e.speaker,
            line: e.line,
            voiced: e.voiced,
            is_playing: false,
        })
        .collect();
    let _ = push_backlog_overlay_interactive(
        out,
        atlas,
        &wrapped,
        scroll_from_bottom,
        viewport_scale,
        false,
    );
}

/// Emits the interactive scrollable dialogue backlog overlay with speaker pills,
/// voiced replay badges, active playback highlight, scrollbar track + thumb, and
/// touch/desktop-aware header hint. Returns clickable [`UiHitRect`]s for voiced rows
/// where `index == entry_index`.
pub fn push_backlog_overlay_interactive(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    entries: &[BacklogEntryView<'_>],
    scroll_from_bottom: usize,
    viewport_scale: f32,
    touch_mode: bool,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.08, 0.92],
    ));

    // Header bar
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, 22.0],
        [0.07, 0.11, 0.21, 0.96],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, 22.0, VIRTUAL_WIDTH, 1.0],
        [0.48, 0.76, 1.0, 0.72],
    ));
    let hint = if touch_mode {
        format!(
            "BACKLOG ({})  —  Tap ♪ to replay  |  Swipe: Scroll  |  Back: Close",
            entries.len()
        )
    } else {
        format!(
            "BACKLOG ({})  —  Click ♪ to replay  |  Wheel/Arrows: Scroll  |  B/Esc: Close",
            entries.len()
        )
    };
    let fitted_hint = atlas.truncate_plain_text(&hint, VIRTUAL_WIDTH - 20.0, 8.0, viewport_scale);
    atlas.push_plain_text(
        out,
        &fitted_hint,
        12.0,
        5.8,
        8.0,
        viewport_scale,
        [0.78, 0.90, 1.0, 1.0],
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
            [0.72, 0.76, 0.84, 0.86],
            true,
        );
        return Vec::new();
    }

    let visible_slots = 5usize;
    let max_scroll = entries.len().saturating_sub(visible_slots);
    let clamped_scroll = scroll_from_bottom.min(max_scroll);
    let end = entries.len().saturating_sub(clamped_scroll);
    let start = end.saturating_sub(visible_slots);

    let row_x = 10.0;
    let row_w = VIRTUAL_WIDTH - 28.0;
    let row_h = 43.0;
    let row_gap = 4.0;
    let list_top = 28.0;
    let mut y = list_top;
    let mut hits = Vec::new();

    for item in &entries[start..end] {
        let rect = [row_x, y, row_w, row_h];
        let (fill, border) = if item.is_playing {
            ([0.11, 0.24, 0.34, 0.94], [0.46, 0.92, 1.0, 0.96])
        } else if item.voiced {
            ([0.07, 0.11, 0.20, 0.88], [0.42, 0.62, 0.84, 0.74])
        } else {
            ([0.06, 0.09, 0.16, 0.84], [0.32, 0.42, 0.58, 0.58])
        };
        push_panel_box(out, rect, fill, border, 0.8, 0.18, true);

        if item.voiced {
            hits.push(UiHitRect {
                index: item.entry_index,
                rect,
            });
            // Voiced replay pill badge (right-aligned in row header)
            let (badge_lbl, b_fill, b_border, b_col) = if item.is_playing {
                (
                    "♪ PLAYING",
                    [0.14, 0.34, 0.46, 0.96],
                    [0.52, 0.94, 1.0, 1.0],
                    [0.92, 1.0, 1.0, 1.0],
                )
            } else {
                (
                    "▶ ♪ VOICE",
                    [0.09, 0.16, 0.28, 0.92],
                    [0.48, 0.74, 0.96, 0.82],
                    [0.74, 0.90, 1.0, 0.96],
                )
            };
            let bw = atlas.measure_plain_width(badge_lbl, 6.8, viewport_scale) + 10.0;
            let bx = row_x + row_w - bw - 6.0;
            let by = y + 3.0;
            push_panel_box(out, [bx, by, bw, 11.5], b_fill, b_border, 0.7, 0.0, false);
            atlas.push_plain_text(
                out,
                badge_lbl,
                bx + 5.0,
                by + 2.0,
                6.8,
                viewport_scale,
                b_col,
                false,
            );
        }

        // Speaker pill badge (left-aligned in row header)
        let spk = item.speaker.unwrap_or("—");
        let spk_max_w = if item.voiced { 200.0 } else { 260.0 };
        let spk_fit = atlas.truncate_plain_text(spk, spk_max_w, 7.6, viewport_scale);
        let spk_w = (atlas.measure_plain_width(&spk_fit, 7.6, viewport_scale) + 10.0).max(28.0);
        push_panel_box(
            out,
            [row_x + 5.0, y + 3.0, spk_w, 11.5],
            [0.14, 0.12, 0.06, 0.86],
            [0.88, 0.74, 0.42, 0.65],
            0.6,
            0.0,
            false,
        );
        atlas.push_plain_text(
            out,
            &spk_fit,
            row_x + 10.0,
            y + 4.8,
            7.6,
            viewport_scale,
            [1.0, 0.92, 0.65, 1.0],
            false,
        );

        atlas.push_dialogue_line_with_options(
            out,
            item.line,
            row_x + 8.0,
            y + 16.5,
            row_w - 16.0,
            8.8,
            viewport_scale,
            [0.94, 0.96, 1.0, 0.96],
            None,
            TextRenderOptions {
                show_ruby: true,
                ruby_scale: 0.46,
                line_height_mult: 1.15,
                font_scale: 1.0,
            },
        );
        y += row_h + row_gap;
    }

    // Scrollbar track & thumb on right edge when history exceeds 1 page
    if entries.len() > visible_slots {
        let track_x = VIRTUAL_WIDTH - 10.0;
        let track_y = list_top;
        let track_w = 4.0;
        let track_h = visible_slots as f32 * (row_h + row_gap) - row_gap;
        out.push(QuadCommand::solid_hud(
            [track_x, track_y, track_w, track_h],
            [0.12, 0.16, 0.24, 0.85],
        ));
        let ratio = visible_slots as f32 / entries.len() as f32;
        let thumb_h = (track_h * ratio).clamp(16.0, track_h);
        let top_frac = start as f32 / max_scroll.max(1) as f32;
        let thumb_y = track_y + top_frac * (track_h - thumb_h);
        out.push(QuadCommand::solid_hud(
            [track_x, thumb_y, track_w, thumb_h],
            [0.52, 0.82, 1.0, 0.92],
        ));
    }

    hits
}

/// Emits Toradora's interactive `OP 803` MotionPortrait topic & intensity selection menu
/// backed by `mptable.dat` emotion lookup, returning clickable virtual `480×272` hit rectangles.
pub fn push_mp_topic_menu_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &MpTopicMenuView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    let mut hits = Vec::new();
    let is_option_stage = view.expanded_topic_title.is_some() && !view.options.is_empty();

    // Header badge showing live `mptable.dat` emotion level
    let header_w = 212.0;
    let header_h = 18.0;
    let header_x = 12.0;
    let header_y = 14.0;
    push_panel_box(
        out,
        [header_x, header_y, header_w, header_h],
        [0.14, 0.08, 0.05, 0.90],
        [0.96, 0.68, 0.34, 0.92],
        1.0,
        0.24,
        true,
    );
    let title_str = if let Some(topic) = view.expanded_topic_title {
        format!("話題: {topic}  [感情: {}]", view.emotion_label)
    } else {
        format!("会話トピック選択  [感情: {}]", view.emotion_label)
    };
    let title_fit = atlas.truncate_plain_text(&title_str, header_w - 14.0, 8.4, viewport_scale);
    atlas.push_plain_text(
        out,
        &title_fit,
        header_x + 8.0,
        header_y + 4.0,
        8.4,
        viewport_scale,
        [1.0, 0.94, 0.78, 1.0],
        true,
    );

    if is_option_stage {
        // Intensity / approach options submenu
        let btn_w = 236.0;
        let btn_h = 24.0;
        let gap = 5.0;
        let start_x = 12.0;
        let start_y = 38.0;

        for (row, opt) in view.options.iter().enumerate() {
            let y = start_y + row as f32 * (btn_h + gap);
            let rect = [start_x, y, btn_w, btn_h];
            hits.push(UiHitRect {
                index: opt.index,
                rect,
            });
            let (bg, border, text_col) = if opt.selected {
                (
                    [0.34, 0.16, 0.09, 0.95],
                    [1.0, 0.72, 0.36, 1.0],
                    [1.0, 0.99, 0.94, 1.0],
                )
            } else {
                (
                    [0.10, 0.08, 0.12, 0.86],
                    [0.72, 0.56, 0.42, 0.78],
                    [0.92, 0.90, 0.86, 0.95],
                )
            };
            push_panel_box(out, rect, bg, border, 1.0, 0.22, true);
            let label = format!("{}. {}", row + 1, opt.label);
            let fit = atlas.truncate_plain_text(&label, btn_w - 18.0, 9.0, viewport_scale);
            atlas.push_plain_text(
                out,
                &fit,
                start_x + 9.0,
                y + 6.5,
                9.0,
                viewport_scale,
                text_col,
                true,
            );
        }
    } else {
        // Topic slot selector cards (left side, leaving MotionPortrait bust clearly visible on right)
        let btn_w = 200.0;
        let btn_h = if view.topics.len() > 5 { 20.0 } else { 23.0 };
        let gap = 4.0;
        let start_x = 12.0;
        let start_y = 38.0;

        for (row, topic) in view.topics.iter().enumerate() {
            let y = start_y + row as f32 * (btn_h + gap);
            let rect = [start_x, y, btn_w, btn_h];
            hits.push(UiHitRect {
                index: topic.index,
                rect,
            });
            let (bg, border, text_col) = if topic.selected {
                (
                    [0.32, 0.18, 0.10, 0.94],
                    [1.0, 0.74, 0.38, 1.0],
                    [1.0, 0.99, 0.94, 1.0],
                )
            } else {
                (
                    [0.09, 0.08, 0.14, 0.84],
                    [0.64, 0.54, 0.44, 0.72],
                    [0.92, 0.90, 0.88, 0.94],
                )
            };
            push_panel_box(out, rect, bg, border, 1.0, 0.22, true);
            let label = format!("{}. {}", row + 1, topic.title);
            let fit = atlas.truncate_plain_text(&label, btn_w - 18.0, 9.0, viewport_scale);
            atlas.push_plain_text(
                out,
                &fit,
                start_x + 9.0,
                y + (btn_h - 9.0) * 0.45,
                9.0,
                viewport_scale,
                text_col,
                true,
            );
        }
    }
    hits
}

/// Emits Toradora! Portable! HUD overlays: calendar date, `placename.txt.gz` town location pill,
/// `ItemList.csv.gz` inventory badge/drawer, and `OP 1102` town map pins.
pub fn push_toradora_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ToradoraHudView<'_>,
    viewport_scale: f32,
) {
    // 1. Top-left date + town map location pill (`placename.txt.gz` / `OP 712`/`713`/`1004`/`1102`)
    let mut parts = Vec::new();
    if let Some((_period, month, day)) = view.calendar_date {
        if month > 0 && day > 0 {
            parts.push(format!("{month}/{day}"));
        }
    }
    if let Some(loc) = view.location_name {
        if !loc.is_empty() {
            parts.push(loc.to_string());
        }
    }
    if !parts.is_empty() {
        let font_size = 8.4;
        let raw_label = parts.join("  |  ");
        let label = atlas.truncate_plain_text(&raw_label, 234.0, font_size, viewport_scale);
        let tw = atlas.measure_plain_width(&label, font_size, viewport_scale);
        let w = (tw + 16.0).clamp(64.0, 250.0);
        let h = 16.0;
        let x = 8.0;
        let y = 6.0;
        push_panel_box(
            out,
            [x, y, w, h],
            [0.10, 0.07, 0.05, 0.84],
            [0.95, 0.72, 0.36, 0.85],
            0.9,
            0.20,
            true,
        );
        atlas.push_plain_text(
            out,
            &label,
            x + 8.0,
            y + 3.2,
            font_size,
            viewport_scale,
            [1.0, 0.96, 0.86, 1.0],
            true,
        );
    }

    // 2. Top-right inventory counter pill (`ItemList.csv.gz`)
    if !view.inventory.is_empty() {
        let inv_label = format!("所持品: {} [I]", view.inventory.len());
        let font_size = 8.0;
        let tw = atlas.measure_plain_width(&inv_label, font_size, viewport_scale);
        let w = (tw + 14.0).clamp(66.0, 140.0);
        let h = 15.0;
        let x = VIRTUAL_WIDTH - w - 8.0;
        let y = 6.0;
        push_panel_box(
            out,
            [x, y, w, h],
            [0.05, 0.12, 0.10, 0.86],
            [0.52, 0.86, 0.68, 0.84],
            0.9,
            0.20,
            true,
        );
        atlas.push_plain_text(
            out,
            &inv_label,
            x + 7.0,
            y + 3.0,
            font_size,
            viewport_scale,
            [0.86, 1.0, 0.92, 1.0],
            true,
        );
    }

    // 3. Town map location pins (`OP 1100`/`1102`)
    if view.map_overlay_active && !view.map_pins.is_empty() {
        for pin in view.map_pins {
            let px = (pin.x as f32).clamp(10.0, VIRTUAL_WIDTH - 90.0);
            let py = (pin.y as f32).clamp(24.0, VIRTUAL_HEIGHT - 44.0);
            let fit_name = atlas.truncate_plain_text(pin.name, 96.0, 7.8, viewport_scale);
            let tw = atlas.measure_plain_width(&fit_name, 7.8, viewport_scale);
            let w = (tw + 14.0).clamp(44.0, 110.0);
            let h = 14.5;
            push_panel_box(
                out,
                [px, py, w, h],
                [0.14, 0.06, 0.08, 0.88],
                [1.0, 0.56, 0.34, 0.94],
                0.9,
                0.20,
                false,
            );
            atlas.push_plain_text(
                out,
                &fit_name,
                px + 7.0,
                py + 2.8,
                7.8,
                viewport_scale,
                [1.0, 0.96, 0.90, 1.0],
                true,
            );
        }
        if !view.map_event_labels.is_empty() {
            let ev_raw = format!("イベント: {}", view.map_event_labels.join(" / "));
            let ev_text =
                atlas.truncate_plain_text(&ev_raw, VIRTUAL_WIDTH - 24.0, 8.2, viewport_scale);
            atlas.push_plain_text(
                out,
                &ev_text,
                12.0,
                VIRTUAL_HEIGHT - 22.0,
                8.2,
                viewport_scale,
                [1.0, 0.92, 0.62, 0.96],
                true,
            );
        }
    }

    // 4. Expanded Inventory drawer overlay (`ItemList.csv.gz`)
    if view.inventory_open {
        let panel = [36.0, 28.0, VIRTUAL_WIDTH - 72.0, 152.0];
        push_panel_box(
            out,
            panel,
            [0.04, 0.08, 0.09, 0.93],
            [0.52, 0.86, 0.68, 0.92],
            1.0,
            0.34,
            true,
        );
        atlas.push_plain_text(
            out,
            &format!(
                "所持アイテム一覧 ({})  —  I / Esc: 閉じる",
                view.inventory.len()
            ),
            panel[0] + 10.0,
            panel[1] + 6.0,
            8.8,
            viewport_scale,
            [0.72, 0.98, 0.84, 1.0],
            true,
        );
        if view.inventory.is_empty() {
            atlas.push_plain_text(
                out,
                "(アイテムはまだ所持していません)",
                panel[0] + 14.0,
                panel[1] + 32.0,
                9.0,
                viewport_scale,
                [0.72, 0.78, 0.82, 0.85],
                true,
            );
        } else {
            let mut y = panel[1] + 24.0;
            for item in view.inventory.iter().take(4) {
                push_panel_box(
                    out,
                    [panel[0] + 8.0, y, panel[2] - 22.0, 28.0],
                    [0.08, 0.14, 0.16, 0.88],
                    [0.36, 0.64, 0.54, 0.52],
                    0.6,
                    0.0,
                    false,
                );
                let name_fit =
                    atlas.truncate_plain_text(item.name, panel[2] - 34.0, 8.6, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &name_fit,
                    panel[0] + 14.0,
                    y + 3.0,
                    8.6,
                    viewport_scale,
                    [1.0, 0.96, 0.76, 1.0],
                    true,
                );
                let desc_clean = item.description.replace('＿', " ");
                let desc_fit =
                    atlas.truncate_plain_text(&desc_clean, panel[2] - 34.0, 7.6, viewport_scale);
                atlas.push_plain_text(
                    out,
                    &desc_fit,
                    panel[0] + 14.0,
                    y + 14.5,
                    7.6,
                    viewport_scale,
                    [0.88, 0.94, 0.96, 0.92],
                    false,
                );
                y += 31.0;
            }
            if view.inventory.len() > 4 {
                let track_h = 121.0;
                let tx = panel[0] + panel[2] - 9.0;
                let ty = panel[1] + 24.0;
                out.push(QuadCommand::solid_hud(
                    [tx, ty, 3.5, track_h],
                    [0.10, 0.18, 0.20, 0.85],
                ));
                let thumb_h = (track_h * (4.0 / view.inventory.len() as f32)).max(14.0);
                out.push(QuadCommand::solid_hud(
                    [tx, ty, 3.5, thumb_h],
                    [0.52, 0.88, 0.70, 0.90],
                ));
            }
        }
    }
}

/// Emits Oreimo's `OP 1600` (Clue/Chat log) and `OP 1700` (Email/BBS article) popup overlay.
pub fn push_oreimo_document_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &OreimoDocumentView<'_>,
    viewport_scale: f32,
    blink_phase: f32,
) {
    // Translucent backdrop
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.02, 0.05, 0.56],
    ));

    let card = [26.0, 22.0, VIRTUAL_WIDTH - 52.0, 162.0];
    let (border_col, header_bg, title_col, default_header) = if view.is_mail_bbs {
        (
            [0.52, 0.84, 1.0, 0.95],
            [0.08, 0.16, 0.28, 0.96],
            [0.82, 0.96, 1.0, 1.0],
            "MAIL / BBS",
        )
    } else {
        (
            [1.0, 0.56, 0.78, 0.94],
            [0.20, 0.08, 0.18, 0.96],
            [1.0, 0.88, 0.94, 1.0],
            "O.R.E. MEMO / CHAT",
        )
    };

    push_panel_box(
        out,
        card,
        [0.05, 0.06, 0.11, 0.94],
        border_col,
        1.2,
        0.36,
        true,
    );
    out.push(QuadCommand::solid_hud(
        [card[0], card[1], card[2], 22.0],
        header_bg,
    ));

    let header_title = view.title.unwrap_or(default_header);
    let fitted_header =
        atlas.truncate_plain_text(header_title, card[2] - 20.0, 9.4, viewport_scale);
    atlas.push_plain_text(
        out,
        &fitted_header,
        card[0] + 10.0,
        card[1] + 5.5,
        9.4,
        viewport_scale,
        title_col,
        true,
    );

    let mut body_y = card[1] + 28.0;
    if view.is_mail_bbs && (view.author.is_some() || view.date.is_some()) {
        let meta = format!(
            "From: {}   Date: {}",
            view.author.unwrap_or("—"),
            view.date.unwrap_or("—")
        );
        let fitted_meta = atlas.truncate_plain_text(&meta, card[2] - 20.0, 7.8, viewport_scale);
        atlas.push_plain_text(
            out,
            &fitted_meta,
            card[0] + 10.0,
            body_y,
            7.8,
            viewport_scale,
            [0.74, 0.84, 0.94, 0.92],
            false,
        );
        body_y += 14.0;
        out.push(QuadCommand::solid_hud(
            [card[0] + 8.0, body_y - 2.0, card[2] - 16.0, 1.0],
            [border_col[0], border_col[1], border_col[2], 0.4],
        ));
    }

    // Show the most recent lines that fit cleanly inside the popup card
    let max_body_y = card[1] + card[3] - 20.0;
    let max_w = card[2] - 26.0;
    let skip_old = view.lines.len().saturating_sub(6);
    for raw_line in &view.lines[skip_old..] {
        if body_y >= max_body_y {
            break;
        }
        let parsed = DialogueLine::parse(raw_line);
        let used_h = atlas.push_dialogue_line(
            out,
            &parsed,
            card[0] + 11.0,
            body_y,
            max_w,
            9.2,
            viewport_scale,
            [0.96, 0.97, 1.0, 0.98],
            None,
        );
        body_y += used_h.max(13.0) + 3.0;
    }

    if view.lines.len() > 6 {
        let track_x = card[0] + card[2] - 8.0;
        let track_y = card[1] + 26.0;
        let track_h = card[3] - 46.0;
        out.push(QuadCommand::solid_hud(
            [track_x, track_y, 3.0, track_h],
            [0.12, 0.16, 0.24, 0.82],
        ));
        let thumb_h = (track_h * (6.0 / view.lines.len() as f32)).clamp(14.0, track_h);
        out.push(QuadCommand::solid_hud(
            [track_x, track_y + (track_h - thumb_h), 3.0, thumb_h],
            [border_col[0], border_col[1], border_col[2], 0.88],
        ));
    }

    let pulse = 0.45 + 0.55 * (blink_phase * 5.0).sin().abs();
    atlas.push_plain_text(
        out,
        "▼ Continue",
        card[0] + card[2] - 62.0,
        card[1] + card[3] - 15.0,
        8.0,
        viewport_scale,
        [border_col[0], border_col[1], border_col[2], pulse],
        true,
    );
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

/// Emits a slim touch-friendly HUD bar across the top edge of the virtual `480×272` canvas
/// (Menu, Auto, Skip-Read, Backlog, Q.Save, Q.Load, Hide UI, and optional Disc Switch), returning
/// interactive virtual `480×272` hit-test rectangles.
pub fn push_mobile_touch_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &MobileTouchHudView<'_>,
    viewport_scale: f32,
) -> Vec<TouchHudHitRect> {
    push_mobile_touch_hud_ui_with_inset(out, atlas, view, viewport_scale, 0.0)
}

/// Emits the slim touch-friendly HUD bar with an explicit top safe-area inset in physical pixels.
pub fn push_mobile_touch_hud_ui_with_inset(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &MobileTouchHudView<'_>,
    viewport_scale: f32,
    top_inset_px: f32,
) -> Vec<TouchHudHitRect> {
    let mut items: Vec<(TouchHudButton, String, bool)> = vec![
        (TouchHudButton::Menu, "MENU".into(), false),
        (TouchHudButton::Auto, "AUTO".into(), view.auto_mode),
        (TouchHudButton::SkipRead, "SKIP".into(), view.skip_read_mode),
        (TouchHudButton::Backlog, "LOG".into(), view.backlog_open),
        (TouchHudButton::QuickSave, "Q.SAVE".into(), false),
        (TouchHudButton::QuickLoad, "Q.LOAD".into(), false),
        (TouchHudButton::HideUi, "HIDE".into(), false),
    ];
    if view.can_switch_disc {
        let label = view
            .disc_label
            .map(|d| format!("DISC({d})"))
            .unwrap_or_else(|| "DISC".into());
        items.push((TouchHudButton::SwitchDisc, label, false));
    }

    let bar_h = 17.5;
    let gap = 3.5;
    let pad_x = 5.0;
    let font_size = 7.0;

    let widths: Vec<f32> = items
        .iter()
        .map(|(_, lbl, _)| {
            (atlas.measure_plain_width(lbl, font_size, viewport_scale) + 12.0).max(34.0)
        })
        .collect();
    let total_w: f32 = widths.iter().sum::<f32>() + (items.len().saturating_sub(1) as f32) * gap;
    let mut x = (VIRTUAL_WIDTH - pad_x - total_w).max(4.0);
    let safe_y = (top_inset_px.max(0.0) / viewport_scale.max(0.5)).clamp(0.0, 28.0);
    let y = 4.0 + safe_y;

    let mut hits = Vec::with_capacity(items.len());
    for ((btn, label, active), w) in items.into_iter().zip(widths) {
        let rect = [x, y, w, bar_h];
        hits.push(TouchHudHitRect { button: btn, rect });
        let (bg, border, text_col) = if active {
            (
                [0.14, 0.34, 0.48, 0.92],
                [0.50, 0.92, 1.0, 0.98],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.05, 0.08, 0.14, 0.80],
                [0.52, 0.64, 0.80, 0.72],
                [0.90, 0.94, 1.0, 0.96],
            )
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.18, active);
        if active {
            out.push(QuadCommand::solid_hud(
                [x + 3.0, y + bar_h - 1.6, w - 6.0, 1.2],
                [0.52, 0.94, 1.0, 1.0],
            ));
        }
        let tw = atlas.measure_plain_width(&label, font_size, viewport_scale);
        atlas.push_plain_text(
            out,
            &label,
            x + (w - tw) * 0.5,
            y + 4.8,
            font_size,
            viewport_scale,
            text_col,
            false,
        );
        x += w + gap;
    }
    hits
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
    pub show_dialogue_guides: bool,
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

    // 1. Green: virtual 480×272 safe-area border, title-safe margin, and dialogue guides.
    push_border_frame(out, [1.0, 1.0, 478.0, 270.0], 0.75, GREEN);
    push_border_frame(out, [12.0, 12.0, 456.0, 248.0], 0.5, GREEN_INNER);
    if view.show_dialogue_guides {
        push_border_frame(out, [12.0, 188.0, 456.0, 76.0], 0.65, GREEN);
        push_border_frame(out, [16.0, 170.0, 130.0, 16.0], 0.55, GREEN);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compositor::TextureRef;
    use crate::text::JapaneseFont;

    #[test]
    fn inspector_keeps_recent_rows_in_hud_bounds_at_multiple_scales() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let trace = vec!["分岐".repeat(100); 20];
        let view = DebugInspectorView {
            disc_id: "TEST-00001",
            generation: "Gen2_0",
            script_stem: &"長い名前".repeat(30),
            pc: 120,
            fps: 60.0,
            frame_ms: 16.7,
            warnings: 1,
            errors: 2,
            trace: &trace,
            layers: &["BG 01  CG 04".into(), "CutIn 03  Portrait 1".into()],
            actors: &["Live2D #1 (10,20) 3 meshes 2 textures lip 0.5".into()],
            audio: &["BGM A".into(), "SE B".into(), "Voice C".into()],
            diagnostics: &[
                DebugDiagnosticView {
                    is_error: false,
                    message: &trace[0],
                },
                DebugDiagnosticView {
                    is_error: true,
                    message: "missing asset",
                },
            ],
        };
        for scale in [0.75, 1.0, 2.0, 3.5] {
            let mut quads = Vec::new();
            push_debug_inspector_ui(&mut quads, &mut atlas, &view, scale);
            assert!(quads
                .iter()
                .any(|q| matches!(q.texture, TextureRef::SolidWhite)));
            for q in &quads {
                let [x, y, w, h] = q.rect;
                assert!(!q.apply_camera && w > 0.0 && h > 0.0);
                assert!(x >= 6.0 && x + w <= 474.0 && y >= 24.0 && y + h <= 164.0);
                assert!(q
                    .uv
                    .into_iter()
                    .chain(q.color)
                    .all(|v| (0.0..=1.0).contains(&v)));
                assert!(q.uv[0] < q.uv[2] && q.uv[1] < q.uv[3]);
            }
            let glyphs = quads
                .iter()
                .filter(|q| matches!(q.texture, TextureRef::GlyphAtlas));
            let trace_rows = glyphs
                .clone()
                .filter(|q| q.rect[0] == 12.0 && q.rect[1] > 50.0);
            assert_eq!(trace_rows.count(), 12);
            for message_color in [[1.0, 0.76, 0.31, 1.0], [1.0, 0.48, 0.46, 1.0]] {
                assert!(glyphs
                    .clone()
                    .any(|q| q.rect[0] >= 264.0 && q.rect[1] > 130.0 && q.color == message_color));
            }
        }
    }

    #[test]
    fn inspector_truncates_by_glyph_width_and_handles_empty_state() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        assert_eq!(inspector_text(&atlas, "日本語テスト", 24.0, 2.0), "日本…");
        assert_eq!(inspector_text(&atlas, "abc", 14.0, 2.0), "abc");
        let mut quads = Vec::new();
        push_debug_inspector_ui(&mut quads, &mut atlas, &DebugInspectorView::default(), 2.0);
        assert!(quads
            .iter()
            .any(|q| matches!(q.texture, TextureRef::GlyphAtlas)));
    }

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
                text_left_inset: 0.0,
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

        // Verify Milestone 6 overlays (Toradora OP 803 topic menu, Toradora HUD, Oreimo OP 1600/1700, OIS hit, mobile touch HUD)
        let mp_hits = push_mp_topic_menu_ui(
            &mut quads,
            &mut atlas,
            &MpTopicMenuView {
                emotion_label: "喜①",
                topics: &[
                    MpTopicItemView {
                        index: 0,
                        title: "見つめる",
                        selected: true,
                    },
                    MpTopicItemView {
                        index: 1,
                        title: "大河のこと",
                        selected: false,
                    },
                ],
                expanded_topic_title: None,
                options: &[],
            },
            2.0,
        );
        assert_eq!(mp_hits.len(), 2);

        push_toradora_hud_ui(
            &mut quads,
            &mut atlas,
            &ToradoraHudView {
                calendar_date: Some((1, 12, 30)),
                location_name: Some("２年Ｃ組教室"),
                inventory: &[InventoryItemView {
                    name: "木刀",
                    description: "手乗りタイガーの愛用品",
                }],
                inventory_open: true,
                map_overlay_active: true,
                map_pins: &[TownMapPinView {
                    name: "駅前",
                    x: 144,
                    y: 82,
                }],
                map_event_labels: &["さくら"],
            },
            2.0,
        );

        let doc_lines = vec!["ＤＶＤの持ち主は桐乃".to_string()];
        push_oreimo_document_ui(
            &mut quads,
            &mut atlas,
            &OreimoDocumentView {
                is_mail_bbs: true,
                title: Some("タイトル"),
                author: Some("桐乃"),
                date: Some("2010年7月20日"),
                lines: &doc_lines,
            },
            2.0,
            0.5,
        );

        push_ois_hit_indicator_ui(&mut quads, &mut atlas, "hit00.txt (Zone 0)", 1.0, 2.0);

        let hud_hits = push_mobile_touch_hud_ui(
            &mut quads,
            &mut atlas,
            &MobileTouchHudView {
                auto_mode: true,
                skip_read_mode: false,
                backlog_open: false,
                disc_label: Some("D1"),
                can_switch_disc: true,
            },
            2.0,
        );
        assert_eq!(hud_hits.len(), 8);
        assert_eq!(hud_hits[0].button, TouchHudButton::Menu);
        assert_eq!(hud_hits[1].button, TouchHudButton::Auto);
        assert_eq!(hud_hits[7].button, TouchHudButton::SwitchDisc);
    }

    #[test]
    fn dialogue_status_badges_sit_above_box_and_never_overlap_text() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let line = DialogueLine::parse("長い台詞をテストするためのテキスト行です。");
        let mut quads = Vec::new();
        push_dialogue_box_ui(
            &mut quads,
            &mut atlas,
            &DialogueBoxView {
                speaker: Some("非常に長いキャラクター名のテスト用スピーカーネームプレート"),
                line: &line,
                revealed_chars: 100,
                typewriter_complete: true,
                is_notice: false,
                already_read: true,
                window_alpha: 1.0,
                auto_mode: true,
                skip_read_mode: true,
                voice_mouth_open: 0.8,
                text_left_inset: 64.0,
            },
            2.0,
            0.3,
        );

        let glyph_ys: Vec<f32> = quads
            .iter()
            .filter(|q| matches!(q.texture, TextureRef::GlyphAtlas))
            .map(|q| q.rect[1])
            .collect();
        // Badges & speaker nameplate live strictly above box_y (188.0), while body text starts >= 198.0
        let any_in_danger_zone = quads.iter().any(|q| {
            matches!(q.texture, TextureRef::GlyphAtlas) && q.rect[1] >= 186.5 && q.rect[1] < 197.0
        });
        assert!(
            !any_in_danger_zone,
            "glyph collided between box top and line 1"
        );
        assert!(
            glyph_ys.iter().any(|&y| y < 186.0),
            "expected badges/nameplate above box_y"
        );
        // With text_left_inset = 64.0, dialogue text must start past box_x + 12 + 64 = 88.0
        let body_glyphs: Vec<&QuadCommand> = quads
            .iter()
            .filter(|q| {
                matches!(q.texture, TextureRef::GlyphAtlas)
                    && q.rect[1] >= 197.0
                    && q.rect[0] < 440.0
            })
            .collect();
        assert!(!body_glyphs.is_empty());
        assert!(body_glyphs.iter().all(|q| q.rect[0] >= 86.0));
    }

    #[test]
    fn interactive_backlog_returns_hit_rects_only_for_voiced_rows() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let l1 = DialogueLine::parse("台詞1");
        let l2 = DialogueLine::parse("台詞2");
        let l3 = DialogueLine::parse("台詞3");
        let mut quads = Vec::new();
        let hits = push_backlog_overlay_interactive(
            &mut quads,
            &mut atlas,
            &[
                BacklogEntryView {
                    entry_index: 10,
                    speaker: Some("A"),
                    line: &l1,
                    voiced: true,
                    is_playing: false,
                },
                BacklogEntryView {
                    entry_index: 11,
                    speaker: None,
                    line: &l2,
                    voiced: false,
                    is_playing: false,
                },
                BacklogEntryView {
                    entry_index: 12,
                    speaker: Some("B"),
                    line: &l3,
                    voiced: true,
                    is_playing: true,
                },
            ],
            0,
            2.0,
            true,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].index, 10);
        assert_eq!(hits[1].index, 12);
        assert!(hits[0].contains(hits[0].rect[0] + 10.0, hits[0].rect[1] + 10.0));
    }

    #[test]
    fn banner_ui_at_positions_left_aligned_below_touch_hud() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut centered = Vec::new();
        push_banner_ui(&mut centered, &mut atlas, "Chapter 1", 1.0, 2.0);
        let c_glyph = centered
            .iter()
            .find(|q| matches!(q.texture, TextureRef::GlyphAtlas))
            .unwrap();
        assert!(c_glyph.rect[0] > 100.0);
        assert!((c_glyph.rect[1] - 8.5).abs() < 1.5);

        let mut offset = Vec::new();
        push_banner_ui_at(
            &mut offset,
            &mut atlas,
            "Chapter 1",
            1.0,
            Some(8.0),
            25.0,
            2.0,
        );
        let o_glyph = offset
            .iter()
            .find(|q| matches!(q.texture, TextureRef::GlyphAtlas))
            .unwrap();
        assert!(o_glyph.rect[0] >= 8.0 && o_glyph.rect[0] < 80.0);
        assert!((o_glyph.rect[1] - 28.5).abs() < 1.5);
    }

    #[test]
    fn visual_debug_bounds_emits_color_coded_wireframes_clamped_to_canvas() {
        use crate::frame_qa::{VisualQaFlag, VisualQaKind, VisualQaSeverity};

        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let actors = vec![
            VisualDebugBox {
                label: "L2D#0".into(),
                rect: [120.0, 40.0, 140.0, 180.0],
            },
            // Intentionally extends outside 480×272 to verify clamping keeps quads on-canvas.
            VisualDebugBox {
                label: "P#1".into(),
                rect: [420.0, -10.0, 90.0, 120.0],
            },
        ];
        let ui_hits = vec![UiHitRect {
            index: 2,
            rect: [82.0, 70.0, 316.0, 25.0],
        }];
        let touch_hits = vec![TouchHudHitRect {
            button: TouchHudButton::Auto,
            rect: [60.0, 4.0, 44.0, 16.0],
        }];
        let qa_flags = vec![VisualQaFlag {
            kind: VisualQaKind::HitRectOutOfBounds,
            severity: VisualQaSeverity::Error,
            code: "hit_oob".into(),
            message: "out of bounds".into(),
            rect: Some([440.0, 110.0, 60.0, 24.0]),
            metric: Some(20.0),
        }];

        let mut with_guides = Vec::new();
        push_visual_debug_bounds_ui(
            &mut with_guides,
            &mut atlas,
            &VisualDebugBoundsView {
                ui_hit_rects: &ui_hits,
                touch_hud_hits: &touch_hits,
                actor_bounds: &actors,
                qa_flags: &qa_flags,
                show_dialogue_guides: true,
            },
            2.0,
        );

        let mut without_guides = Vec::new();
        push_visual_debug_bounds_ui(
            &mut without_guides,
            &mut atlas,
            &VisualDebugBoundsView {
                ui_hit_rects: &[],
                touch_hud_hits: &[],
                actor_bounds: &[],
                qa_flags: &[],
                show_dialogue_guides: false,
            },
            1.0,
        );

        // Minimal safe-area + legend only (2 border frames = 8 quads + legend tag).
        assert!(with_guides.len() > without_guides.len() + 20);
        // Dialogue guides add 8 border quads (box + nameplate).
        let mut guides_only = Vec::new();
        push_visual_debug_bounds_ui(
            &mut guides_only,
            &mut atlas,
            &VisualDebugBoundsView {
                ui_hit_rects: &[],
                touch_hud_hits: &[],
                actor_bounds: &[],
                qa_flags: &[],
                show_dialogue_guides: true,
            },
            1.0,
        );
        assert_eq!(guides_only.len(), without_guides.len() + 8);

        let has_color = |quads: &[QuadCommand], target: [f32; 4]| {
            quads.iter().any(|q| {
                (0..4).all(|i| (q.color[i] - target[i]).abs() < 0.01)
                    && matches!(q.texture, TextureRef::SolidWhite)
            })
        };
        assert!(has_color(&with_guides, [0.25, 0.92, 0.45, 0.85]));
        assert!(has_color(&with_guides, [1.0, 0.72, 0.18, 0.92]));
        assert!(has_color(&with_guides, [0.18, 0.88, 1.0, 0.92]));
        assert!(has_color(&with_guides, [1.0, 0.22, 0.24, 0.98]));
        assert!(has_color(&with_guides, [1.0, 0.22, 0.24, 0.16]));
        assert!(!has_color(&without_guides, [1.0, 0.22, 0.24, 0.98]));
        assert!(with_guides
            .iter()
            .any(|q| matches!(q.texture, TextureRef::GlyphAtlas)));

        for q in with_guides.iter().chain(without_guides.iter()) {
            let [x, y, w, h] = q.rect;
            assert!(!q.apply_camera);
            assert!(x.is_finite() && y.is_finite() && w.is_finite() && h.is_finite());
            assert!(w > 0.0 && h > 0.0);
            assert!(
                x >= -0.01
                    && y >= -0.01
                    && x + w <= VIRTUAL_WIDTH + 0.01
                    && y + h <= VIRTUAL_HEIGHT + 0.01,
                "debug quad escaped 480×272: {:?}",
                q.rect
            );
            assert!(q
                .uv
                .into_iter()
                .chain(q.color)
                .all(|v| (0.0..=1.0).contains(&v)));
            assert!(q.uv[0] < q.uv[2] && q.uv[1] < q.uv[3]);
        }
    }
}
