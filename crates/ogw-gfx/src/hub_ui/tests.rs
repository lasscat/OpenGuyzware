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

fn make_full_light_legacy_skin() -> crate::ui_skin::UiSkinSet {
    use crate::ui_skin::{slice_full_texture, UiPaletteTokens, UiSkinSet, UiTitleButtonSprites};

    let mut skin = UiSkinSet {
        skin_id: "test-light-legacy".to_string(),
        palette: UiPaletteTokens::light_anime_default(),
        title_scrim_alpha: 0.12,
        show_engine_brand_badge: false,
        title_buttons: vec![
            (
                0,
                UiTitleButtonSprites {
                    normal: slice_full_texture("skin_t_btn0_n", 160, 26),
                    selected: slice_full_texture("skin_t_btn0_s", 160, 26),
                    disabled: None,
                },
            ),
            (
                1,
                UiTitleButtonSprites {
                    normal: slice_full_texture("skin_t_btn1_n", 160, 26),
                    selected: slice_full_texture("skin_t_btn1_s", 160, 26),
                    disabled: Some(slice_full_texture("skin_t_btn1_d", 160, 26)),
                },
            ),
        ],
        title_button_frame_normal: Some(slice_full_texture("skin_t_frame_n", 172, 24)),
        title_button_frame_selected: Some(slice_full_texture("skin_t_frame_s", 172, 24)),
        title_copyright: Some(slice_full_texture("skin_t_copy", 220, 18)),
        confirm_dialog_bg: Some(slice_full_texture("skin_confirm_bg", 276, 118)),
        save_bg: Some(slice_full_texture("skin_save_bg", 480, 272)),
        load_bg: Some(slice_full_texture("skin_load_bg", 480, 272)),
        save_card_frame: Some(slice_full_texture("skin_save_card", 226, 68)),
        save_card_selected: Some(slice_full_texture("skin_save_card_sel", 226, 68)),
        settings_bg: Some(slice_full_texture("skin_settings_bg", 480, 272)),
        settings_row_normal: Some(slice_full_texture("skin_set_row_n", 440, 22)),
        settings_row_selected: Some(slice_full_texture("skin_set_row_s", 440, 22)),
        settings_slider_track: Some(slice_full_texture("skin_slider_track", 136, 6)),
        settings_slider_knob: Some(slice_full_texture("skin_slider_knob", 8, 12)),
        flowchart_bg: Some(slice_full_texture("skin_flow_bg", 480, 272)),
        flowchart_node_frame: Some(slice_full_texture("skin_flow_node", 104, 30)),
        gallery_bg: Some(slice_full_texture("skin_gal_bg", 480, 272)),
        gallery_cg_bg: Some(slice_full_texture("skin_gal_cg_bg", 480, 272)),
        gallery_thumb_frame: Some(slice_full_texture("skin_gal_thumb", 146, 62)),
        gallery_thumb_cursor: Some(slice_full_texture("skin_gal_cursor", 148, 64)),
        gallery_music_bg: Some(slice_full_texture("skin_gal_music_bg", 480, 272)),
        scrollbar_track: Some(slice_full_texture("skin_sb_track", 4, 120)),
        scrollbar_thumb: Some(slice_full_texture("skin_sb_thumb", 4, 24)),
        ..UiSkinSet::default()
    };
    for i in 0..5 {
        skin.gen3_sns_banners[i] =
            Some(slice_full_texture(format!("skin_sns_banner_{i}"), 440, 24));
    }
    skin
}

fn has_cached_key(quads: &[QuadCommand], key: &str) -> bool {
    quads.iter().any(|q| match &q.texture {
        crate::compositor::TextureRef::Cached(k) => k == key,
        _ => false,
    })
}

fn has_any_skin_tex(quads: &[QuadCommand]) -> bool {
    quads.iter().any(|q| match &q.texture {
        crate::compositor::TextureRef::Cached(k) => k.starts_with("skin_"),
        _ => false,
    })
}

fn assert_clean_layout(label: &str, quads: &[QuadCommand], hits: &[UiHitRect]) {
    let flags = crate::frame_qa::lint_ui_layout(quads, hits);
    assert!(
        flags.is_empty(),
        "expected 0 layout lint flags for {label}, got {flags:?}"
    );
}

#[test]
fn all_hub_ui_styled_screens_lint_clean_and_use_skin_textures_only_in_legacy_mode() {
    use crate::ui_skin::{UiPaletteTokens, UiRenderStyle, UiSkinSet};

    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let skin = make_full_light_legacy_skin();
    let fallback_skin = UiSkinSet {
        skin_id: "test-empty-fallback".to_string(),
        palette: UiPaletteTokens::warm_parchment_default(),
        show_engine_brand_badge: false,
        title_scrim_alpha: 0.0,
        ..UiSkinSet::default()
    };
    let modern = UiRenderStyle::modern();
    let legacy = UiRenderStyle::legacy(Some(&skin));
    let legacy_fallback = UiRenderStyle::legacy(Some(&fallback_skin));

    // 1. Title screen (8 items: 2 native sprite buttons + 6 frame-styled extras + disabled fallback)
    let title_items = [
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
        TitleMenuItemView {
            index: 2,
            label: "Load",
            enabled: true,
            selected: false,
        },
        TitleMenuItemView {
            index: 3,
            label: "Extras",
            enabled: true,
            selected: false,
        },
        TitleMenuItemView {
            index: 4,
            label: "Settings",
            enabled: true,
            selected: false,
        },
        TitleMenuItemView {
            index: 5,
            label: "Flowchart",
            enabled: true,
            selected: false,
        },
        TitleMenuItemView {
            index: 6,
            label: "Disc Switch",
            enabled: true,
            selected: false,
        },
        TitleMenuItemView {
            index: 7,
            label: "Game Library",
            enabled: true,
            selected: false,
        },
    ];
    let title_view = TitleScreenView {
        game_title: "Sample Visual Novel",
        subtitle: "TEST-00001 • Gen 2.1",
        backdrop_tex_key: Some("explicit_title_bg"),
        logo_tex_key: Some("explicit_title_logo"),
        logo_aspect: 2.2,
        items: &title_items,
        footer_hint: "Up/Down: Select | Enter: Confirm",
    };

    for (mode_name, style, expect_skin) in [
        ("title/modern", modern, false),
        ("title/legacy", legacy, true),
        ("title/legacy_fallback", legacy_fallback, false),
    ] {
        let mut q = Vec::new();
        let h = push_title_screen_ui_styled(&mut q, &mut atlas, &title_view, 2.0, &style);
        assert_eq!(h.len(), 8);
        assert_eq!(has_any_skin_tex(&q), expect_skin, "{mode_name}");
        assert_clean_layout(mode_name, &q, &h);
        if expect_skin {
            assert!(has_cached_key(&q, "skin_t_btn0_s"));
            assert!(has_cached_key(&q, "skin_t_btn1_d"));
            assert!(has_cached_key(&q, "skin_t_frame_n"));
            assert!(has_cached_key(&q, "skin_t_copy"));
            assert!(has_cached_key(&q, "explicit_title_bg"));
            assert!(has_cached_key(&q, "explicit_title_logo"));
            // Brand badge suppressed in Legacy mode (count glyph quads in brand badge area y=12..22, x=20..120)
            let has_badge_bg = q.iter().any(|qc| qc.rect == [15.0, 10.0, 176.0, 17.5]);
            assert!(!has_badge_bg, "Legacy title must hide OPENGUYZWARE badge");
        } else if mode_name == "title/modern" {
            assert!(q.iter().any(|qc| qc.rect == [15.0, 10.0, 176.0, 17.5]));
        }
    }

    // 2. Confirm dialog
    let confirm_view = ConfirmDialogView {
        title: "Overwrite Save?",
        message: "Replace existing progress in Slot 2?",
        confirm_label: "Confirm",
        cancel_label: "Cancel",
        selected_confirm: true,
        destructive: false,
    };
    for (mode_name, style, expect_skin) in [
        ("confirm/modern", modern, false),
        ("confirm/legacy", legacy, true),
        ("confirm/legacy_fallback", legacy_fallback, false),
    ] {
        let mut q = Vec::new();
        let h = push_confirm_dialog_ui_styled(&mut q, &mut atlas, &confirm_view, 2.0, &style);
        assert_eq!(h.len(), 2);
        assert_eq!(has_any_skin_tex(&q), expect_skin, "{mode_name}");
        if expect_skin {
            assert!(has_cached_key(&q, "skin_confirm_bg"));
        }
        assert_clean_layout(mode_name, &q, &h);
    }

    // 3. Save/Load overlay (both Save and Load modes with thumbnails, delete pill, and pagination)
    let save_rows = [
        LoadSlotRowView {
            index: 0,
            label: "Slot 1",
            summary: "Chapter 1",
            disc_id: "TEST-00001",
            chapter_title: "Opening",
            play_time: "00:15:00",
            dialogue_preview: "A short synthetic preview line.",
            thumb_tex_key: Some("explicit_thumb_0"),
            populated: true,
            selected: true,
        },
        LoadSlotRowView {
            index: 1,
            label: "Slot 2",
            summary: "",
            disc_id: "",
            chapter_title: "",
            play_time: "",
            dialogue_preview: "",
            thumb_tex_key: None,
            populated: false,
            selected: false,
        },
    ];
    let save_extras = [
        SaveSlotCardExtras {
            saved_at_label: "2026-12-25 18:00",
            allow_delete: true,
        },
        SaveSlotCardExtras::default(),
    ];
    for is_save in [true, false] {
        for (tag, style, expect_skin) in [
            ("modern", modern, false),
            ("legacy", legacy, true),
            ("legacy_fallback", legacy_fallback, false),
        ] {
            let label = format!("save_load/{}/{tag}", if is_save { "save" } else { "load" });
            let mut q = Vec::new();
            let h = push_save_load_slot_overlay_styled(
                &mut q,
                &mut atlas,
                is_save,
                true,
                &save_rows,
                &save_extras,
                0,
                3,
                2.0,
                &style,
            );
            assert_eq!(has_any_skin_tex(&q), expect_skin, "{label}");
            if expect_skin {
                assert!(has_cached_key(
                    &q,
                    if is_save {
                        "skin_save_bg"
                    } else {
                        "skin_load_bg"
                    }
                ));
                assert!(has_cached_key(&q, "skin_save_card_sel"));
                assert!(has_cached_key(&q, "skin_save_card"));
                assert!(has_cached_key(&q, "explicit_thumb_0"));
            }
            let del_pos = h
                .iter()
                .position(|r| r.index == HIT_DELETE_BASE)
                .expect("delete pill missing");
            let card_pos = h.iter().position(|r| r.index == 0).expect("card 0 missing");
            assert!(del_pos < card_pos);
            assert_clean_layout(&label, &q, &h);
        }
    }

    // 4. Settings overlay (15 rows with scroll + sliders)
    let set_rows: Vec<SettingsRowView<'_>> = (0..15)
        .map(|i| SettingsRowView {
            index: i,
            label: if i == 14 {
                "In-Game UI Mode"
            } else {
                "Setting Row"
            },
            value_text: if i == 14 {
                "Legacy (Native)"
            } else if i % 2 == 0 {
                "75%"
            } else {
                "ON"
            },
            bar_fill: (i % 2 == 0 && i != 14).then_some(0.75),
            selected: i == 14,
        })
        .collect();
    for (mode_name, style, expect_skin) in [
        ("settings/modern", modern, false),
        ("settings/legacy", legacy, true),
        ("settings/legacy_fallback", legacy_fallback, false),
    ] {
        let mut q = Vec::new();
        let h = push_settings_overlay_ui_styled(
            &mut q,
            &mut atlas,
            &set_rows,
            "settings.json",
            2.0,
            &style,
        );
        assert_eq!(has_any_skin_tex(&q), expect_skin, "{mode_name}");
        assert!(h.iter().any(|r| r.index == 14));
        if expect_skin {
            assert!(has_cached_key(&q, "skin_settings_bg"));
            assert!(has_cached_key(&q, "skin_set_row_s"));
            assert!(has_cached_key(&q, "skin_set_row_n"));
            assert!(has_cached_key(&q, "skin_slider_track"));
            assert!(has_cached_key(&q, "skin_slider_knob"));
            assert!(has_cached_key(&q, "skin_sb_track"));
            assert!(has_cached_key(&q, "skin_sb_thumb"));
        }
        assert_clean_layout(mode_name, &q, &h);
    }

    // 5. Flowchart overlay (scrollable in both axes)
    let flow_nodes: Vec<FlowchartNodeView<'_>> = (0..6)
        .flat_map(|row| {
            (0..5).map(move |col| FlowchartNodeView {
                index: row * 5 + col,
                id: "N0",
                title: "Branch Node",
                script_stem: "S00",
                column: col,
                row,
                kind_tag: "CHAPTER",
                accent_rgb: [0.3, 0.7, 0.9],
                unlocked: col < 3,
                visited: col < 2,
                selected: row == 0 && col == 0,
            })
        })
        .collect();
    let flow_edges = [FlowchartEdgeView {
        from_idx: 0,
        to_idx: 1,
    }];
    let flow_view = FlowchartOverlayView {
        header_title: "ROUTE FLOWCHART",
        progress_label: "2 / 30",
        nodes: &flow_nodes,
        edges: &flow_edges,
        scroll_x: 0.0,
        scroll_y: 0.0,
        selected_detail_title: "Branch Node",
        selected_detail_meta: "S00",
        selected_unlocked: true,
    };
    for (mode_name, style, expect_skin) in [
        ("flowchart/modern", modern, false),
        ("flowchart/legacy", legacy, true),
        ("flowchart/legacy_fallback", legacy_fallback, false),
    ] {
        let mut q = Vec::new();
        let h = push_flowchart_overlay_ui_styled(&mut q, &mut atlas, &flow_view, 2.0, &style);
        assert_eq!(has_any_skin_tex(&q), expect_skin, "{mode_name}");
        if expect_skin {
            assert!(has_cached_key(&q, "skin_flow_bg"));
            assert!(has_cached_key(&q, "skin_flow_node"));
            assert!(has_cached_key(&q, "skin_sb_track"));
            assert!(has_cached_key(&q, "skin_sb_thumb"));
        }
        assert_clean_layout(mode_name, &q, &h);
    }

    // 6. Gallery Header + CG Grid (9 cards) + CG Fullscreen + Music + Movies + Toradora Extras/Clock
    let gal_tabs = [
        ("CG Gallery", true),
        ("Music & Cast", false),
        ("Movie Theater", false),
        ("Free Photo", false),
        ("SNS Timeline", false),
    ];
    let cg_cards: Vec<CgCardView<'_>> = (0..9)
        .map(|i| CgCardView {
            index: i,
            title: "CG Entry",
            variant_count: if i == 0 { 3 } else { 1 },
            thumb_tex_key: (i == 0).then_some("explicit_cg_thumb"),
            unlocked: i < 6,
            selected: i == 0,
        })
        .collect();
    let list_items: Vec<GalleryListItemView<'_>> = (0..10)
        .map(|i| GalleryListItemView {
            index: i,
            primary: "Sample Track",
            secondary: "Bank A",
            unlocked: i < 8,
            selected: i == 0,
            active: i == 1,
        })
        .collect();
    let deck = MusicDeckView {
        showing_commentary: false,
        has_commentary: true,
        now_playing_title: Some("Sample Track"),
        now_playing_bank: Some("BGM"),
        is_playing: true,
        is_paused: false,
        loop_enabled: true,
        elapsed_secs: 42.0,
        duration_secs: 180.0,
    };

    for (tag, style, expect_skin) in [
        ("modern", modern, false),
        ("legacy", legacy, true),
        ("legacy_fallback", legacy_fallback, false),
    ] {
        // CG Grid
        let mut q = Vec::new();
        let mut h =
            push_gallery_header_ui_styled(&mut q, &mut atlas, &gal_tabs, "6 / 9", 2.0, &style);
        push_cg_gallery_grid_ui_styled(
            &mut q, &mut atlas, &cg_cards, "Page 1/1", 2.0, &mut h, &style,
        );
        assert_eq!(has_any_skin_tex(&q), expect_skin, "gallery_cg/{tag}");
        if expect_skin {
            assert!(has_cached_key(&q, "skin_gal_bg"));
            assert!(has_cached_key(&q, "skin_gal_cg_bg"));
            assert!(has_cached_key(&q, "skin_gal_thumb"));
            assert!(has_cached_key(&q, "skin_gal_cursor"));
            assert!(has_cached_key(&q, "explicit_cg_thumb"));
        }
        assert_clean_layout(&format!("gallery_cg/{tag}"), &q, &h);

        // CG Fullscreen
        let mut q_fs = Vec::new();
        push_cg_fullscreen_ui_styled(
            &mut q_fs,
            &mut atlas,
            &CgFullscreenView {
                title: "CG Entry",
                tex_key: Some("explicit_cg_full"),
                variant_index: 0,
                variant_count: 3,
                has_linked_audio: true,
            },
            2.0,
            &style,
        );
        assert!(has_cached_key(&q_fs, "explicit_cg_full"));
        assert!(!has_any_skin_tex(&q_fs));
        assert_clean_layout(&format!("gallery_cg_fs/{tag}"), &q_fs, &[]);

        // Music Gallery
        let mut q_mu = Vec::new();
        let mut h_mu =
            push_gallery_header_ui_styled(&mut q_mu, &mut atlas, &gal_tabs, "Music", 2.0, &style);
        push_music_gallery_ui_styled(
            &mut q_mu,
            &mut atlas,
            &list_items,
            &deck,
            2.0,
            &mut h_mu,
            &style,
        );
        assert_eq!(has_any_skin_tex(&q_mu), expect_skin, "gallery_music/{tag}");
        if expect_skin {
            assert!(has_cached_key(&q_mu, "skin_gal_music_bg"));
            assert!(has_cached_key(&q_mu, "skin_sb_track"));
            assert!(has_cached_key(&q_mu, "skin_sb_thumb"));
        }
        assert_clean_layout(&format!("gallery_music/{tag}"), &q_mu, &h_mu);

        // Movie Theater
        let mut q_mv = Vec::new();
        let mut h_mv =
            push_gallery_header_ui_styled(&mut q_mv, &mut atlas, &gal_tabs, "Movies", 2.0, &style);
        push_movie_theater_ui_styled(&mut q_mv, &mut atlas, &list_items, 2.0, &mut h_mv, &style);
        assert_eq!(has_any_skin_tex(&q_mv), expect_skin, "gallery_movies/{tag}");
        assert_clean_layout(&format!("gallery_movies/{tag}"), &q_mv, &h_mv);

        // Toradora Extras List
        let mut q_ex = Vec::new();
        let mut h_ex =
            push_gallery_header_ui_styled(&mut q_ex, &mut atlas, &gal_tabs, "Extras", 2.0, &style);
        push_toradora_extras_list_ui_styled(
            &mut q_ex,
            &mut atlas,
            0,
            &list_items,
            None,
            "Preview Caption",
            0.65,
            2.0,
            &mut h_ex,
            &style,
        );
        assert_eq!(
            has_any_skin_tex(&q_ex),
            expect_skin,
            "toradora_extras/{tag}"
        );
        assert_clean_layout(&format!("toradora_extras/{tag}"), &q_ex, &h_ex);

        // Toradora Clock HUD
        let mut q_ck = Vec::new();
        let h_ck = push_toradora_clock_hud_ui_styled(
            &mut q_ck,
            &mut atlas,
            &ToradoraClockView {
                bg_tex_key: None,
                time_hms: "12:34:56",
                date_ymd: "2026/12/25",
                character_name: "Sample Heroine",
                character_index: 0,
                character_count: 3,
                voice_label: Some("Greeting"),
                voice_rms: 0.5,
            },
            2.0,
            &style,
        );
        assert!(!has_any_skin_tex(&q_ck));
        assert_clean_layout(&format!("toradora_clock/{tag}"), &q_ck, &h_ck);

        // 7. Gen 3.0 Free Photo Studio (HUD visible + HUD hidden)
        for hud_hidden in [false, true] {
            let mut q_fp = Vec::new();
            let mut h_fp = push_gallery_header_overlay_ui_styled(
                &mut q_fp, &mut atlas, &gal_tabs, "Gen 3.0", 2.0, &style,
            );
            push_gen3_free_photo_ui_styled(
                &mut q_fp,
                &mut atlas,
                &Gen3FreePhotoHudView {
                    costume_label: "Uniform",
                    heroine_label: "Heroine A",
                    costume_index: 0,
                    costume_count: 3,
                    stage_label: "Room",
                    stage_index: 0,
                    stage_count: 2,
                    motion_label: "IDLE",
                    motion_index: 0,
                    motion_count: 4,
                    expression_label: "Smile",
                    expression_index: 0,
                    expression_count: 6,
                    accessory_label: "None",
                    accessory_index: 0,
                    accessory_count: 4,
                    yaw_deg: 15.0,
                    pitch_deg: 0.0,
                    zoom_distance: 7.0,
                    auto_turntable: true,
                    hud_hidden,
                    focused_row: 0,
                    has_stage_3d: true,
                    has_actor_3d: true,
                },
                2.0,
                &mut h_fp,
                &style,
            );
            assert!(!has_any_skin_tex(&q_fp));
            assert_clean_layout(&format!("gen3_free_photo/{hud_hidden}/{tag}"), &q_fp, &h_fp);
        }

        // 8. Gen 3.0 SNS Timeline Browser (route index 2 selected -> banner 2 rendered in Legacy)
        let sns_routes = [
            Gen3SnsRouteTabView {
                index: 0,
                label: "Route A",
                post_count: 10,
                selected: false,
            },
            Gen3SnsRouteTabView {
                index: 2,
                label: "Route C",
                post_count: 6,
                selected: true,
            },
        ];
        let tags = vec!["M5".to_string(), "Event".to_string()];
        let badges = vec!["B-Event".to_string()];
        let sns_posts = [Gen3SnsPostCardView {
            index: 0,
            kind_badge: "POST",
            speaker_name: "Heroine C",
            speaker_monogram: "HC",
            accent_rgb: [0.85, 0.35, 0.65],
            avatar_tex_key: Some("explicit_avatar"),
            body_text: "Synthetic SNS post checking light card typography and banner layout.",
            thread_id: "TH_2_0",
            meta_tags: &tags,
        }];
        let mut q_sns = Vec::new();
        let mut h_sns =
            push_gallery_header_ui_styled(&mut q_sns, &mut atlas, &gal_tabs, "SNS", 2.0, &style);
        push_gen3_sns_browser_ui_styled(
            &mut q_sns,
            &mut atlas,
            &Gen3SnsBrowserView {
                routes: &sns_routes,
                posts: &sns_posts,
                scroll_index: 0,
                total_posts_in_route: 1,
                filter_index: 0,
                filter_counts: [6, 2, 1, 1],
                schedule_summary: "Schedule: 1",
                event_badges: &badges,
            },
            2.0,
            &mut h_sns,
            &style,
        );
        assert_eq!(has_any_skin_tex(&q_sns), expect_skin, "gen3_sns/{tag}");
        if expect_skin {
            assert!(has_cached_key(&q_sns, "skin_sns_banner_2"));
            assert!(has_cached_key(&q_sns, "skin_sb_track"));
            assert!(has_cached_key(&q_sns, "skin_sb_thumb"));
        } else {
            assert!(!has_cached_key(&q_sns, "skin_sns_banner_2"));
        }
        assert!(has_cached_key(&q_sns, "explicit_avatar"));
        assert_clean_layout(&format!("gen3_sns/{tag}"), &q_sns, &h_sns);
    }
}
