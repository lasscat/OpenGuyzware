use ogw_script::DialogueLine;

use super::{push_panel_box, UiHitRect};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, TextRenderOptions};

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

/// Single interactive event pin / destination entry in a Gen 1.1 town-map hub.
#[derive(Debug, Clone, Copy)]
pub struct ToradoraMapEventView<'a> {
    pub index: usize,
    pub zone: &'a str,
    pub label: &'a str,
    /// PSP 480×272 Y-up coordinate from the hub CSV.
    pub x: i32,
    pub y: i32,
    pub in_current_zone: bool,
    pub is_jump: bool,
    pub selected: bool,
}

/// Interactive Gen 1.1 town-map overlay presentation rendered over the zone's `MAP*_*B`/`*F` artwork.
#[derive(Debug, Clone, Copy)]
pub struct ToradoraMapSelectView<'a> {
    pub current_zone: &'a str,
    /// When `Some`, displays a focused in-map trigger/cutscene prompt instead of the free-roam picker.
    pub trigger_scene_title: Option<&'a str>,
    pub trigger_scene_actors: &'a str,
    pub events: &'a [ToradoraMapEventView<'a>],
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

fn rects_overlap_padded(a: [f32; 4], b: [f32; 4], pad: f32) -> bool {
    let ax0 = a[0] - pad;
    let ay0 = a[1] - pad;
    let ax1 = a[0] + a[2] + pad;
    let ay1 = a[1] + a[3] + pad;
    let bx0 = b[0];
    let by0 = b[1];
    let bx1 = b[0] + b[2];
    let by1 = b[1] + b[3];
    ax0 < bx1 && ax1 > bx0 && ay0 < by1 && ay1 > by0
}

#[allow(clippy::too_many_arguments)]
fn push_toradora_map_pin(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rect: [f32; 4],
    label: &str,
    font_size: f32,
    viewport_scale: f32,
    fill: [f32; 4],
    border: [f32; 4],
    icon_bg: [f32; 4],
    icon_fg: [f32; 4],
    text_col: [f32; 4],
    shadow_alpha: f32,
) {
    let [px, py, _pin_w, pin_h] = rect;
    push_panel_box(out, rect, fill, border, 0.9, shadow_alpha, true);

    // Subtle pointer stem anchoring the badge to the street coordinate.
    let stem_x = px + 6.0;
    let stem_y = py + pin_h + 0.9;
    if stem_y + 3.5 <= VIRTUAL_HEIGHT {
        out.push(QuadCommand::solid_hud([stem_x, stem_y, 3.0, 3.5], border));
    }

    // `!` accent icon box.
    let icon_w = 11.0;
    let icon_h = (pin_h - 4.0).max(8.0);
    let icon_x = px + 2.0;
    let icon_y = py + 2.0;
    out.push(QuadCommand::solid_hud(
        [icon_x, icon_y, icon_w, icon_h],
        icon_bg,
    ));
    let bang_w = atlas.measure_plain_width("!", 7.8, viewport_scale);
    atlas.push_plain_text(
        out,
        "!",
        icon_x + (icon_w - bang_w) * 0.5,
        icon_y + 1.4,
        7.8,
        viewport_scale,
        icon_fg,
        false,
    );

    atlas.push_plain_text(
        out,
        label,
        icon_x + icon_w + 4.0,
        py + 3.8,
        font_size,
        viewport_scale,
        text_col,
        true,
    );
}

/// Emits an interactive Gen 1.1 Toradora town-map overlay over the zone's `MAP*_*B`/`*F` artwork.
///
/// In trigger-scene mode (`view.trigger_scene_title` is `Some`), renders a highlighted in-world
/// marker pin (when `view.events.first()` is present) and a focused bottom cutscene prompt panel.
/// In exploration mode, renders a paginated 2×3 destination selector bar at the bottom of the
/// virtual `480×272` canvas plus clickable in-world street marker pins for events in the current
/// zone whose bounds do not overlap any existing hit rectangle.
pub fn push_toradora_map_select_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ToradoraMapSelectView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    let warm_fill = [0.08, 0.06, 0.05, 0.90];
    let warm_border = [0.95, 0.72, 0.36, 0.92];
    let warm_header = [0.98, 0.80, 0.44, 0.96];
    let warm_gold = [1.0, 0.88, 0.52, 1.0];

    if let Some(title) = view.trigger_scene_title {
        // Focused in-world marker pin for the triggered event (visual only; no hit rect).
        if let Some(ev) = view.events.first() {
            let font_size = 7.4;
            let label_fit = atlas.truncate_plain_text(ev.label, 62.0, font_size, viewport_scale);
            let tw = atlas.measure_plain_width(&label_fit, font_size, viewport_scale);
            let pin_w = (2.0 + 11.0 + 4.0 + tw + 6.0).clamp(38.0, 90.0);
            let pin_h = 16.0;
            let px = (ev.x as f32).clamp(16.0, VIRTUAL_WIDTH - 96.0);
            let py = (271.0 - ev.y as f32).clamp(30.0, 178.0);
            push_toradora_map_pin(
                out,
                atlas,
                [px, py, pin_w, pin_h],
                &label_fit,
                font_size,
                viewport_scale,
                [0.24, 0.14, 0.06, 0.96],
                [1.0, 0.82, 0.34, 0.98],
                [0.98, 0.68, 0.20, 1.0],
                [0.12, 0.06, 0.02, 1.0],
                [1.0, 0.98, 0.90, 1.0],
                0.24,
            );
        }

        // Sleek bottom event prompt panel.
        let panel = [44.0, 208.0, 392.0, 52.0];
        push_panel_box(out, panel, warm_fill, warm_border, 1.0, 0.30, true);
        out.push(QuadCommand::solid_hud(
            [panel[0], panel[1], 3.0, panel[3]],
            [0.98, 0.70, 0.28, 0.95],
        ));

        let header_raw = if !view.current_zone.is_empty() {
            format!("マップイベント  |  {}", view.current_zone)
        } else if !title.is_empty() {
            title.to_string()
        } else {
            "マップイベント".to_string()
        };
        let header_fit =
            atlas.truncate_plain_text(&header_raw, panel[2] - 24.0, 8.0, viewport_scale);
        atlas.push_plain_text(
            out,
            &header_fit,
            panel[0] + 10.0,
            panel[1] + 5.0,
            8.0,
            viewport_scale,
            warm_header,
            true,
        );

        out.push(QuadCommand::solid_hud(
            [panel[0] + 10.0, panel[1] + 17.5, panel[2] - 20.0, 0.6],
            [0.95, 0.72, 0.36, 0.32],
        ));

        let detail_raw = if !view.trigger_scene_actors.is_empty() {
            format!("{title}  ({})", view.trigger_scene_actors)
        } else {
            title.to_string()
        };
        let detail_fit =
            atlas.truncate_plain_text(&detail_raw, panel[2] - 24.0, 8.8, viewport_scale);
        atlas.push_plain_text(
            out,
            &detail_fit,
            panel[0] + 10.0,
            panel[1] + 21.5,
            8.8,
            viewport_scale,
            [1.0, 0.96, 0.88, 1.0],
            true,
        );

        let prompt = "クリック / Enter で進む ▶";
        let prompt_w = atlas.measure_plain_width(prompt, 7.4, viewport_scale);
        atlas.push_plain_text(
            out,
            prompt,
            panel[0] + panel[2] - 10.0 - prompt_w,
            panel[1] + 37.0,
            7.4,
            viewport_scale,
            warm_gold,
            true,
        );

        return vec![UiHitRect {
            index: 0,
            rect: panel,
        }];
    }

    // Exploration mode: bottom destination selector bar.
    let panel = [10.0, 198.0, 460.0, 66.0];
    push_panel_box(out, panel, warm_fill, warm_border, 1.0, 0.30, true);

    let per_page = 6usize;
    let selected_pos = view.events.iter().position(|e| e.selected).unwrap_or(0);
    let page = selected_pos / per_page;
    let total_pages = view.events.len().div_ceil(per_page);

    let right_reserved = if view.events.len() > per_page {
        let page_label = format!("{}/{}", page + 1, total_pages);
        let pw = atlas.measure_plain_width(&page_label, 7.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &page_label,
            panel[0] + panel[2] - 10.0 - pw,
            201.0,
            7.2,
            viewport_scale,
            warm_gold,
            true,
        );
        pw + 12.0
    } else {
        0.0
    };

    let title_bar = "町マップ移動  [↑↓←→: 場所切替 / Enter・クリック: 決定]";
    let title_fit = atlas.truncate_plain_text(
        title_bar,
        panel[2] - 20.0 - right_reserved,
        7.2,
        viewport_scale,
    );
    atlas.push_plain_text(
        out,
        &title_fit,
        18.0,
        201.0,
        7.2,
        viewport_scale,
        warm_header,
        true,
    );

    out.push(QuadCommand::solid_hud(
        [panel[0] + 6.0, 212.5, panel[2] - 12.0, 0.6],
        [0.95, 0.72, 0.36, 0.28],
    ));

    let mut hits = Vec::new();
    if view.events.is_empty() {
        let empty = "(移動先のイベントはありません)";
        let ew = atlas.measure_plain_width(empty, 8.0, viewport_scale);
        atlas.push_plain_text(
            out,
            empty,
            panel[0] + (panel[2] - ew) * 0.5,
            232.0,
            8.0,
            viewport_scale,
            [0.82, 0.76, 0.68, 0.85],
            true,
        );
        return hits;
    }

    let start = page * per_page;
    let end = (start + per_page).min(view.events.len());
    let col_w = 144.0;
    let gap_x = 6.0;
    let x0 = 18.0;
    let row_h = 20.0;
    let gap_y = 4.0;
    let y0 = 216.0;

    for (slot, ev) in view.events[start..end].iter().enumerate() {
        let col = slot % 3;
        let row = slot / 3;
        let cx = x0 + col as f32 * (col_w + gap_x);
        let cy = y0 + row as f32 * (row_h + gap_y);
        let card_rect = [cx, cy, col_w, row_h];

        let (card_fill, card_border, text_col) = if ev.selected {
            (
                [0.30, 0.17, 0.08, 0.96],
                [1.0, 0.78, 0.34, 1.0],
                [1.0, 0.98, 0.92, 1.0],
            )
        } else if ev.is_jump {
            (
                [0.09, 0.12, 0.15, 0.86],
                [0.42, 0.70, 0.88, 0.72],
                [0.88, 0.94, 0.98, 0.94],
            )
        } else {
            (
                [0.12, 0.09, 0.08, 0.86],
                [0.64, 0.48, 0.34, 0.68],
                [0.92, 0.88, 0.82, 0.94],
            )
        };

        push_panel_box(
            out,
            card_rect,
            card_fill,
            card_border,
            0.8,
            0.0,
            ev.selected,
        );
        if ev.selected {
            out.push(QuadCommand::solid_hud(
                [cx, cy, 3.0, row_h],
                [1.0, 0.74, 0.24, 1.0],
            ));
        } else if ev.is_jump {
            out.push(QuadCommand::solid_hud(
                [cx, cy, 2.0, row_h],
                [0.42, 0.76, 0.96, 0.85],
            ));
        }

        let card_label_raw = if ev.zone.is_empty() {
            ev.label.to_string()
        } else {
            format!("[{}] {}", ev.zone, ev.label)
        };
        let card_label_fit =
            atlas.truncate_plain_text(&card_label_raw, col_w - 12.0, 7.6, viewport_scale);
        atlas.push_plain_text(
            out,
            &card_label_fit,
            cx + 6.5,
            cy + 5.6,
            7.6,
            viewport_scale,
            text_col,
            ev.selected,
        );

        hits.push(UiHitRect {
            index: ev.index,
            rect: card_rect,
        });
    }

    // In-world street marker pins for events in the current zone.
    let pin_font = 7.4;
    let pin_h = 16.0;
    let mut pins: Vec<(&ToradoraMapEventView<'_>, [f32; 4], String)> = Vec::new();
    for ev in view.events.iter().filter(|e| e.in_current_zone) {
        let label_fit = atlas.truncate_plain_text(ev.label, 82.0, pin_font, viewport_scale);
        let tw = atlas.measure_plain_width(&label_fit, pin_font, viewport_scale);
        let pin_w = (2.0 + 11.0 + 4.0 + tw + 6.0).clamp(38.0, 108.0);
        let px = (ev.x as f32).clamp(12.0, VIRTUAL_WIDTH - pin_w - 12.0);
        let py = (271.0 - ev.y as f32).clamp(28.0, 174.0);
        pins.push((ev, [px, py, pin_w, pin_h], label_fit));
    }

    // Draw unselected pins first, then selected pins so highlighted pins stay cleanly on top.
    for pass_selected in [false, true] {
        for (ev, pin_rect, label_fit) in &pins {
            if ev.selected != pass_selected {
                continue;
            }
            let (fill, border, icon_bg, icon_fg, text_col, shadow_alpha) = if ev.selected {
                (
                    [0.24, 0.14, 0.06, 0.96],
                    [1.0, 0.84, 0.34, 1.0],
                    [1.0, 0.72, 0.18, 1.0],
                    [0.12, 0.06, 0.02, 1.0],
                    [1.0, 0.98, 0.90, 1.0],
                    0.26,
                )
            } else if ev.is_jump {
                (
                    [0.06, 0.14, 0.20, 0.92],
                    [0.42, 0.80, 0.98, 0.94],
                    [0.32, 0.72, 0.94, 0.96],
                    [0.04, 0.10, 0.16, 1.0],
                    [0.88, 0.96, 1.0, 0.96],
                    0.20,
                )
            } else {
                (
                    [0.16, 0.08, 0.07, 0.90],
                    [0.94, 0.56, 0.36, 0.92],
                    [0.92, 0.48, 0.28, 0.96],
                    [1.0, 0.96, 0.90, 1.0],
                    [1.0, 0.94, 0.88, 0.95],
                    0.20,
                )
            };
            push_toradora_map_pin(
                out,
                atlas,
                *pin_rect,
                label_fit,
                pin_font,
                viewport_scale,
                fill,
                border,
                icon_bg,
                icon_fg,
                text_col,
                shadow_alpha,
            );
        }
    }

    // Register clickable pin hit rects only when disjoint (with 2px padding) from existing hits.
    // Selected pins get hit-test priority when co-located with unselected pins.
    for pass_selected in [true, false] {
        for (ev, pin_rect, _) in &pins {
            if ev.selected != pass_selected {
                continue;
            }
            if !hits
                .iter()
                .any(|existing| rects_overlap_padded(*pin_rect, existing.rect, 2.0))
            {
                hits.push(UiHitRect {
                    index: ev.index,
                    rect: *pin_rect,
                });
            }
        }
    }

    hits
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
