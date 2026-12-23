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
    out.push(QuadCommand::solid_hud(
        [
            header_x - 1.0,
            header_y - 1.0,
            header_w + 2.0,
            header_h + 2.0,
        ],
        [0.96, 0.68, 0.34, 0.92],
    ));
    out.push(QuadCommand::solid_hud(
        [header_x, header_y, header_w, header_h],
        [0.14, 0.08, 0.05, 0.90],
    ));
    let title_str = if let Some(topic) = view.expanded_topic_title {
        format!("話題: {topic}  [感情: {}]", view.emotion_label)
    } else {
        format!("会話トピック選択  [感情: {}]", view.emotion_label)
    };
    atlas.push_plain_text(
        out,
        &title_str,
        header_x + 8.0,
        header_y + 4.0,
        8.6,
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
            out.push(QuadCommand::solid_hud(
                [start_x - 1.0, y - 1.0, btn_w + 2.0, btn_h + 2.0],
                border,
            ));
            out.push(QuadCommand::solid_hud(rect, bg));
            let label = format!("{}. {}", row + 1, opt.label);
            atlas.push_plain_text(
                out,
                &label,
                start_x + 9.0,
                y + 6.5,
                9.2,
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
            out.push(QuadCommand::solid_hud(
                [start_x - 1.0, y - 1.0, btn_w + 2.0, btn_h + 2.0],
                border,
            ));
            out.push(QuadCommand::solid_hud(rect, bg));
            let label = format!("{}. {}", row + 1, topic.title);
            atlas.push_plain_text(
                out,
                &label,
                start_x + 9.0,
                y + (btn_h - 9.0) * 0.45,
                9.2,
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
        let label = parts.join("  |  ");
        let font_size = 8.4;
        let tw = atlas.measure_plain_width(&label, font_size, viewport_scale);
        let w = (tw + 16.0).clamp(64.0, 250.0);
        let h = 16.0;
        let x = 8.0;
        let y = 6.0;
        out.push(QuadCommand::solid_hud(
            [x - 1.0, y - 1.0, w + 2.0, h + 2.0],
            [0.95, 0.72, 0.36, 0.85],
        ));
        out.push(QuadCommand::solid_hud(
            [x, y, w, h],
            [0.10, 0.07, 0.05, 0.84],
        ));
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
        out.push(QuadCommand::solid_hud(
            [x - 1.0, y - 1.0, w + 2.0, h + 2.0],
            [0.52, 0.86, 0.68, 0.84],
        ));
        out.push(QuadCommand::solid_hud(
            [x, y, w, h],
            [0.05, 0.12, 0.10, 0.86],
        ));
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
            let tw = atlas.measure_plain_width(pin.name, 7.8, viewport_scale);
            let w = (tw + 14.0).clamp(44.0, 110.0);
            let h = 14.5;
            out.push(QuadCommand::solid_hud(
                [px - 1.0, py - 1.0, w + 2.0, h + 2.0],
                [1.0, 0.56, 0.34, 0.94],
            ));
            out.push(QuadCommand::solid_hud(
                [px, py, w, h],
                [0.14, 0.06, 0.08, 0.88],
            ));
            atlas.push_plain_text(
                out,
                pin.name,
                px + 7.0,
                py + 2.8,
                7.8,
                viewport_scale,
                [1.0, 0.96, 0.90, 1.0],
                true,
            );
        }
        if !view.map_event_labels.is_empty() {
            let ev_text = format!("イベント: {}", view.map_event_labels.join(" / "));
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
        out.push(QuadCommand::solid_hud(
            [
                panel[0] - 1.0,
                panel[1] - 1.0,
                panel[2] + 2.0,
                panel[3] + 2.0,
            ],
            [0.52, 0.86, 0.68, 0.92],
        ));
        out.push(QuadCommand::solid_hud(panel, [0.04, 0.08, 0.09, 0.93]));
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
                out.push(QuadCommand::solid_hud(
                    [panel[0] + 8.0, y, panel[2] - 16.0, 28.0],
                    [0.08, 0.14, 0.16, 0.88],
                ));
                atlas.push_plain_text(
                    out,
                    item.name,
                    panel[0] + 14.0,
                    y + 3.0,
                    8.6,
                    viewport_scale,
                    [1.0, 0.96, 0.76, 1.0],
                    true,
                );
                let desc_clean = item.description.replace('＿', " ");
                let desc_trunc: String = desc_clean.chars().take(46).collect();
                atlas.push_plain_text(
                    out,
                    &desc_trunc,
                    panel[0] + 14.0,
                    y + 14.5,
                    7.6,
                    viewport_scale,
                    [0.88, 0.94, 0.96, 0.92],
                    false,
                );
                y += 31.0;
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

    out.push(QuadCommand::solid_hud(
        [card[0] - 1.5, card[1] - 1.5, card[2] + 3.0, card[3] + 3.0],
        border_col,
    ));
    out.push(QuadCommand::solid_hud(card, [0.05, 0.06, 0.11, 0.94]));
    out.push(QuadCommand::solid_hud(
        [card[0], card[1], card[2], 22.0],
        header_bg,
    ));

    let header_title = view.title.unwrap_or(default_header);
    atlas.push_plain_text(
        out,
        header_title,
        card[0] + 10.0,
        card[1] + 5.5,
        9.6,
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
        atlas.push_plain_text(
            out,
            &meta,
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
    let max_w = card[2] - 22.0;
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
    out.push(QuadCommand::solid_hud(
        [x - 1.0, y - 1.0, w + 2.0, 16.0],
        [1.0, 0.52, 0.80, 0.85 * a],
    ));
    out.push(QuadCommand::solid_hud(
        [x, y, w, 14.0],
        [0.16, 0.06, 0.16, 0.86 * a],
    ));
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
/// (Auto, Skip-Read, Backlog, Q.Save, Q.Load, Hide UI, and optional Disc Switch), returning
/// interactive virtual `480×272` hit-test rectangles.
pub fn push_mobile_touch_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &MobileTouchHudView<'_>,
    viewport_scale: f32,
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

    let bar_h = 16.0;
    let gap = 3.0;
    let pad_x = 4.0;
    let font_size = 7.0;

    // Right-aligned compact pills so they don't collide with Toradora's top-left location badge
    let widths: Vec<f32> = items
        .iter()
        .map(|(_, lbl, _)| {
            (atlas.measure_plain_width(lbl, font_size, viewport_scale) + 10.0).max(32.0)
        })
        .collect();
    let total_w: f32 = widths.iter().sum::<f32>() + (items.len().saturating_sub(1) as f32) * gap;
    let mut x = (VIRTUAL_WIDTH - pad_x - total_w).max(4.0);
    let y = 4.0;

    let mut hits = Vec::with_capacity(items.len());
    for ((btn, label, active), w) in items.into_iter().zip(widths) {
        let rect = [x, y, w, bar_h];
        hits.push(TouchHudHitRect { button: btn, rect });
        let (bg, border, text_col) = if active {
            (
                [0.14, 0.34, 0.46, 0.90],
                [0.48, 0.90, 1.0, 0.95],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.05, 0.08, 0.14, 0.78],
                [0.52, 0.62, 0.78, 0.68],
                [0.88, 0.92, 0.98, 0.95],
            )
        };
        out.push(QuadCommand::solid_hud(
            [x - 0.5, y - 0.5, w + 1.0, bar_h + 1.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        let tw = atlas.measure_plain_width(&label, font_size, viewport_scale);
        atlas.push_plain_text(
            out,
            &label,
            x + (w - tw) * 0.5,
            y + 4.0,
            font_size,
            viewport_scale,
            text_col,
            false,
        );
        x += w + gap;
    }
    hits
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
}
