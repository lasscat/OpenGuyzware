use crate::compositor::{QuadCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::GlyphAtlas;
use crate::vn_ui::UiHitRect;

/// Title screen menu item view model.
pub struct TitleMenuItemView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub enabled: bool,
    pub selected: bool,
}

/// Complete Title Screen & Main Menu view model rendered in virtual `480×272` space.
pub struct TitleScreenView<'a> {
    pub game_title: &'a str,
    pub subtitle: &'a str,
    pub backdrop_tex_key: Option<&'a str>,
    pub logo_tex_key: Option<&'a str>,
    pub logo_aspect: f32,
    pub items: &'a [TitleMenuItemView<'a>],
    pub footer_hint: &'a str,
}

/// Save/Load Slot card view model with live `160×90` PNG thumbnail & rich metadata.
pub struct LoadSlotRowView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub summary: &'a str,
    pub disc_id: &'a str,
    pub chapter_title: &'a str,
    pub play_time: &'a str,
    pub dialogue_preview: &'a str,
    pub thumb_tex_key: Option<&'a str>,
    pub populated: bool,
    pub selected: bool,
}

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

/// Interactive Settings row view model.
pub struct SettingsRowView<'a> {
    pub index: usize,
    pub label: &'a str,
    pub value_text: &'a str,
    /// Optional `0.0..=1.0` fill bar (for volume sliders / speed / delay).
    pub bar_fill: Option<f32>,
    pub selected: bool,
}

/// Special hit-rect sentinel indices shared between `ogw-gfx::hub_ui` and `VnPlayerCore`.
pub const HIT_BACK: usize = 10_000;
pub const HIT_TAB_BASE: usize = 10_100;
pub const HIT_SUBTAB_BASE: usize = 10_200;
pub const HIT_ACTION_A: usize = 10_300;
pub const HIT_ACTION_B: usize = 10_301;
pub const HIT_ACTION_C: usize = 10_302;
pub const HIT_ACTION_D: usize = 10_303;
pub const HIT_ACTION_E: usize = 10_304;
pub const HIT_ACTION_F: usize = 10_305;

/// Emits the native Title Screen & Main Menu overlay in virtual `480×272` space, returning
/// interactive button hit rectangles.
pub fn push_title_screen_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &TitleScreenView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    // 1. Real `image_title` / `first.dat/logo` backdrop (or deep navy fallback)
    if let Some(bg_key) = view.backdrop_tex_key {
        out.push(QuadCommand::textured_hud(
            bg_key,
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [1.0, 1.0, 1.0, 1.0],
        ));
        // Subtle left-side scrim so the menu reads effortlessly over bright artwork
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, 206.0, VIRTUAL_HEIGHT],
            [0.03, 0.05, 0.10, 0.72],
        ));
        out.push(QuadCommand::solid_hud(
            [206.0, 0.0, VIRTUAL_WIDTH - 206.0, VIRTUAL_HEIGHT],
            [0.02, 0.04, 0.08, 0.24],
        ));
    } else {
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.04, 0.06, 0.12, 1.0],
        ));
        out.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, 48.0],
            [0.08, 0.12, 0.22, 0.92],
        ));
    }

    // 2. Title Logo texture (top-right) or HiDPI title card
    if let Some(logo_key) = view.logo_tex_key {
        let aspect = view.logo_aspect.clamp(0.5, 4.5);
        let max_w = 236.0;
        let max_h = 84.0;
        let (lw, lh) = if max_w / aspect <= max_h {
            (max_w, max_w / aspect)
        } else {
            (max_h * aspect, max_h)
        };
        let lx = 220.0 + (248.0 - lw) * 0.5;
        let ly = 24.0 + (88.0 - lh) * 0.5;
        out.push(QuadCommand::textured_hud(
            logo_key,
            [lx, ly, lw, lh],
            [1.0, 1.0, 1.0, 0.98],
        ));
    }

    // Game title & disc subtitle banner (bottom-right card so it never collides with menu)
    let info_x = 216.0;
    let info_y = VIRTUAL_HEIGHT - 54.0;
    let info_w = VIRTUAL_WIDTH - info_x - 10.0;
    out.push(QuadCommand::solid_hud(
        [info_x - 1.0, info_y - 1.0, info_w + 2.0, 42.0],
        [0.45, 0.70, 0.96, 0.55],
    ));
    out.push(QuadCommand::solid_hud(
        [info_x, info_y, info_w, 40.0],
        [0.04, 0.07, 0.14, 0.80],
    ));
    let title_trunc: String = view.game_title.chars().take(30).collect();
    atlas.push_plain_text(
        out,
        &title_trunc,
        info_x + 8.0,
        info_y + 6.0,
        9.4,
        viewport_scale,
        [1.0, 0.98, 0.92, 1.0],
        true,
    );
    atlas.push_plain_text(
        out,
        view.subtitle,
        info_x + 8.0,
        info_y + 21.0,
        7.6,
        viewport_scale,
        [0.74, 0.86, 0.98, 0.95],
        false,
    );

    // 3. Header badge above left menu stack
    atlas.push_plain_text(
        out,
        "OPENGUYZWARE",
        18.0,
        14.0,
        9.2,
        viewport_scale,
        [0.62, 0.86, 1.0, 0.95],
        true,
    );
    out.push(QuadCommand::solid_hud(
        [18.0, 27.0, 170.0, 1.2],
        [0.50, 0.78, 1.0, 0.70],
    ));

    // 4. Interactive Main Menu buttons (compact spacing supports 8 buttons cleanly in 480×272)
    let btn_x = 18.0;
    let btn_w = 172.0;
    let btn_h = if view.items.len() >= 8 { 22.0 } else { 25.0 };
    let gap = if view.items.len() >= 8 { 3.8 } else { 5.0 };
    let start_y = if view.items.len() >= 8 { 33.0 } else { 36.0 };

    let mut hits = Vec::with_capacity(view.items.len());
    for (row, item) in view.items.iter().enumerate() {
        let y = start_y + row as f32 * (btn_h + gap);
        let rect = [btn_x, y, btn_w, btn_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });

        let (bg, border, text_col) = if !item.enabled {
            (
                [0.06, 0.08, 0.12, 0.56],
                [0.32, 0.36, 0.44, 0.45],
                [0.52, 0.56, 0.64, 0.65],
            )
        } else if item.selected {
            (
                [0.16, 0.30, 0.52, 0.95],
                [0.64, 0.90, 1.0, 1.0],
                [1.0, 1.0, 1.0, 1.0],
            )
        } else {
            (
                [0.06, 0.10, 0.18, 0.84],
                [0.46, 0.60, 0.80, 0.72],
                [0.92, 0.95, 1.0, 0.96],
            )
        };

        out.push(QuadCommand::solid_hud(
            [btn_x - 1.0, y - 1.0, btn_w + 2.0, btn_h + 2.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        if item.selected && item.enabled {
            out.push(QuadCommand::solid_hud(
                [btn_x, y, 3.5, btn_h],
                [0.48, 0.92, 1.0, 1.0],
            ));
        }
        atlas.push_plain_text(
            out,
            item.label,
            btn_x + 11.0,
            y + (btn_h - 10.0) * 0.5,
            9.2,
            viewport_scale,
            text_col,
            true,
        );
    }

    // 5. Footer hint bar
    atlas.push_plain_text(
        out,
        view.footer_hint,
        14.0,
        VIRTUAL_HEIGHT - 13.0,
        7.2,
        viewport_scale,
        [0.72, 0.80, 0.92, 0.88],
        true,
    );

    hits
}

/// Emits the shared native Save Slot / Load Slot overlay with live `160×90` PNG thumbnails,
/// `play_time_secs`, `chapter_title`, `disc_id`, and `dialogue_preview`, returning hit rects.
#[allow(clippy::too_many_arguments)]
pub fn push_save_load_slot_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    is_save_mode: bool,
    can_toggle_mode: bool,
    rows: &[LoadSlotRowView<'_>],
    page: usize,
    total_pages: usize,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.09, 0.95],
    ));
    let mut hits = Vec::new();
    let header_title = if is_save_mode {
        "SAVE GAME SLOTS"
    } else {
        "LOAD GAME SLOTS"
    };
    let subtitle = if is_save_mode {
        "Arrows/Click: Select  |  Enter: Save Slot"
    } else {
        "Arrows/Click: Select  |  Enter: Load Slot"
    };
    push_overlay_header(
        out,
        atlas,
        header_title,
        subtitle,
        viewport_scale,
        &mut hits,
    );

    // Optional Save <-> Load mode toggle button in header (when opened during gameplay)
    if can_toggle_mode {
        let toggle_rect = [VIRTUAL_WIDTH - 134.0, 3.0, 74.0, 15.0];
        hits.push(UiHitRect {
            index: HIT_ACTION_A,
            rect: toggle_rect,
        });
        let (tbg, tborder, tlbl) = if is_save_mode {
            (
                [0.14, 0.30, 0.46, 0.95],
                [0.56, 0.90, 1.0, 1.0],
                "MODE: LOAD",
            )
        } else {
            (
                [0.32, 0.22, 0.10, 0.95],
                [1.0, 0.78, 0.42, 1.0],
                "MODE: SAVE",
            )
        };
        out.push(QuadCommand::solid_hud(
            [
                toggle_rect[0] - 0.6,
                toggle_rect[1] - 0.6,
                toggle_rect[2] + 1.2,
                toggle_rect[3] + 1.2,
            ],
            tborder,
        ));
        out.push(QuadCommand::solid_hud(toggle_rect, tbg));
        atlas.push_plain_text(
            out,
            tlbl,
            toggle_rect[0] + 9.0,
            toggle_rect[1] + 3.5,
            7.2,
            viewport_scale,
            [1.0, 0.98, 0.95, 1.0],
            true,
        );
    }

    // 2 columns × 3 rows of rich thumbnail slot cards (`226 × 68` virtual pixels each)
    let cols = 2usize;
    let card_w = 226.0;
    let card_h = 68.0;
    let gap_x = 8.0;
    let gap_y = 5.0;
    let start_x = 10.0;
    let start_y = 27.0;

    for (slot_pos, r) in rows.iter().take(6).enumerate() {
        let col_idx = slot_pos % cols;
        let row_idx = slot_pos / cols;
        let x = start_x + col_idx as f32 * (card_w + gap_x);
        let y = start_y + row_idx as f32 * (card_h + gap_y);
        let rect = [x, y, card_w, card_h];
        hits.push(UiHitRect {
            index: r.index,
            rect,
        });

        let (bg, border, title_col) = if r.selected {
            if is_save_mode {
                (
                    [0.24, 0.18, 0.10, 0.96],
                    [1.0, 0.80, 0.44, 1.0],
                    [1.0, 0.98, 0.90, 1.0],
                )
            } else {
                (
                    [0.14, 0.26, 0.44, 0.96],
                    [0.58, 0.90, 1.0, 1.0],
                    [1.0, 1.0, 1.0, 1.0],
                )
            }
        } else if !r.populated {
            (
                [0.05, 0.07, 0.11, 0.78],
                [0.28, 0.32, 0.40, 0.55],
                [0.58, 0.62, 0.70, 0.76],
            )
        } else {
            (
                [0.07, 0.10, 0.18, 0.90],
                [0.42, 0.56, 0.74, 0.76],
                [0.94, 0.96, 1.0, 0.96],
            )
        };

        out.push(QuadCommand::solid_hud(
            [x - 0.9, y - 0.9, card_w + 1.8, card_h + 1.8],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));

        // Left: 16:9 live thumbnail box (`96 × 54`)
        let tx = x + 5.0;
        let ty = y + 7.0;
        let tw = 96.0;
        let th = 54.0;
        out.push(QuadCommand::solid_hud(
            [tx - 0.7, ty - 0.7, tw + 1.4, th + 1.4],
            [0.38, 0.48, 0.66, 0.75],
        ));
        if r.populated {
            if let Some(tex_key) = r.thumb_tex_key {
                out.push(QuadCommand::textured_hud(
                    tex_key,
                    [tx, ty, tw, th],
                    [1.0, 1.0, 1.0, 1.0],
                ));
            } else {
                out.push(QuadCommand::solid_hud(
                    [tx, ty, tw, th],
                    [0.10, 0.14, 0.24, 0.95],
                ));
                atlas.push_plain_text(
                    out,
                    "NO THUMB",
                    tx + 22.0,
                    ty + 22.0,
                    7.4,
                    viewport_scale,
                    [0.64, 0.74, 0.88, 0.85],
                    true,
                );
            }
        } else {
            out.push(QuadCommand::solid_hud(
                [tx, ty, tw, th],
                [0.04, 0.05, 0.09, 0.96],
            ));
            atlas.push_plain_text(
                out,
                if is_save_mode {
                    "EMPTY (SAVE)"
                } else {
                    "EMPTY"
                },
                tx + if is_save_mode { 15.0 } else { 32.0 },
                ty + 22.0,
                7.2,
                viewport_scale,
                [0.46, 0.52, 0.62, 0.80],
                true,
            );
        }

        // Right: Slot header, Disc ID, Chapter + Play Time, Dialogue Preview
        let rx = tx + tw + 6.0;
        atlas.push_plain_text(
            out,
            r.label,
            rx,
            y + 6.0,
            8.2,
            viewport_scale,
            if is_save_mode && r.selected {
                [1.0, 0.86, 0.52, 1.0]
            } else {
                [
                    0.68,
                    0.90,
                    1.0,
                    if r.populated || is_save_mode {
                        1.0
                    } else {
                        0.6
                    },
                ]
            },
            true,
        );

        if r.populated {
            if !r.disc_id.is_empty() {
                atlas.push_plain_text(
                    out,
                    r.disc_id,
                    x + card_w - 55.0,
                    y + 6.5,
                    6.8,
                    viewport_scale,
                    [0.72, 0.84, 0.96, 0.92],
                    false,
                );
            }

            let meta_line = if !r.chapter_title.is_empty() && !r.play_time.is_empty() {
                format!("{} • {}", r.chapter_title, r.play_time)
            } else if !r.chapter_title.is_empty() {
                r.chapter_title.to_string()
            } else if !r.play_time.is_empty() {
                format!("Time {}", r.play_time)
            } else {
                r.summary.to_string()
            };
            let meta_trunc: String = meta_line.chars().take(21).collect();
            atlas.push_plain_text(
                out,
                &meta_trunc,
                rx,
                y + 19.0,
                7.2,
                viewport_scale,
                [0.78, 0.92, 0.86, 0.95],
                false,
            );

            let preview_src = if !r.dialogue_preview.is_empty() {
                r.dialogue_preview
            } else {
                r.summary
            };
            let line1: String = preview_src.chars().take(19).collect();
            let line2: String = preview_src.chars().skip(19).take(19).collect();
            atlas.push_plain_text(
                out,
                &line1,
                rx,
                y + 33.0,
                7.2,
                viewport_scale,
                title_col,
                false,
            );
            if !line2.is_empty() {
                atlas.push_plain_text(
                    out,
                    &line2,
                    rx,
                    y + 45.0,
                    7.2,
                    viewport_scale,
                    title_col,
                    false,
                );
            }
        } else {
            atlas.push_plain_text(
                out,
                if is_save_mode {
                    "Click or Enter to save here"
                } else {
                    "(Empty slot)"
                },
                rx,
                y + 26.0,
                7.2,
                viewport_scale,
                [0.52, 0.58, 0.68, 0.78],
                false,
            );
        }
    }

    // Bottom pagination & navigation footer
    let fy = VIRTUAL_HEIGHT - 22.0;
    out.push(QuadCommand::solid_hud(
        [0.0, fy, VIRTUAL_WIDTH, 22.0],
        [0.05, 0.08, 0.15, 0.95],
    ));
    let page_txt = format!(
        "Page {}/{}  —  160×90 Live Thumbnails  |  Esc: Back",
        page + 1,
        total_pages.max(1)
    );
    atlas.push_plain_text(
        out,
        &page_txt,
        12.0,
        fy + 6.0,
        7.5,
        viewport_scale,
        [0.76, 0.86, 0.98, 0.94],
        true,
    );

    if total_pages > 1 {
        for (hit_id, lbl, bx) in [
            (HIT_ACTION_B, "◀ PREV", VIRTUAL_WIDTH - 122.0),
            (HIT_ACTION_C, "NEXT ▶", VIRTUAL_WIDTH - 64.0),
        ] {
            let brect = [bx, fy + 3.0, 54.0, 16.0];
            hits.push(UiHitRect {
                index: hit_id,
                rect: brect,
            });
            out.push(QuadCommand::solid_hud(
                [
                    brect[0] - 0.6,
                    brect[1] - 0.6,
                    brect[2] + 1.2,
                    brect[3] + 1.2,
                ],
                [0.52, 0.78, 1.0, 0.85],
            ));
            out.push(QuadCommand::solid_hud(brect, [0.10, 0.16, 0.28, 0.94]));
            atlas.push_plain_text(
                out,
                lbl,
                bx + 8.0,
                fy + 6.5,
                7.2,
                viewport_scale,
                [1.0, 1.0, 1.0, 1.0],
                true,
            );
        }
    }

    hits
}

/// Emits the native Load Slot overlay (`Quick Save` + numbered slots), delegating to
/// [`push_save_load_slot_overlay_ui`].
pub fn push_load_slot_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rows: &[LoadSlotRowView<'_>],
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    push_save_load_slot_overlay_ui(out, atlas, false, false, rows, 0, 1, viewport_scale)
}

/// Emits the interactive **Route Flowchart** graph overlay in virtual `480×272` space with
/// node cards, directed edge connectors, lock badges, and bottom jump details.
pub fn push_flowchart_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &FlowchartOverlayView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.08, 0.96],
    ));

    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        view.header_title,
        view.progress_label,
        viewport_scale,
        &mut hits,
    );

    // Graph canvas area: y in [24.0 .. 224.0]
    let canvas_x = 8.0;
    let canvas_y = 26.0;
    let canvas_w = VIRTUAL_WIDTH - 16.0;
    let canvas_h = 196.0;
    out.push(QuadCommand::solid_hud(
        [canvas_x, canvas_y, canvas_w, canvas_h],
        [0.04, 0.06, 0.11, 0.95],
    ));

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

        // Skip connectors wholly outside the canvas clip region
        let min_x = x1.min(x2);
        let max_x = x1.max(x2);
        let min_y = y1.min(y2);
        let max_y = y1.max(y2);
        if max_x < canvas_x
            || min_x > canvas_x + canvas_w
            || max_y < canvas_y
            || min_y > canvas_y + canvas_h
        {
            continue;
        }

        let col = if a.selected || b.selected {
            [0.52, 0.90, 1.0, 0.92]
        } else if a.unlocked && b.unlocked {
            [0.45, 0.68, 0.92, 0.65]
        } else {
            [0.32, 0.36, 0.46, 0.45]
        };

        let mid_x = ((x1 + x2) * 0.5).clamp(canvas_x, canvas_x + canvas_w);
        push_clipped_hline(
            out, x1, mid_x, y1, 1.5, canvas_x, canvas_y, canvas_w, canvas_h, col,
        );
        push_clipped_vline(
            out, mid_x, y1, y2, 1.5, canvas_x, canvas_y, canvas_w, canvas_h, col,
        );
        push_clipped_hline(
            out, mid_x, x2, y2, 1.5, canvas_x, canvas_y, canvas_w, canvas_h, col,
        );
    }

    // 2. Draw visible node cards and collect hit-test rects
    for n in view.nodes {
        let (nx, ny) = node_pos(n.column, n.row);
        if nx + node_w < canvas_x
            || nx > canvas_x + canvas_w
            || ny + node_h < canvas_y
            || ny > canvas_y + canvas_h
        {
            continue;
        }
        // Only draw cards cleanly inside vertical canvas window
        if ny < canvas_y - 2.0 || ny + node_h > canvas_y + canvas_h + 2.0 {
            continue;
        }
        let rect = [nx, ny, node_w, node_h];
        hits.push(UiHitRect {
            index: n.index,
            rect,
        });

        let [ar, ag, ab] = n.accent_rgb;
        let (bg, border, title_col) = if n.selected {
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

        out.push(QuadCommand::solid_hud(
            [nx - 1.0, ny - 1.0, node_w + 2.0, node_h + 2.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        // Left category color stripe
        out.push(QuadCommand::solid_hud(
            [nx, ny, 3.0, node_h],
            [ar, ag, ab, if n.unlocked { 0.95 } else { 0.40 }],
        ));

        let badge = if !n.unlocked {
            "LOCKED"
        } else if n.visited {
            n.kind_tag
        } else {
            "OPEN"
        };
        let top_meta = format!("{} • {}", n.id, badge);
        let top_trunc: String = top_meta.chars().take(16).collect();
        atlas.push_plain_text(
            out,
            &top_trunc,
            nx + 6.0,
            ny + 3.0,
            6.8,
            viewport_scale,
            [ar.max(0.55), ag.max(0.55), ab.max(0.55), 0.95],
            false,
        );
        let lbl = if n.unlocked { n.title } else { "???" };
        let lbl_trunc: String = lbl.chars().take(13).collect();
        atlas.push_plain_text(
            out,
            &lbl_trunc,
            nx + 6.0,
            ny + 14.5,
            8.0,
            viewport_scale,
            title_col,
            true,
        );
    }

    // 3. Bottom detail bar for the highlighted node
    let foot_y = 226.0;
    out.push(QuadCommand::solid_hud(
        [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 40.0],
        [0.07, 0.10, 0.18, 0.96],
    ));
    out.push(QuadCommand::solid_hud(
        [8.0, foot_y, VIRTUAL_WIDTH - 16.0, 1.2],
        [0.48, 0.74, 0.98, 0.72],
    ));
    let dt_trunc: String = view.selected_detail_title.chars().take(42).collect();
    atlas.push_plain_text(
        out,
        &dt_trunc,
        16.0,
        foot_y + 5.0,
        9.0,
        viewport_scale,
        [1.0, 0.98, 0.90, 1.0],
        true,
    );
    let dm_trunc: String = view.selected_detail_meta.chars().take(58).collect();
    atlas.push_plain_text(
        out,
        &dm_trunc,
        16.0,
        foot_y + 20.0,
        7.5,
        viewport_scale,
        [0.75, 0.85, 0.96, 0.92],
        false,
    );

    // Jump action button in bottom-right of detail bar
    let jbtn = [VIRTUAL_WIDTH - 96.0, foot_y + 9.0, 82.0, 22.0];
    hits.push(UiHitRect {
        index: HIT_ACTION_A,
        rect: jbtn,
    });
    let (jbg, jborder, jlbl) = if view.selected_unlocked {
        ([0.16, 0.36, 0.56, 0.95], [0.58, 0.92, 1.0, 1.0], "JUMP ▶")
    } else {
        ([0.12, 0.12, 0.16, 0.78], [0.42, 0.42, 0.50, 0.65], "LOCKED")
    };
    out.push(QuadCommand::solid_hud(
        [jbtn[0] - 1.0, jbtn[1] - 1.0, jbtn[2] + 2.0, jbtn[3] + 2.0],
        jborder,
    ));
    out.push(QuadCommand::solid_hud(jbtn, jbg));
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

    hits
}

/// Emits the top tab strip & shell chrome shared across all Extras / Gallery Hub tabs.
pub fn push_gallery_header_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    tabs: &[(&str, bool)],
    status_right: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.09, 0.96],
    ));
    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        "EXTRAS / GALLERY HUB",
        status_right,
        viewport_scale,
        &mut hits,
    );

    // Tab strip at y = 24
    let mut tx = 10.0;
    let ty = 25.0;
    let th = 18.0;
    for (i, &(label, active)) in tabs.iter().enumerate() {
        let tw = (atlas.measure_plain_width(label, 8.0, viewport_scale) + 16.0).max(66.0);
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.8, rect[1] - 0.8, rect[2] + 1.6, rect[3] + 1.6],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        atlas.push_plain_text(
            out,
            label,
            tx + 8.0,
            ty + 4.5,
            8.0,
            viewport_scale,
            col,
            true,
        );
        tx += tw + 5.0;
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
        out.push(QuadCommand::solid_hud(
            [x - 1.0, y - 1.0, card_w + 2.0, card_h + 2.0],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, [0.06, 0.09, 0.16, 0.94]));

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
        let trunc: String = lbl.chars().take(15).collect();
        atlas.push_plain_text(
            out,
            &trunc,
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
    // Sub-tab toggle: BGM vs Cast Commentary (`comment.awb`)
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, (lbl, active, enabled)) in [
        ("BGM Tracks", !deck.showing_commentary, true),
        (
            "Cast Commentary (comment.awb)",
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.6, rect[1] - 0.6, rect[2] + 1.2, rect[3] + 1.2],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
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
            let rect = [12.0, y, VIRTUAL_WIDTH - 24.0, row_h];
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
            out.push(QuadCommand::solid_hud(
                [rect[0] - 0.6, rect[1] - 0.6, rect[2] + 1.2, rect[3] + 1.2],
                border,
            ));
            out.push(QuadCommand::solid_hud(rect, bg));
            let title = if item.unlocked {
                if item.active {
                    format!("♪ {}", item.primary)
                } else {
                    item.primary.to_string()
                }
            } else {
                format!("LOCKED — {}", item.secondary)
            };
            let trunc: String = title.chars().take(36).collect();
            atlas.push_plain_text(out, &trunc, 20.0, y + 4.5, 8.2, viewport_scale, col, true);
            atlas.push_plain_text(
                out,
                item.secondary,
                VIRTUAL_WIDTH - 104.0,
                y + 5.0,
                7.2,
                viewport_scale,
                [0.68, 0.78, 0.92, 0.88],
                false,
            );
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
    let np_trunc: String = np_label.chars().take(48).collect();
    atlas.push_plain_text(
        out,
        &np_trunc,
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.8, rect[1] - 0.8, rect[2] + 1.6, rect[3] + 1.6],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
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

/// Emits the Movie Theater `.pmf` list inside Gallery Hub.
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
            "(No .pmf cutscene files found on disc)",
            18.0,
            start_y + 20.0,
            9.2,
            viewport_scale,
            [0.68, 0.74, 0.84, 0.88],
            true,
        );
        return;
    }
    for (slot, item) in items.iter().take(7).enumerate() {
        let y = start_y + slot as f32 * (row_h + gap);
        let rect = [14.0, y, VIRTUAL_WIDTH - 28.0, row_h];
        hits.push(UiHitRect {
            index: item.index,
            rect,
        });
        let (bg, border) = if item.selected {
            ([0.16, 0.28, 0.48, 0.96], [0.60, 0.92, 1.0, 1.0])
        } else {
            ([0.07, 0.10, 0.18, 0.88], [0.40, 0.52, 0.70, 0.70])
        };
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.8, rect[1] - 0.8, rect[2] + 1.6, rect[3] + 1.6],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        atlas.push_plain_text(
            out,
            &format!("▶  {}", item.primary),
            24.0,
            y + 6.5,
            9.0,
            viewport_scale,
            [1.0, 0.98, 0.92, 1.0],
            true,
        );
        atlas.push_plain_text(
            out,
            item.secondary,
            VIRTUAL_WIDTH - 190.0,
            y + 7.5,
            7.6,
            viewport_scale,
            [0.72, 0.86, 0.98, 0.92],
            false,
        );
    }
    atlas.push_plain_text(
        out,
        "Enter / Click: Launch .pmf via PmfVideoPlayer bridge (or skippable handoff card)",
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
    let subtabs = [
        "Card Album (card.dat)",
        "Voice Gallery (albumvoice)",
        "MP Clock Mode (clock.dat)",
    ];
    let mut sx = 12.0;
    let sy = 48.0;
    for (idx, lbl) in subtabs.iter().enumerate() {
        let w = (atlas.measure_plain_width(lbl, 7.4, viewport_scale) + 12.0).max(90.0);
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.6, rect[1] - 0.6, rect[2] + 1.2, rect[3] + 1.2],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        atlas.push_plain_text(
            out,
            lbl,
            sx + 6.0,
            sy + 3.2,
            7.4,
            viewport_scale,
            [1.0, 0.95, 0.86, 1.0],
            false,
        );
        sx += w + 5.0;
    }

    // Left list (8 visible rows)
    let list_x = 12.0;
    let list_w = 216.0;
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.6, rect[1] - 0.6, rect[2] + 1.2, rect[3] + 1.2],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));
        let trunc: String = item.primary.chars().take(24).collect();
        atlas.push_plain_text(
            out,
            &trunc,
            list_x + 7.0,
            y + 5.0,
            8.0,
            viewport_scale,
            [1.0, 0.97, 0.92, 1.0],
            true,
        );
    }

    // Right preview panel
    let px = 238.0;
    let py = 68.0;
    let pw = VIRTUAL_WIDTH - px - 12.0;
    let ph = 180.0;
    out.push(QuadCommand::solid_hud(
        [px - 1.0, py - 1.0, pw + 2.0, ph + 2.0],
        [0.90, 0.68, 0.36, 0.78],
    ));
    out.push(QuadCommand::solid_hud(
        [px, py, pw, ph],
        [0.05, 0.07, 0.12, 0.94],
    ));

    if let Some(tex) = preview_tex_key {
        out.push(QuadCommand::textured_hud(
            tex,
            [px + 8.0, py + 8.0, pw - 16.0, ph - 36.0],
            [1.0, 1.0, 1.0, 1.0],
        ));
    }

    // When viewing a 3D Card Album rig (`subtab_index == 0` and no 2D GIM preview), render
    // interactive turntable yaw / zoom / .fmot / .fgeo2 control pills right under the preview.
    let show_3d_controls = subtab_index == 0 && preview_tex_key.is_none();
    if show_3d_controls {
        let cap_trunc: String = preview_caption.chars().take(36).collect();
        atlas.push_plain_text(
            out,
            &cap_trunc,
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
            out.push(QuadCommand::solid_hud(
                [rect[0] - 0.5, rect[1] - 0.5, rect[2] + 1.0, rect[3] + 1.0],
                [0.95, 0.72, 0.38, 0.82],
            ));
            out.push(QuadCommand::solid_hud(rect, [0.16, 0.11, 0.10, 0.94]));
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
        atlas.push_plain_text(
            out,
            preview_caption,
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

/// Emits the live Toradora MotionPortrait Clock Mode HUD overlay (`clock.dat`), designed to
/// layer cleanly over the `cl_bg.gim.gz` backdrop and live `ogw-motionportrait` 3D/2.5D bust!
pub fn push_toradora_clock_hud_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    view: &ToradoraClockView<'_>,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    let mut hits = Vec::new();

    // Top-left digital clock card
    let card = [12.0, 12.0, 198.0, 74.0];
    out.push(QuadCommand::solid_hud(
        [card[0] - 1.0, card[1] - 1.0, card[2] + 2.0, card[3] + 2.0],
        [1.0, 0.72, 0.36, 0.92],
    ));
    out.push(QuadCommand::solid_hud(card, [0.08, 0.06, 0.10, 0.84]));
    atlas.push_plain_text(
        out,
        "TORADORA! MP CLOCK",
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
        [0.05, 0.06, 0.11, 0.84],
    ));

    let char_lbl = format!(
        "Bust ({}/{}): {}",
        view.character_index + 1,
        view.character_count.max(1),
        view.character_name
    );
    atlas.push_plain_text(
        out,
        &char_lbl,
        12.0,
        bar_y + 5.0,
        8.2,
        viewport_scale,
        [1.0, 0.95, 0.82, 1.0],
        true,
    );
    if let Some(v) = view.voice_label {
        atlas.push_plain_text(
            out,
            &format!("Voice: {v}"),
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
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.8, rect[1] - 0.8, rect[2] + 1.6, rect[3] + 1.6],
            [0.95, 0.72, 0.38, 0.86],
        ));
        out.push(QuadCommand::solid_hud(rect, [0.14, 0.10, 0.16, 0.92]));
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

/// Emits the native Settings overlay (`settings.json`) in virtual `480×272` space, returning
/// interactive row hit rects (plus Back).
pub fn push_settings_overlay_ui(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    rows: &[SettingsRowView<'_>],
    footer_note: &str,
    viewport_scale: f32,
) -> Vec<UiHitRect> {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
        [0.03, 0.04, 0.09, 0.96],
    ));
    let mut hits = Vec::new();
    push_overlay_header(
        out,
        atlas,
        "SETTINGS (settings.json)",
        "Left/Right or Click: Adjust  |  Esc: Save & Back",
        viewport_scale,
        &mut hits,
    );

    let start_y = 28.0;
    let row_h = 21.5;
    let gap = 2.5;

    for (slot, row) in rows.iter().take(9).enumerate() {
        let y = start_y + slot as f32 * (row_h + gap);
        let rect = [16.0, y, VIRTUAL_WIDTH - 32.0, row_h];
        hits.push(UiHitRect {
            index: row.index,
            rect,
        });
        let (bg, border) = if row.selected {
            ([0.14, 0.26, 0.46, 0.96], [0.60, 0.90, 1.0, 1.0])
        } else {
            ([0.07, 0.10, 0.17, 0.88], [0.36, 0.48, 0.66, 0.68])
        };
        out.push(QuadCommand::solid_hud(
            [rect[0] - 0.8, rect[1] - 0.8, rect[2] + 1.6, rect[3] + 1.6],
            border,
        ));
        out.push(QuadCommand::solid_hud(rect, bg));

        atlas.push_plain_text(
            out,
            row.label,
            rect[0] + 10.0,
            y + 5.5,
            8.4,
            viewport_scale,
            [0.95, 0.97, 1.0, 1.0],
            true,
        );

        if let Some(fill) = row.bar_fill {
            let bx = 224.0;
            let bw = 136.0;
            let by = y + 8.0;
            out.push(QuadCommand::solid_hud(
                [bx, by, bw, 5.5],
                [0.14, 0.18, 0.28, 0.95],
            ));
            out.push(QuadCommand::solid_hud(
                [bx, by, bw * fill.clamp(0.0, 1.0), 5.5],
                [0.44, 0.86, 1.0, 1.0],
            ));
            atlas.push_plain_text(
                out,
                row.value_text,
                bx + bw + 10.0,
                y + 5.5,
                8.2,
                viewport_scale,
                [0.86, 0.96, 1.0, 1.0],
                true,
            );
        } else {
            let val_trunc: String = row.value_text.chars().take(28).collect();
            atlas.push_plain_text(
                out,
                &val_trunc,
                224.0,
                y + 5.5,
                8.2,
                viewport_scale,
                [0.72, 0.96, 0.84, 1.0],
                true,
            );
        }
    }

    atlas.push_plain_text(
        out,
        footer_note,
        16.0,
        VIRTUAL_HEIGHT - 15.0,
        7.3,
        viewport_scale,
        [0.72, 0.82, 0.94, 0.90],
        true,
    );

    hits
}

fn push_overlay_header(
    out: &mut Vec<QuadCommand>,
    atlas: &mut GlyphAtlas,
    title: &str,
    subtitle: &str,
    viewport_scale: f32,
    hits: &mut Vec<UiHitRect>,
) {
    out.push(QuadCommand::solid_hud(
        [0.0, 0.0, VIRTUAL_WIDTH, 21.0],
        [0.08, 0.12, 0.22, 0.98],
    ));
    out.push(QuadCommand::solid_hud(
        [0.0, 21.0, VIRTUAL_WIDTH, 1.0],
        [0.48, 0.76, 1.0, 0.72],
    ));
    atlas.push_plain_text(
        out,
        title,
        10.0,
        5.5,
        8.8,
        viewport_scale,
        [0.82, 0.94, 1.0, 1.0],
        true,
    );
    let sub_trunc: String = subtitle.chars().take(40).collect();
    atlas.push_plain_text(
        out,
        &sub_trunc,
        164.0,
        6.2,
        7.2,
        viewport_scale,
        [0.74, 0.84, 0.95, 0.92],
        false,
    );

    // Top-right Back button (`HIT_BACK`)
    let back_rect = [VIRTUAL_WIDTH - 52.0, 3.0, 44.0, 15.0];
    hits.push(UiHitRect {
        index: HIT_BACK,
        rect: back_rect,
    });
    out.push(QuadCommand::solid_hud(
        [
            back_rect[0] - 0.6,
            back_rect[1] - 0.6,
            back_rect[2] + 1.2,
            back_rect[3] + 1.2,
        ],
        [0.58, 0.82, 1.0, 0.85],
    ));
    out.push(QuadCommand::solid_hud(back_rect, [0.12, 0.18, 0.30, 0.95]));
    atlas.push_plain_text(
        out,
        "◀ BACK",
        back_rect[0] + 6.0,
        back_rect[1] + 3.5,
        7.0,
        viewport_scale,
        [1.0, 1.0, 1.0, 1.0],
        true,
    );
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

fn format_mmss(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let m = total / 60;
    let s = total % 60;
    format!("{m:02}:{s:02}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::JapaneseFont;

    #[test]
    fn builds_title_flowchart_gallery_and_settings_overlays() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();

        let title_hits = push_title_screen_ui(
            &mut quads,
            &mut atlas,
            &TitleScreenView {
                game_title: "Oreimo Portable",
                subtitle: "ULJS-00358 • Gen 2.0",
                backdrop_tex_key: Some("tt_bg"),
                logo_tex_key: Some("sg_title_logo"),
                logo_aspect: 2.2,
                items: &[
                    TitleMenuItemView {
                        index: 0,
                        label: "New Game",
                        enabled: true,
                        selected: true,
                    },
                    TitleMenuItemView {
                        index: 1,
                        label: "Continue",
                        enabled: false,
                        selected: false,
                    },
                ],
                footer_hint: "Enter: Confirm",
            },
            2.0,
        );
        assert_eq!(title_hits.len(), 2);

        let flow_hits = push_flowchart_overlay_ui(
            &mut quads,
            &mut atlas,
            &FlowchartOverlayView {
                header_title: "ROUTE FLOWCHART",
                progress_label: "1 / 2 visited",
                nodes: &[
                    FlowchartNodeView {
                        index: 0,
                        id: "CH_000",
                        title: "俺の妹",
                        script_stem: "AKYO_0000A",
                        column: 0,
                        row: 0,
                        kind_tag: "START",
                        accent_rgb: [0.4, 0.9, 0.6],
                        unlocked: true,
                        visited: true,
                        selected: true,
                    },
                    FlowchartNodeView {
                        index: 1,
                        id: "CH_001",
                        title: "バーストする部屋",
                        script_stem: "AKYO_0010A",
                        column: 1,
                        row: 0,
                        kind_tag: "CHAPTER",
                        accent_rgb: [0.5, 0.8, 1.0],
                        unlocked: false,
                        visited: false,
                        selected: false,
                    },
                ],
                edges: &[FlowchartEdgeView {
                    from_idx: 0,
                    to_idx: 1,
                }],
                scroll_x: 0.0,
                scroll_y: 0.0,
                selected_detail_title: "俺の妹",
                selected_detail_meta: "AKYO_0000A",
                selected_unlocked: true,
            },
            2.0,
        );
        // Back + 2 nodes + Jump button
        assert_eq!(flow_hits.len(), 4);

        let mut gal_hits = push_gallery_header_ui(
            &mut quads,
            &mut atlas,
            &[("CG Gallery", true), ("Music", false)],
            "3 / 10",
            2.0,
        );
        push_cg_gallery_grid_ui(
            &mut quads,
            &mut atlas,
            &[CgCardView {
                index: 0,
                title: "CG 1",
                variant_count: 2,
                thumb_tex_key: None,
                unlocked: true,
                selected: true,
            }],
            "Page 1/1",
            2.0,
            &mut gal_hits,
        );
        assert!(gal_hits.len() >= 4);

        let set_hits = push_settings_overlay_ui(
            &mut quads,
            &mut atlas,
            &[SettingsRowView {
                index: 0,
                label: "Master Volume",
                value_text: "85%",
                bar_fill: Some(0.85),
                selected: true,
            }],
            "settings.json",
            2.0,
        );
        assert_eq!(set_hits.len(), 2);
        assert!(quads.len() > 40);
    }
}
