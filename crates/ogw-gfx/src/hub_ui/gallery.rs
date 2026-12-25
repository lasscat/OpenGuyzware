use super::{
    push_overlay_header, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E,
    HIT_ACTION_F, HIT_BACK, HIT_SUBTAB_BASE, HIT_TAB_BASE,
};
use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::vn_ui::{push_panel_box, UiHitRect};

/// Generic selectable list row for Gallery tabs (Music, Movies, Toradora Voices, Cards).
pub struct GalleryListItemView<'a> {
    pub index: usize,
    pub primary: &'a str,
    pub secondary: &'a str,
    pub unlocked: bool,
    pub selected: bool,
    pub active: bool,
}

/// CG Gallery card view model.
pub struct CgCardView<'a> {
    pub index: usize,
    pub title: &'a str,
    pub variant_count: usize,
    pub thumb_tex_key: Option<&'a str>,
    pub unlocked: bool,
    pub selected: bool,
}

/// Full-screen CG preview view model.
pub struct CgFullscreenView<'a> {
    pub title: &'a str,
    pub tex_key: Option<&'a str>,
    pub variant_index: usize,
    pub variant_count: usize,
    pub has_linked_audio: bool,
}

/// Music & Cast Commentary player deck status.
pub struct MusicDeckView<'a> {
    pub showing_commentary: bool,
    pub has_commentary: bool,
    pub now_playing_title: Option<&'a str>,
    pub now_playing_bank: Option<&'a str>,
    pub is_playing: bool,
    pub is_paused: bool,
    pub loop_enabled: bool,
    pub elapsed_secs: f64,
    pub duration_secs: f64,
}

/// Toradora MotionPortrait Clock Mode view model.
pub struct ToradoraClockView<'a> {
    pub bg_tex_key: Option<&'a str>,
    pub time_hms: &'a str,
    pub date_ymd: &'a str,
    pub character_name: &'a str,
    pub character_index: usize,
    pub character_count: usize,
    pub voice_label: Option<&'a str>,
    pub voice_rms: f32,
}

/// Emits the top tab strip & shell chrome shared across all Extras / Gallery Hub tabs.
pub fn push_gallery_header_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_gallery_header_inner(out, atlas, tabs, status_right, viewport_scale, true)
}

/// Same as [`push_gallery_header_ui`], without painting an opaque full-screen backdrop so live
/// 3D scenes rendered behind the HUD (such as the Gen 3.0 Free Photo Studio) remain unobstructed.
pub fn push_gallery_header_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_gallery_header_inner(out, atlas, tabs, status_right, viewport_scale, false)
}

fn push_gallery_header_inner(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
    draw_backdrop: bool,
) -> Vec<UiHitRect> {
    if draw_backdrop {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.03, 0.04, 0.09, 0.96],
        ));
    } else {
        // Subtle top gradient strip for readability over bright 3D stages
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 45.0],
            [0.03, 0.04, 0.09, 0.62],
        ));
    }
    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        "EXTRAS / GALLERY HUB",
        status_right,
        viewport_scale,
        &mut hits,
    );

    // Tab strip at y = 25 (compact spacing when 5+ tabs are present so all tabs fit inside 480px)
    let compact = tabs.len() >= 5;
    let font_size = if compact { 7.3 } else { 8.0 };
    let pad_x = if compact { 11.0 } else { 16.0 };
    let min_w = if compact { 56.0 } else { 66.0 };
    let gap = if compact { 4.0 } else { 5.0 };
    let mut tx = 10.0;
    let ty = 25.0;
    let th = 18.0;
    for (i, &(label, active)) in tabs.iter().enumerate() {
        let tw = (atlas.measure_plain_width(label, font_size, viewport_scale) + pad_x).max(min_w);
        let rect = [tx, ty, tw, th];
        hits.push(UiHitRect {
            index: HIT_TAB_BASE + i,
            rect,
        });
        let (bg, border, col) = if active {
            (
                [0.16, 0.30, 0.50, 0.96],
                [0.58, 0.90, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.07, 0.10, 0.17, 0.86],
                [0.38, 0.48, 0.64, 0.65],
                [0.76, 0.84, 0.94, 0.90],
            )
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, active);
        if active {
            out.push(QuadCommand::solid_hud(
                [rect[0] + 3.0, rect[1] + rect[3] - 1.8, rect[2] - 6.0, 1.4],
                [0.54, 0.92, 1.0, 1.0],
            ));
        }
        atlas.push_plain_text(
            out,
            label,
            tx + (pad_x * 0.5),
            ty + if compact { 5.0 } else { 4.5 },
            font_size,
            viewport_scale,
            col,
            true,
        );
        tx += tw + gap;
    }

    hits
}

/// Emits the CG Gallery 3×3 thumbnail grid (inside Gallery Hub) and appends hit rects.
pub fn push_cg_gallery_grid_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    cards: &[CgCardView<'_>],
    page_label: &str,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let cols = 3usize;
    let card_w = 146.0;
    let card_h = 62.0;
    let gap_x = 8.0;
    let gap_y = 6.0;
    let start_x = 13.0;
    let start_y = 49.0;

    for (slot, card) in cards.iter().take(9).enumerate() {
        let r = slot / cols;
        let c = slot % cols;
        let x = start_x + c as f32 * (card_w + gap_x);
        let y = start_y + r as f32 * (card_h + gap_y);
        let rect = [x, y, card_w, card_h];
        hits.push(UiHitRect {
            index: card.index,
            rect,
        });

        let border = if card.selected {
            [0.64, 0.94, 1.0, 1.0]
        } else if card.unlocked {
            [0.44, 0.60, 0.82, 0.78]
        } else {
            [0.28, 0.32, 0.40, 0.55]
        };
        push_panel_box(
            out,
            rect,
            [0.06, 0.09, 0.16, 0.94],
            border,
            0.9,
            0.18,
            false,
        );

        if card.unlocked {
            if let Some(tex) = card.thumb_tex_key {
                out.push(QuadCommand::textured_hud(
                    tex,
                    [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            } else {
                out.push(QuadCommand::solid_hud(
                    [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                    [0.10, 0.16, 0.28, 0.92],
                ));
                atlas.push_plain_text(
                    out,
                    &format!("CG #{:02}", card.index + 1),
                    x + 48.0,
                    y + 18.0,
                    9.0,
                    viewport_scale,
                    [0.72, 0.88, 1.0, 0.9],
                    true,
                );
            }
        } else {
            out.push(QuadCommand::solid_hud(
                [x + 2.0, y + 2.0, card_w - 4.0, card_h - 17.0],
                [0.05, 0.06, 0.10, 0.95],
            ));
            atlas.push_plain_text(
                out,
                "LOCKED",
                x + 50.0,
                y + 18.0,
                8.4,
                viewport_scale,
                [0.48, 0.52, 0.62, 0.85],
                true,
            );
        }

        // Caption strip at bottom of card
        out.push(QuadCommand::solid_hud(
            [x, y + card_h - 15.0, card_w, 15.0],
            [0.04, 0.06, 0.12, 0.92],
        ));
        let lbl = if card.unlocked { card.title } else { "???" };
        let max_w = if card.variant_count > 1 {
            card_w - 28.0
        } else {
            card_w - 10.0
        };
        let fit = atlas.truncate_plain_text(lbl, max_w, 7.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &fit,
            x + 4.0,
            y + card_h - 12.5,
            7.2,
            viewport_scale,
            [0.94, 0.96, 1.0, 0.95],
            false,
        );
        if card.variant_count > 1 {
            let vbadge = format!("x{}", card.variant_count);
            atlas.push_plain_text(
                out,
                &vbadge,
                x + card_w - 18.0,
                y + card_h - 12.5,
                7.0,
                viewport_scale,
                [0.64, 0.88, 1.0, 0.92],
                false,
            );
        }
    }

    // Bottom page & navigation footer
    atlas.push_plain_text(
        out,
        page_label,
        14.0,
        VIRTUAL_HEIGHT - 14.0,
        7.5,
        viewport_scale,
        [0.74, 0.84, 0.96, 0.92],
        true,
    );
}

/// Emits full-screen CG viewer inside the Gallery Hub.
pub fn push_cg_fullscreen_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &CgFullscreenView<'_>,
    viewport_scale: f32,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.02, 0.02, 0.04, 1.0],
    ));
    if let Some(tex) = view.tex_key {
        out.push(QuadCommand::textured_hud(
            tex,
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [1.0, 1.0, 1.0, 1.0],
        ));
    }
    // Subtle translucent bottom caption bar
    out.push(QuadCommand::solid_hud(
        [0.0, VIRTUAL_HEIGHT - 22.0, VIRTUAL_WIDTH, 22.0],
        [0.03, 0.05, 0.10, 0.78],
    ));
    let audio_hint = if view.has_linked_audio {
        " | Space: Play Commentary/Voice"
    } else {
        ""
    };
    let bar = format!(
        "{}  [{}/{}]  —  Left/Right: Variant{}  |  Esc: Grid",
        view.title,
        view.variant_index + 1,
        view.variant_count.max(1),
        audio_hint
    );
    atlas.push_plain_text(
        out,
        &bar,
        10.0,
        VIRTUAL_HEIGHT - 16.0,
        7.8,
        viewport_scale,
        [0.96, 0.98, 1.0, 0.96],
        true,
    );
}

/// Emits the Music & Cast Commentary Player tab inside Gallery Hub (track list + live progress deck).
pub fn push_music_gallery_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    items: &[GalleryListItemView<'_>],
    deck: &MusicDeckView<'_>,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    // Sub-tab toggle: BGM vs Cast Commentary
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, (lbl, active, enabled)) in [
        ("BGM Tracks", !deck.showing_commentary, true),
        (
            "Cast Commentary",
            deck.showing_commentary,
            deck.has_commentary,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let w = (atlas.measure_plain_width(lbl, 7.6, viewport_scale) + 14.0).max(76.0);
        let rect = [sx, sy, w, 15.0];
        if enabled {
            hits.push(UiHitRect {
                index: HIT_SUBTAB_BASE + idx,
                rect,
            });
        }
        let (bg, border, col) = if !enabled {
            (
                [0.05, 0.06, 0.10, 0.5],
                [0.25, 0.28, 0.35, 0.45],
                [0.46, 0.50, 0.58, 0.6],
            )
        } else if active {
            (
                [0.18, 0.26, 0.44, 0.95],
                [0.60, 0.88, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.07, 0.09, 0.15, 0.86],
                [0.36, 0.45, 0.60, 0.65],
                [0.76, 0.82, 0.92, 0.9],
            )
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            sx + 7.0,
            sy + 3.2,
            7.6,
            viewport_scale,
            col,
            false,
        );
        sx += w + 6.0;
    }

    // Track rows (7 visible rows)
    let list_y = 68.0;
    let row_h = 19.0;
    let gap = 2.0;
    let list_w = if items.len() > 7 {
        VIRTUAL_WIDTH - 32.0
    } else {
        VIRTUAL_WIDTH - 24.0
    };
    if items.is_empty() {
        atlas.push_plain_text(
            out,
            "(No tracks in this bank)",
            18.0,
            list_y + 18.0,
            9.0,
            viewport_scale,
            [0.65, 0.72, 0.82, 0.85],
            true,
        );
    } else {
        for (slot, item) in items.iter().take(7).enumerate() {
            let y = list_y + slot as f32 * (row_h + gap);
            let rect = [12.0, y, list_w, row_h];
            hits.push(UiHitRect {
                index: item.index,
                rect,
            });
            let (bg, border, col) = if item.selected {
                (
                    [0.14, 0.26, 0.44, 0.95],
                    [0.58, 0.90, 1.0, 1.0],
                    [1.0, 1.0, 1.0, 1.0],
                )
            } else if item.active {
                (
                    [0.10, 0.22, 0.30, 0.90],
                    [0.46, 0.92, 0.72, 0.85],
                    [0.84, 1.0, 0.92, 1.0],
                )
            } else if !item.unlocked {
                (
                    [0.05, 0.06, 0.10, 0.72],
                    [0.26, 0.30, 0.38, 0.50],
                    [0.50, 0.54, 0.62, 0.70],
                )
            } else {
                (
                    [0.07, 0.09, 0.16, 0.86],
                    [0.36, 0.46, 0.64, 0.62],
                    [0.90, 0.94, 1.0, 0.94],
                )
            };
            push_panel_box(out, rect, bg, border, 0.7, 0.0, item.selected);
            let title = if item.unlocked {
                if item.active {
                    format!("♪ {}", item.primary)
                } else {
                    item.primary.to_string()
                }
            } else {
                format!("LOCKED — {}", item.secondary)
            };
            let fit = atlas.truncate_plain_text(&title, list_w - 110.0, 8.2, viewport_scale);
            atlas.push_plain_text(out, &fit, 20.0, y + 4.5, 8.2, viewport_scale, col, true);
            let sec_fit = atlas.truncate_plain_text(item.secondary, 84.0, 7.2, viewport_scale);
            atlas.push_plain_text(
                out,
                &sec_fit,
                12.0 + list_w - 90.0,
                y + 5.0,
                7.2,
                viewport_scale,
                [0.68, 0.78, 0.92, 0.88],
                false,
            );
        }
        if items.len() > 7 {
            let track_h = 7.0 * (row_h + gap) - gap;
            let tx = VIRTUAL_WIDTH - 14.0;
            out.push(QuadCommand::solid_hud(
                [tx, list_y, 3.5, track_h],
                [0.12, 0.16, 0.24, 0.85],
            ));
            let thumb_h = (track_h * (7.0 / items.len() as f32)).clamp(16.0, track_h);
            out.push(QuadCommand::solid_hud(
                [tx, list_y, 3.5, thumb_h],
                [0.52, 0.82, 1.0, 0.90],
            ));
        }
    }

    // Bottom transport deck with Loop toggle + live playback progress bar
    let deck_y = 219.0;
    out.push(QuadCommand::solid_hud(
        [10.0, deck_y, VIRTUAL_WIDTH - 20.0, 47.0],
        [0.06, 0.09, 0.17, 0.96],
    ));
    out.push(QuadCommand::solid_hud(
        [10.0, deck_y, VIRTUAL_WIDTH - 20.0, 1.2],
        [0.48, 0.78, 1.0, 0.75],
    ));

    let np_label = deck
        .now_playing_title
        .map(|t| {
            format!(
                "Now Playing: {t}  [{}]",
                deck.now_playing_bank.unwrap_or("")
            )
        })
        .unwrap_or_else(|| "Select a track and press Enter / Click to stream".into());
    let np_fit = atlas.truncate_plain_text(&np_label, VIRTUAL_WIDTH - 40.0, 8.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &np_fit,
        18.0,
        deck_y + 5.0,
        8.2,
        viewport_scale,
        [0.96, 0.98, 1.0, 1.0],
        true,
    );

    // Live progress bar
    let bar_x = 18.0;
    let bar_y = deck_y + 19.0;
    let bar_w = 270.0;
    let frac = if deck.duration_secs > 0.01 {
        (deck.elapsed_secs / deck.duration_secs).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    out.push(QuadCommand::solid_hud(
        [bar_x, bar_y, bar_w, 5.0],
        [0.14, 0.18, 0.28, 0.95],
    ));
    out.push(QuadCommand::solid_hud(
        [bar_x, bar_y, bar_w * frac, 5.0],
        [0.42, 0.88, 1.0, 1.0],
    ));
    let time_str = format!(
        "{} / {}",
        format_mmss(deck.elapsed_secs),
        format_mmss(deck.duration_secs)
    );
    atlas.push_plain_text(
        out,
        &time_str,
        bar_x,
        bar_y + 9.0,
        7.4,
        viewport_scale,
        [0.74, 0.86, 0.98, 0.92],
        false,
    );

    // Transport buttons: Play/Pause, Stop, Loop
    let btns = [
        (
            HIT_ACTION_A,
            if deck.is_playing {
                "PAUSE"
            } else if deck.is_paused {
                "RESUME"
            } else {
                "PLAY"
            },
            deck.is_playing,
        ),
        (HIT_ACTION_B, "STOP", false),
        (
            HIT_ACTION_C,
            if deck.loop_enabled {
                "LOOP:ON"
            } else {
                "LOOP:OFF"
            },
            deck.loop_enabled,
        ),
    ];
    let mut bx = 304.0;
    for (hit_id, lbl, active) in btns {
        let bw = if hit_id == HIT_ACTION_C { 56.0 } else { 48.0 };
        let rect = [bx, deck_y + 18.0, bw, 20.0];
        hits.push(UiHitRect {
            index: hit_id,
            rect,
        });
        let (bg, border) = if active {
            ([0.16, 0.34, 0.48, 0.95], [0.54, 0.92, 1.0, 1.0])
        } else {
            ([0.09, 0.12, 0.20, 0.90], [0.44, 0.56, 0.74, 0.78])
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            bx + 5.0,
            deck_y + 23.5,
            7.4,
            viewport_scale,
            [1.0, 1.0, 1.0, 1.0],
            true,
        );
        bx += bw + 4.0;
    }
}

/// Emits the Movie Theater cutscene list inside Gallery Hub.
pub fn push_movie_theater_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    items: &[GalleryListItemView<'_>],
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let start_y = 52.0;
    let row_h = 24.0;
    let gap = 3.0;
    if items.is_empty() {
        atlas.push_plain_text(
            out,
            "(No cutscene files found on disc)",
            18.0,
            start_y + 20.0,
            9.2,
            viewport_scale,
            [0.68, 0.74, 0.84, 0.88],
            true,
        );
        return;
    }
    let row_w = if items.len() > 7 {
        VIRTUAL_WIDTH - 36.0
    } else {
        VIRTUAL_WIDTH - 28.0
    };
    for (slot, item) in items.iter().take(7).enumerate() {
        let y = start_y + slot as f32 * (row_h + gap);
        let rect = [14.0, y, row_w, row_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });
        let (bg, border) = if item.selected {
            ([0.16, 0.28, 0.48, 0.96], [0.60, 0.92, 1.0, 1.0])
        } else {
            ([0.07, 0.10, 0.18, 0.88], [0.40, 0.52, 0.70, 0.70])
        };
        push_panel_box(out, rect, bg, border, 0.8, 0.0, item.selected);
        let pri = atlas.truncate_plain_text(
            &format!("▶  {}", item.primary),
            row_w - 190.0,
            9.0,
            viewport_scale,
        );
        atlas.push_plain_text(
            out,
            &pri,
            24.0,
            y + 6.5,
            9.0,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        let sec = atlas.truncate_plain_text(item.secondary, 170.0, 7.6, viewport_scale);
        atlas.push_plain_text(
            out,
            &sec,
            14.0 + row_w - 178.0,
            y + 7.5,
            7.6,
            viewport_scale,
            [0.72, 0.86, 0.98, 0.92],
            false,
        );
    }
    if items.len() > 7 {
        let track_h = 7.0 * (row_h + gap) - gap;
        let tx = VIRTUAL_WIDTH - 14.0;
        out.push(QuadCommand::solid_hud(
            [tx, start_y, 3.5, track_h],
            [0.12, 0.16, 0.24, 0.85],
        ));
        let thumb_h = (track_h * (7.0 / items.len() as f32)).clamp(16.0, track_h);
        out.push(QuadCommand::solid_hud(
            [tx, start_y, 3.5, thumb_h],
            [0.52, 0.82, 1.0, 0.90],
        ));
    }
    atlas.push_plain_text(
        out,
        "Enter / Click: Play cutscene  |  Esc: Back",
        14.0,
        VIRTUAL_HEIGHT - 16.0,
        7.4,
        viewport_scale,
        [0.72, 0.82, 0.94, 0.88],
        true,
    );
}

/// Emits the Toradora Extras list view (`Card Album` or `Voice Gallery`) with right-hand preview card.
#[allow(clippy::too_many_arguments)]
pub fn push_toradora_extras_list_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    subtab_index: usize,
    items: &[GalleryListItemView<'_>],
    preview_tex_key: Option<&str>,
    preview_caption: &str,
    voice_rms: f32,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    let subtabs = ["Card Album", "Voice Gallery", "Clock Mode"];
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, lbl) in subtabs.iter().enumerate() {
        let w = (atlas.measure_plain_width(lbl, 7.6, viewport_scale) + 14.0).max(84.0);
        let rect = [sx, sy, w, 15.0];
        hits.push(UiHitRect {
            index: HIT_SUBTAB_BASE + idx,
            rect,
        });
        let active = subtab_index == idx;
        let (bg, border) = if active {
            ([0.34, 0.18, 0.08, 0.96], [1.0, 0.74, 0.36, 1.0])
        } else {
            ([0.08, 0.09, 0.15, 0.86], [0.46, 0.42, 0.54, 0.65])
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, active);
        atlas.push_plain_text(
            out,
            lbl,
            sx + 7.0,
            sy + 3.2,
            7.6,
            viewport_scale,
            [1.0, 0.95, 0.86, 1.0],
            false,
        );
        sx += w + 5.0;
    }

    // Left list (8 visible rows)
    let list_x = 12.0;
    let list_w = if items.len() > 8 { 208.0 } else { 216.0 };
    let list_y = 68.0;
    let row_h = 20.0;
    let gap = 2.5;
    for (slot, item) in items.iter().take(8).enumerate() {
        let y = list_y + slot as f32 * (row_h + gap);
        let rect = [list_x, y, list_w, row_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });
        let (bg, border) = if item.selected {
            ([0.32, 0.18, 0.10, 0.95], [1.0, 0.74, 0.38, 1.0])
        } else if item.active {
            ([0.14, 0.24, 0.34, 0.90], [0.56, 0.90, 1.0, 0.90])
        } else {
            ([0.07, 0.09, 0.16, 0.86], [0.38, 0.44, 0.58, 0.65])
        };
        push_panel_box(out, rect, bg, border, 0.7, 0.0, item.selected);
        let fit = atlas.truncate_plain_text(item.primary, list_w - 14.0, 8.0, viewport_scale);
        atlas.push_plain_text(
            out,
            &fit,
            list_x + 7.0,
            y + 5.0,
            8.0,
            viewport_scale,
            [1.0, 0.97, 0.92, 1.0],
            true,
        );
    }
    if items.len() > 8 {
        let track_h = 8.0 * (row_h + gap) - gap;
        let tx = list_x + list_w + 4.0;
        out.push(QuadCommand::solid_hud(
            [tx, list_y, 3.5, track_h],
            [0.12, 0.14, 0.22, 0.85],
        ));
        let thumb_h = (track_h * (8.0 / items.len() as f32)).clamp(16.0, track_h);
        out.push(QuadCommand::solid_hud(
            [tx, list_y, 3.5, thumb_h],
            [1.0, 0.74, 0.38, 0.90],
        ));
    }

    // Right preview panel
    let px = 238.0;
    let py = 68.0;
    let pw = VIRTUAL_WIDTH - px - 12.0;
    let ph = 180.0;
    push_panel_box(
        out,
        [px, py, pw, ph],
        [0.05, 0.07, 0.12, 0.94],
        [0.90, 0.68, 0.36, 0.78],
        0.9,
        0.22,
        true,
    );

    if let Some(tex) = preview_tex_key {
        out.push(QuadCommand::textured_hud(
            tex,
            [px + 8.0, py + 8.0, pw - 16.0, ph - 36.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
    }

    let show_3d_controls = subtab_index == 0 && preview_tex_key.is_none();
    if show_3d_controls {
        let cap_fit = atlas.truncate_plain_text(preview_caption, pw - 14.0, 6.9, viewport_scale);
        atlas.push_plain_text(
            out,
            &cap_fit,
            px + 6.0,
            py + ph - 34.0,
            6.9,
            viewport_scale,
            [0.96, 0.92, 0.82, 0.96],
            true,
        );
        let ctrl_y = py + ph - 21.0;
        let ctrl_btns = [
            (HIT_ACTION_A, "◀YAW", 34.0),
            (HIT_ACTION_B, "YAW▶", 34.0),
            (HIT_ACTION_C, "Z+", 24.0),
            (HIT_ACTION_D, "Z-", 24.0),
            (HIT_ACTION_E, "MOT▶", 44.0),
            (HIT_ACTION_F, "PROP▶", 46.0),
        ];
        let mut bx = px + 5.0;
        for (hit_id, lbl, bw) in ctrl_btns {
            let rect = [bx, ctrl_y, bw, 16.0];
            hits.push(UiHitRect {
                index: hit_id,
                rect,
            });
            push_panel_box(
                out,
                rect,
                [0.16, 0.11, 0.10, 0.94],
                [0.95, 0.72, 0.38, 0.82],
                0.6,
                0.0,
                true,
            );
            atlas.push_plain_text(
                out,
                lbl,
                bx + 3.5,
                ctrl_y + 4.0,
                6.5,
                viewport_scale,
                [1.0, 0.96, 0.88, 1.0],
                true,
            );
            bx += bw + 3.0;
        }
    } else {
        let cap_fit = atlas.truncate_plain_text(preview_caption, pw - 16.0, 7.6, viewport_scale);
        atlas.push_plain_text(
            out,
            &cap_fit,
            px + 8.0,
            py + ph - 22.0,
            7.6,
            viewport_scale,
            [0.96, 0.92, 0.82, 0.96],
            true,
        );
    }
    if voice_rms > 0.01 {
        let bw = (voice_rms.clamp(0.0, 1.0) * (pw - 16.0)).max(4.0);
        out.push(QuadCommand::solid_hud(
            [px + 8.0, py + ph - 9.0, pw - 16.0, 4.0],
            [0.14, 0.18, 0.24, 0.9],
        ));
        out.push(QuadCommand::solid_hud(
            [px + 8.0, py + ph - 9.0, bw, 4.0],
            [0.48, 0.94, 0.82, 1.0],
        ));
    }
}

/// Emits the live Toradora MotionPortrait Clock Mode HUD overlay, designed to layer cleanly
/// over the clock backdrop and live bust render!
pub fn push_toradora_clock_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ToradoraClockView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    let mut hits = Vec::new();

    // Top-left digital clock card
    let card = [12.0, 12.0, 198.0, 74.0];
    push_panel_box(
        out,
        card,
        [0.08, 0.06, 0.10, 0.84],
        [1.0, 0.72, 0.36, 0.92],
        1.0,
        0.28,
        true,
    );
    atlas.push_plain_text(
        out,
        "MP CLOCK MODE",
        card[0] + 10.0,
        card[1] + 6.0,
        7.6,
        viewport_scale,
        [1.0, 0.82, 0.48, 0.96],
        true,
    );
    atlas.push_plain_text(
        out,
        view.time_hms,
        card[0] + 10.0,
        card[1] + 20.0,
        22.0,
        viewport_scale,
        [1.0, 0.99, 0.95, 1.0],
        true,
    );
    atlas.push_plain_text(
        out,
        view.date_ymd,
        card[0] + 10.0,
        card[1] + 52.0,
        8.6,
        viewport_scale,
        [0.82, 0.90, 1.0, 0.95],
        false,
    );

    // Bottom control strip: Character Switcher, Voice Chime, Back
    let bar_y = VIRTUAL_HEIGHT - 30.0;
    out.push(QuadCommand::solid_hud(
        [0.0, bar_y, VIRTUAL_WIDTH, 30.0],
        [0.05, 0.06, 0.11, 0.86],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, bar_y, VIRTUAL_WIDTH, 0.9],
        [1.0, 0.72, 0.36, 0.55],
    ));

    let char_lbl = format!(
        "Bust ({}/{}): {}",
        view.character_index + 1,
        view.character_count.max(1),
        view.character_name
    );
    let char_fit = atlas.truncate_plain_text(&char_lbl, 226.0, 8.2, viewport_scale);
    atlas.push_plain_text(
        out,
        &char_fit,
        12.0,
        bar_y + 5.0,
        8.2,
        viewport_scale,
        [1.0, 0.95, 0.82, 1.0],
        true,
    );
    if let Some(v) = view.voice_label {
        let v_fit = atlas.truncate_plain_text(&format!("Voice: {v}"), 158.0, 7.2, viewport_scale);
        atlas.push_plain_text(
            out,
            &v_fit,
            12.0,
            bar_y + 16.5,
            7.2,
            viewport_scale,
            [0.68, 0.92, 1.0, 0.92],
            false,
        );
    }

    let btns = [
        (HIT_ACTION_A, "◀ CHAR", 52.0),
        (HIT_ACTION_B, "CHAR ▶", 52.0),
        (HIT_ACTION_C, "VOICE ♪", 58.0),
        (HIT_BACK, "BACK", 46.0),
    ];
    let mut bx = VIRTUAL_WIDTH - 224.0;
    for (id, lbl, w) in btns {
        let rect = [bx, bar_y + 5.0, w, 20.0];
        hits.push(UiHitRect { index: id, rect });
        push_panel_box(
            out,
            rect,
            [0.14, 0.10, 0.16, 0.92],
            [0.95, 0.72, 0.38, 0.86],
            0.8,
            0.0,
            true,
        );
        atlas.push_plain_text(
            out,
            lbl,
            bx + 6.0,
            bar_y + 10.5,
            7.4,
            viewport_scale,
            [1.0, 0.97, 0.90, 1.0],
            true,
        );
        bx += w + 4.0;
    }

    if view.voice_rms > 0.02 {
        let mw = (view.voice_rms.clamp(0.0, 1.0) * 60.0).max(3.0);
        out.push(QuadCommand::solid_hud(
            [176.0, bar_y + 18.0, 62.0, 4.0],
            [0.14, 0.20, 0.28, 0.9],
        ));
        out.push(QuadCommand::solid_hud(
            [177.0, bar_y + 19.0, mw, 2.0],
            [0.48, 0.96, 0.86, 1.0],
        ));
    }

    hits
}

fn format_mmss(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}
