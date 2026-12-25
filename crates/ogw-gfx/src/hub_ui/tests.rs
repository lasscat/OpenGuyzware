use super::*;
use crate::compositor::{VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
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

#[test]
fn long_title_wraps_across_two_lines_without_hard_mid_word_truncation() {
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();
    let long_title = "Chronicles of the Very Long Visual Novel Portable Edition";
    let hits = push_title_screen_ui(
        &mut quads,
        &mut atlas,
        &TitleScreenView {
            game_title: long_title,
            subtitle: "DEMO-00001",
            backdrop_tex_key: Some("bg"),
            logo_tex_key: None,
            logo_aspect: 2.0,
            items: &[TitleMenuItemView {
                index: 0,
                label: "Start",
                enabled: true,
                selected: true,
            }],
            footer_hint: "Enter: Confirm",
        },
        2.0,
    );
    assert_eq!(hits.len(), 1);
    // Bottom-right card spans x in [212..470]; footer starts at 256.
    // Verify two distinct glyph Y rows exist inside the title card (y in [205..238]).
    let mut row_ys: Vec<i32> = quads
        .iter()
        .filter(|q| {
            matches!(q.texture, crate::compositor::TextureRef::GlyphAtlas)
                && q.rect[0] >= 218.0
                && q.rect[1] >= 200.0
                && q.rect[1] < 236.0
        })
        .map(|q| (q.rect[1] * 2.0).round() as i32)
        .collect();
    row_ys.sort();
    row_ys.dedup();
    assert!(
        row_ys.len() >= 2,
        "expected wrapped 2-line title inside card, found Y rows: {row_ys:?}"
    );
}

#[test]
fn confirm_dialog_and_save_slot_v2_return_expected_hit_rects() {
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();

    let confirm_hits = push_confirm_dialog_ui(
        &mut quads,
        &mut atlas,
        &ConfirmDialogView {
            title: "Delete Save?",
            message: "This will permanently remove slot 1.",
            confirm_label: "Delete",
            cancel_label: "Cancel",
            selected_confirm: false,
            destructive: true,
        },
        2.0,
    );
    assert_eq!(confirm_hits.len(), 2);
    assert_eq!(confirm_hits[0].index, HIT_CONFIRM_CANCEL);
    assert_eq!(confirm_hits[1].index, HIT_CONFIRM_OK);

    let rows = [LoadSlotRowView {
        index: 3,
        label: "Slot 3",
        summary: "Chapter 1",
        disc_id: "DEMO-00001",
        chapter_title: "Prologue",
        play_time: "00:12:34",
        dialogue_preview: "A sample preview line for save slot rendering.",
        thumb_tex_key: None,
        populated: true,
        selected: true,
    }];
    let extras = [SaveSlotCardExtras {
        saved_at_label: "2026-12-25 12:30",
        allow_delete: true,
    }];
    let slot_hits = push_save_load_slot_overlay_v2(
        &mut quads, &mut atlas, false, true, &rows, &extras, 0, 3, 2.0,
    );
    // Back + Toggle + Delete + Card + Prev + Next = 6
    assert!(slot_hits.iter().any(|h| h.index == HIT_DELETE_BASE + 3));
    assert!(slot_hits.iter().any(|h| h.index == 3));
    let del_pos = slot_hits
        .iter()
        .position(|h| h.index == HIT_DELETE_BASE + 3)
        .unwrap();
    let card_pos = slot_hits.iter().position(|h| h.index == 3).unwrap();
    assert!(
        del_pos < card_pos,
        "delete hit rect must precede card rect for forward hit-testing"
    );
    assert_eq!(SETTINGS_SLIDER_X, 224.0);
    assert_eq!(SETTINGS_SLIDER_W, 136.0);

    // Settings overlay windows 14 rows cleanly around selection without overflowing footer.
    let labels = [
        "R0", "R1", "R2", "R3", "R4", "R5", "R6", "R7", "R8", "R9", "R10", "R11", "R12", "R13",
    ];
    let srows: Vec<SettingsRowView<'_>> = labels
        .iter()
        .enumerate()
        .map(|(i, &lbl)| SettingsRowView {
            index: i,
            label: lbl,
            value_text: "ON",
            bar_fill: None,
            selected: i == 13,
        })
        .collect();
    let sh = push_settings_overlay_ui(&mut quads, &mut atlas, &srows, "Settings auto-saved", 2.0);
    assert!(sh.iter().any(|h| h.index == 13));
    assert!(!sh.iter().any(|h| h.index == 0));
    let row13 = sh.iter().find(|h| h.index == 13).unwrap();
    assert!(
        row13.rect[1] + row13.rect[3] <= VIRTUAL_HEIGHT - 19.0,
        "last visible settings row must stay above footer bar"
    );
}

#[test]
fn flowchart_rightmost_column_and_connectors_clear_vertical_scrollbar() {
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();
    let nodes: Vec<FlowchartNodeView<'_>> = (0..6)
        .flat_map(|row| {
            (0..5).map(move |col| FlowchartNodeView {
                index: row * 5 + col,
                id: "CH_00",
                title: "A Long Chapter Title That Must Clamp",
                script_stem: "S000",
                column: col,
                row,
                kind_tag: "CHAPTER",
                accent_rgb: [0.5, 0.8, 1.0],
                unlocked: true,
                visited: true,
                selected: row == 0 && col == 3,
            })
        })
        .collect();
    let edges: Vec<FlowchartEdgeView> = (0..4)
        .map(|col| FlowchartEdgeView {
            from_idx: col,
            to_idx: col + 1,
        })
        .collect();
    let hits = push_flowchart_overlay_ui(
        &mut quads,
        &mut atlas,
        &FlowchartOverlayView {
            header_title: "ROUTE FLOWCHART",
            progress_label: "1 / 30",
            nodes: &nodes,
            edges: &edges,
            scroll_x: 0.0,
            scroll_y: 0.0,
            selected_detail_title: "Detail",
            selected_detail_meta: "Meta",
            selected_unlocked: true,
        },
        2.0,
    );
    // Column 4 starts at x = 20 + 4*124 = 516 (offscreen), so only cols 0..=3 appear in hits.
    assert!(hits
        .iter()
        .filter(|h| h.index < 30)
        .all(|h| h.rect[0] + h.rect[2] <= 462.0));
    assert!(hits
        .iter()
        .filter(|h| h.index < 30)
        .all(|h| h.rect[1] + h.rect[3] <= 214.0));
    // No card border or text inside the graph canvas vertical band (y in 26..214) crosses x = 462.0
    // (except the scrollbar itself at x = 468.0).
    for q in &quads {
        let [x, y, w, h] = q.rect;
        if (26.0..214.0).contains(&y) && h < 190.0 {
            let is_scrollbar = (x - 468.0).abs() < 0.01 && (w - 3.0).abs() < 0.01;
            if !is_scrollbar {
                assert!(
                    x + w <= 462.01,
                    "flowchart quad crossed canvas_right (462.0): rect={:?}",
                    q.rect
                );
            }
        }
    }
}

#[test]
fn disabled_title_buttons_have_readable_contrast() {
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();
    push_title_screen_ui(
        &mut quads,
        &mut atlas,
        &TitleScreenView {
            game_title: "Demo",
            subtitle: "DEMO-00001",
            backdrop_tex_key: Some("bg"),
            logo_tex_key: None,
            logo_aspect: 2.0,
            items: &[TitleMenuItemView {
                index: 0,
                label: "Continue",
                enabled: false,
                selected: false,
            }],
            footer_hint: "Enter",
        },
        2.0,
    );
    assert!(quads.iter().any(|q| q.color == [0.06, 0.08, 0.13, 0.64]));
    assert!(quads.iter().any(|q| q.color == [0.34, 0.40, 0.50, 0.55]));
    assert!(quads.iter().any(|q| q.color == [0.64, 0.70, 0.80, 0.92]));
}

#[test]
fn gen3_free_photo_and_sns_browser_emit_expected_hits_and_fit_480x272() {
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();
    let tabs = [
        ("CG Gallery", false),
        ("Music & Cast", false),
        ("Movie Theater", false),
        ("Free Photo", true),
        ("SNS Timeline", false),
    ];
    let mut fp_hits = push_gallery_header_overlay_ui(&mut quads, &mut atlas, &tabs, "Gen 3.0", 2.0);
    assert!(fp_hits
        .iter()
        .filter(|h| h.index >= HIT_TAB_BASE && h.index < HIT_SUBTAB_BASE)
        .all(|h| h.rect[0] + h.rect[2] <= VIRTUAL_WIDTH));

    push_gen3_free_photo_ui(
        &mut quads,
        &mut atlas,
        &Gen3FreePhotoHudView {
            costume_label: "School Uniform",
            heroine_label: "Kirino",
            costume_index: 0,
            costume_count: 3,
            stage_label: "Classroom",
            stage_index: 0,
            stage_count: 2,
            motion_label: "IDLE_A",
            motion_index: 0,
            motion_count: 4,
            expression_label: "Smile",
            expression_index: 1,
            expression_count: 8,
            accessory_label: "None",
            accessory_index: 0,
            accessory_count: 15,
            yaw_deg: 24.0,
            pitch_deg: 2.0,
            zoom_distance: 8.0,
            auto_turntable: false,
            hud_hidden: false,
            focused_row: 0,
            has_stage_3d: true,
            has_actor_3d: true,
        },
        2.0,
        &mut fp_hits,
    );
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_A));
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_M));
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_O));
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_P));
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_Q));
    assert!(fp_hits.iter().any(|h| h.index == HIT_ACTION_R));
    assert!(fp_hits
        .iter()
        .filter(|h| h.index >= HIT_ACTION_I && h.index <= HIT_ACTION_P)
        .all(|h| h.rect[0] + h.rect[2] <= VIRTUAL_WIDTH - 8.0));

    // Hide HUD photo mode emits only the faint SHOW HUD restore pill
    let mut hidden_hits = Vec::new();
    let mut hidden_quads = Vec::new();
    push_gen3_free_photo_ui(
        &mut hidden_quads,
        &mut atlas,
        &Gen3FreePhotoHudView {
            costume_label: "School Uniform",
            heroine_label: "Kirino",
            costume_index: 0,
            costume_count: 3,
            stage_label: "Classroom",
            stage_index: 0,
            stage_count: 2,
            motion_label: "IDLE_A",
            motion_index: 0,
            motion_count: 4,
            expression_label: "Smile",
            expression_index: 1,
            expression_count: 8,
            accessory_label: "None",
            accessory_index: 0,
            accessory_count: 15,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            zoom_distance: 8.0,
            auto_turntable: false,
            hud_hidden: true,
            focused_row: 0,
            has_stage_3d: true,
            has_actor_3d: true,
        },
        2.0,
        &mut hidden_hits,
    );
    assert_eq!(hidden_hits.len(), 1);
    assert_eq!(hidden_hits[0].index, HIT_ACTION_M);

    // SNS Timeline Browser
    let mut sns_hits = Vec::new();
    let mut sns_quads = Vec::new();
    let routes = [
        Gen3SnsRouteTabView {
            index: 0,
            label: "Kirino",
            post_count: 10,
            selected: true,
        },
        Gen3SnsRouteTabView {
            index: 1,
            label: "Kuroneko",
            post_count: 8,
            selected: false,
        },
    ];
    let tags = vec!["M4".to_string(), "B 4/1-4/15".to_string()];
    let badges = vec!["B 4/1-4/15".to_string()];
    let posts = [Gen3SnsPostCardView {
        index: 0,
        kind_badge: "SELECT",
        speaker_name: "Kirino",
        speaker_monogram: "KI",
        accent_rgb: [0.98, 0.56, 0.24],
        avatar_tex_key: None,
        body_text: "Synthetic multi-word test post verifying clean wrapping across the SNS timeline card layout.",
        thread_id: "TH_0_0",
        meta_tags: &tags,
    }];
    push_gen3_sns_browser_ui(
        &mut sns_quads,
        &mut atlas,
        &Gen3SnsBrowserView {
            routes: &routes,
            posts: &posts,
            scroll_index: 0,
            total_posts_in_route: 1,
            filter_index: 1,
            filter_counts: [10, 6, 2, 1],
            schedule_summary: "Schedule: 2 | B-Events: 1 | SA-Events: 0",
            event_badges: &badges,
        },
        2.0,
        &mut sns_hits,
    );
    assert!(sns_hits.iter().any(|h| h.index == HIT_SUBTAB_BASE));
    assert!(sns_hits.iter().any(|h| h.index == HIT_SUBTAB_BASE + 1));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_A));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_B));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_C));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_D));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_E));
    assert!(sns_hits.iter().any(|h| h.index == HIT_ACTION_F));
    // Ensure filter pills and schedule strip stay strictly within 480×272 without overlap
    let last_filter = sns_hits.iter().find(|h| h.index == HIT_ACTION_F).unwrap();
    assert!(last_filter.rect[0] + last_filter.rect[2] <= VIRTUAL_WIDTH - 100.0);
}
