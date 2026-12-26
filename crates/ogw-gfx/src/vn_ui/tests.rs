use ogw_script::DialogueLine;

use super::debug::inspector_text;
use super::*;
use crate::compositor::{QuadCommand, TextureRef, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, JapaneseFont};
use crate::{lint_ui_layout, TextRenderOptions};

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
    push_movie_loading_ui(&mut quads, &mut atlas, "op.usm", 2.0);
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
            header_y: None,
            max_bottom_y: None,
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
            matches!(q.texture, TextureRef::GlyphAtlas) && q.rect[1] >= 197.0 && q.rect[0] < 440.0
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
            dialogue_guide_rects: Some(([12.0, 188.0, 456.0, 76.0], [16.0, 170.0, 130.0, 16.0])),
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
            dialogue_guide_rects: None,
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
            dialogue_guide_rects: Some(([4.0, 170.0, 472.0, 98.0], [18.0, 176.5, 112.0, 15.0])),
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

#[test]
fn toradora_map_select_trigger_scene_passes_layout_lint() {
    use crate::frame_qa::lint_ui_layout;

    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let mut quads = Vec::new();
    let events = [ToradoraMapEventView {
        index: 0,
        zone: "駅前",
        label: "大河との遭遇イベントがとても長い名前",
        x: 470,
        y: 10,
        in_current_zone: true,
        is_jump: false,
        selected: true,
    }];
    let hits = push_toradora_map_select_ui(
        &mut quads,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "駅前",
            trigger_scene_title: Some("放課後の待ち合わせ"),
            trigger_scene_actors: "竜児 / 大河",
            events: &events,
        },
        2.0,
    );

    assert!(!quads.is_empty());
    assert_eq!(
        hits,
        vec![UiHitRect {
            index: 0,
            rect: [44.0, 208.0, 392.0, 52.0],
        }]
    );
    let flags = lint_ui_layout(&quads, &hits);
    assert!(flags.is_empty(), "unexpected QA flags: {flags:?}");

    // Also verify trigger scene without events or actors passes cleanly.
    let mut quads_empty = Vec::new();
    let hits_empty = push_toradora_map_select_ui(
        &mut quads_empty,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "",
            trigger_scene_title: Some("イントロイベント"),
            trigger_scene_actors: "",
            events: &[],
        },
        2.0,
    );
    assert_eq!(hits_empty.len(), 1);
    let empty_flags = lint_ui_layout(&quads_empty, &hits_empty);
    assert!(
        empty_flags.is_empty(),
        "unexpected QA flags: {empty_flags:?}"
    );
}

#[test]
fn toradora_map_select_exploration_modes_pass_layout_lint() {
    use crate::frame_qa::lint_ui_layout;

    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());

    // 1 event
    let one_event = [ToradoraMapEventView {
        index: 0,
        zone: "学校",
        label: "教室へ行く",
        x: 120,
        y: 160,
        in_current_zone: true,
        is_jump: false,
        selected: true,
    }];
    let mut q1 = Vec::new();
    let h1 = push_toradora_map_select_ui(
        &mut q1,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "学校",
            trigger_scene_title: None,
            trigger_scene_actors: "",
            events: &one_event,
        },
        2.0,
    );
    assert_eq!(h1.len(), 2, "expected 1 card hit + 1 disjoint pin hit");
    let f1 = lint_ui_layout(&q1, &h1);
    assert!(f1.is_empty(), "1-event QA flags: {f1:?}");

    // 5 events including co-located pins in the same zone and out-of-bounds CSV coordinates
    let five_events = [
        ToradoraMapEventView {
            index: 0,
            zone: "商店街",
            label: "大河",
            x: 160,
            y: 140,
            in_current_zone: true,
            is_jump: false,
            selected: false,
        },
        ToradoraMapEventView {
            index: 1,
            zone: "商店街",
            label: "みのりん",
            x: 160,
            y: 140,
            in_current_zone: true,
            is_jump: false,
            selected: true,
        },
        ToradoraMapEventView {
            index: 2,
            zone: "商店街",
            label: "駅前へ移動",
            x: 475,
            y: 270,
            in_current_zone: true,
            is_jump: true,
            selected: false,
        },
        ToradoraMapEventView {
            index: 3,
            zone: "住宅街",
            label: "北村",
            x: -20,
            y: 0,
            in_current_zone: true,
            is_jump: false,
            selected: false,
        },
        ToradoraMapEventView {
            index: 4,
            zone: "",
            label: "別の場所のイベント",
            x: 240,
            y: 120,
            in_current_zone: false,
            is_jump: true,
            selected: false,
        },
    ];
    let mut q5 = Vec::new();
    let h5 = push_toradora_map_select_ui(
        &mut q5,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "商店街",
            trigger_scene_title: None,
            trigger_scene_actors: "",
            events: &five_events,
        },
        2.0,
    );
    // 5 cards + 3 disjoint pins (indices 1, 2, 3; co-located pin 0 is skipped to avoid overlap).
    assert_eq!(h5.len(), 8);
    assert!(h5.iter().filter(|h| h.index == 1).count() == 2);
    assert!(h5.iter().filter(|h| h.index == 0).count() == 1);
    let f5 = lint_ui_layout(&q5, &h5);
    assert!(f5.is_empty(), "5-event QA flags: {f5:?}");

    // 9 events (paginated > 6, selected on page 2)
    let nine_events: Vec<ToradoraMapEventView<'_>> = (0..9)
        .map(|i| ToradoraMapEventView {
            index: i,
            zone: if i % 2 == 0 { "大橋" } else { "学校" },
            label: "とても長いテスト用の目的地イベントラベル名",
            x: 40 + (i as i32 * 45) % 400,
            y: 110 + (i as i32 * 25) % 120,
            in_current_zone: i % 3 == 0,
            is_jump: i == 8,
            selected: i == 7,
        })
        .collect();
    let mut q9 = Vec::new();
    let h9 = push_toradora_map_select_ui(
        &mut q9,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "大橋",
            trigger_scene_title: None,
            trigger_scene_actors: "",
            events: &nine_events,
        },
        2.0,
    );
    // Page 2 shows indices 6, 7, 8 (3 cards) plus any disjoint in-current-zone pins.
    let card_hits: Vec<_> = h9.iter().filter(|h| h.rect[1] >= 198.0).collect();
    assert_eq!(card_hits.len(), 3);
    assert_eq!(
        card_hits.iter().map(|h| h.index).collect::<Vec<_>>(),
        vec![6, 7, 8]
    );
    let f9 = lint_ui_layout(&q9, &h9);
    assert!(f9.is_empty(), "9-event QA flags: {f9:?}");
}

fn synthetic_light_anime_skin() -> crate::ui_skin::UiSkinSet {
    use crate::ui_skin::{
        slice_from_pixels, NineSliceInsets, SpriteFrameLayout, UiDialogueLayout, UiPaletteTokens,
        UiSkinSet,
    };

    let panel_slice = |key: &str| {
        slice_from_pixels(key, 128, 64, [0, 0, 128, 64], true).with_nine_slice(NineSliceInsets {
            left: 8.0,
            top: 8.0,
            right: 8.0,
            bottom: 8.0,
        })
    };

    UiSkinSet {
        skin_id: "synthetic-light-anime".into(),
        palette: UiPaletteTokens::light_anime_default(),
        dialogue_layout: UiDialogueLayout {
            box_rect: [10.0, 184.0, 460.0, 80.0],
            nameplate_integrated: true,
            nameplate_rect: [18.0, 174.0, 124.0, 18.0],
            text_padding: [12.0, 14.0, 12.0, 8.0],
            wait_cursor_pos: [446.0, 244.0],
            wait_cursor_size: [14.0, 14.0],
            status_row_pos: [462.0, 172.0],
            window_face_rect: [14.0, 188.0, 56.0, 72.0],
        },
        dialogue_window: Some(panel_slice("ui_win")),
        dialogue_window_notice: Some(panel_slice("ui_win_notice")),
        dialogue_nameplate: None,
        dialogue_wait_cursor: Some(
            slice_from_pixels("ui_wait", 32, 66, [0, 0, 32, 66], false)
                .with_frames(SpriteFrameLayout::VerticalStrip { frames: 3 }),
        ),
        status_auto: Some(slice_from_pixels("ui_auto", 64, 18, [0, 0, 64, 18], false)),
        status_skip: Some(slice_from_pixels("ui_skip", 64, 18, [0, 0, 64, 18], false)),
        status_auto_skip: Some(slice_from_pixels(
            "ui_auto_skip",
            96,
            18,
            [0, 0, 96, 18],
            false,
        )),
        window_face_frame: Some(panel_slice("ui_wf")),
        choice_normal: Some(panel_slice("ui_ch_n")),
        choice_selected: Some(panel_slice("ui_ch_s")),
        choice_visited: Some(panel_slice("ui_ch_v")),
        choice_disabled: Some(panel_slice("ui_ch_d")),
        choice_compact_normal: Some(panel_slice("ui_ch_cn")),
        choice_compact_selected: Some(panel_slice("ui_ch_cs")),
        ois_icons: Some(
            slice_from_pixels("ui_ois", 64, 192, [0, 0, 64, 192], false)
                .with_frames(SpriteFrameLayout::VerticalStrip { frames: 3 }),
        ),
        ois_focus: Some(slice_from_pixels(
            "ui_ois_focus",
            110,
            40,
            [0, 0, 110, 40],
            false,
        )),
        document_memo_frame: Some(panel_slice("ui_memo")),
        document_mail_frame: Some(panel_slice("ui_mail")),
        toradora_hud_plate: Some(panel_slice("ui_hud_plate")),
        toradora_item_window: Some(panel_slice("ui_item_win")),
        toradora_topic_on: Some(panel_slice("ui_topic_on")),
        toradora_topic_off: Some(panel_slice("ui_topic_off")),
        backlog_bg: Some(slice_from_pixels(
            "ui_bl_bg",
            480,
            272,
            [0, 0, 480, 272],
            false,
        )),
        backlog_row_frame: Some(panel_slice("ui_bl_row")),
        backlog_voice_on: Some(slice_from_pixels(
            "ui_bl_von",
            24,
            16,
            [0, 0, 24, 16],
            false,
        )),
        backlog_voice_off: Some(slice_from_pixels(
            "ui_bl_voff",
            24,
            16,
            [0, 0, 24, 16],
            false,
        )),
        scrollbar_track: Some(slice_from_pixels(
            "ui_sb_track",
            8,
            64,
            [0, 0, 8, 64],
            false,
        )),
        scrollbar_thumb: Some(slice_from_pixels(
            "ui_sb_thumb",
            8,
            24,
            [0, 0, 8, 24],
            false,
        )),
        cursor_sprite: Some(slice_from_pixels(
            "ui_cursor",
            16,
            16,
            [0, 0, 16, 16],
            false,
        )),
        ..UiSkinSet::default()
    }
}

fn synthetic_dark_classic_skin() -> crate::ui_skin::UiSkinSet {
    use crate::ui_skin::{slice_from_pixels, UiDialogueLayout, UiPaletteTokens, UiSkinSet};

    UiSkinSet {
        skin_id: "synthetic-dark-classic".into(),
        palette: UiPaletteTokens::dark_classic_default(),
        dialogue_layout: UiDialogueLayout {
            box_rect: [0.0, 184.0, 480.0, 88.0],
            nameplate_integrated: false,
            nameplate_rect: [12.0, 166.0, 118.0, 18.0],
            text_padding: [14.0, 10.0, 14.0, 8.0],
            wait_cursor_pos: [454.0, 250.0],
            wait_cursor_size: [12.0, 12.0],
            status_row_pos: [472.0, 168.0],
            window_face_rect: [8.0, 188.0, 60.0, 76.0],
        },
        dialogue_window: Some(slice_from_pixels(
            "dark_win",
            480,
            88,
            [0, 0, 480, 88],
            false,
        )),
        dialogue_nameplate: Some(slice_from_pixels(
            "dark_np",
            118,
            18,
            [0, 0, 118, 18],
            false,
        )),
        status_auto: Some(slice_from_pixels(
            "dark_auto",
            48,
            14,
            [0, 0, 48, 14],
            false,
        )),
        backlog_bg: Some(slice_from_pixels(
            "dark_bl_bg",
            480,
            272,
            [0, 0, 480, 272],
            false,
        )),
        choice_normal: Some(
            slice_from_pixels("dark_ch_n", 300, 26, [0, 0, 300, 26], false).with_nine_slice(
                crate::ui_skin::NineSliceInsets {
                    left: 6.0,
                    top: 6.0,
                    right: 6.0,
                    bottom: 6.0,
                },
            ),
        ),
        choice_selected: Some(
            slice_from_pixels("dark_ch_s", 300, 26, [0, 0, 300, 26], false).with_nine_slice(
                crate::ui_skin::NineSliceInsets {
                    left: 6.0,
                    top: 6.0,
                    right: 6.0,
                    bottom: 6.0,
                },
            ),
        ),
        ..UiSkinSet::default()
    }
}

fn has_cached_texture(quads: &[QuadCommand], key: &str) -> bool {
    quads
        .iter()
        .any(|q| matches!(&q.texture, TextureRef::Cached(k) if k == key))
}

fn any_cached_texture(quads: &[QuadCommand]) -> bool {
    quads
        .iter()
        .any(|q| matches!(q.texture, TextureRef::Cached(_)))
}

fn assert_all_vn_ui_screens_clean_for_style(
    style: &crate::ui_skin::UiRenderStyle<'_>,
    expect_cached_textures: bool,
    label: &str,
) {
    use crate::frame_qa::lint_ui_layout;
    use crate::text::TextRenderOptions;

    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let line = DialogueLine::parse("《テスト：てすと》表示の確認メッセージです。");

    // 1. Dialogue (normal & notice with integrated/separate nameplate + badges + inset)
    for is_notice in [false, true] {
        let mut q = Vec::new();
        push_dialogue_box_ui_styled(
            &mut q,
            &mut atlas,
            &DialogueBoxView {
                speaker: Some("テスト話者"),
                line: &line,
                revealed_chars: 100,
                typewriter_complete: true,
                is_notice,
                already_read: true,
                window_alpha: 1.0,
                auto_mode: true,
                skip_read_mode: is_notice,
                voice_mouth_open: 0.75,
                text_left_inset: if is_notice { 0.0 } else { 64.0 },
            },
            2.0,
            0.25,
            TextRenderOptions::default(),
            style,
        );
        let flags = lint_ui_layout(&q, &[]);
        assert!(
            flags.is_empty(),
            "{label} dialogue(notice={is_notice}): {flags:?}"
        );
        if expect_cached_textures {
            assert!(
                any_cached_texture(&q),
                "{label} dialogue expected Cached quad"
            );
        } else {
            assert!(
                !any_cached_texture(&q),
                "{label} dialogue unexpected Cached quad"
            );
        }
    }

    // 2. Choice menus (3 options & 6 options, normal & debug)
    let choices3 = [
        ChoiceButtonView {
            index: 0,
            label: "選択肢１",
            visited: true,
            enabled: true,
            selected: true,
        },
        ChoiceButtonView {
            index: 1,
            label: "選択肢２",
            visited: false,
            enabled: true,
            selected: false,
        },
        ChoiceButtonView {
            index: 2,
            label: "無効選択肢",
            visited: false,
            enabled: false,
            selected: false,
        },
    ];
    let choices6: Vec<ChoiceButtonView<'_>> = (0..6)
        .map(|i| ChoiceButtonView {
            index: i,
            label: "選択肢アイテムのラベル",
            visited: i % 2 == 0,
            enabled: i != 5,
            selected: i == 1,
        })
        .collect();
    for (tag, buttons, dbg) in [
        ("choice3", &choices3[..], false),
        ("choice6", &choices6[..], true),
    ] {
        let mut q = Vec::new();
        let h = push_choice_menu_ui_styled(&mut q, &mut atlas, buttons, dbg, 2.0, style);
        assert_eq!(h.len(), buttons.len());
        let flags = lint_ui_layout(&q, &h);
        assert!(flags.is_empty(), "{label} {tag}: {flags:?}");
        assert_eq!(
            any_cached_texture(&q),
            expect_cached_textures,
            "{label} {tag}"
        );
    }

    // 3. O.I.S. choice (3 options & 6 options)
    let ois3 = [
        OisChoiceButtonView {
            index: 0,
            icon_id: 0,
            visited: false,
            selected: true,
        },
        OisChoiceButtonView {
            index: 1,
            icon_id: 1,
            visited: true,
            selected: false,
        },
        OisChoiceButtonView {
            index: 2,
            icon_id: 2,
            visited: false,
            selected: false,
        },
    ];
    let ois6: Vec<OisChoiceButtonView> = (0..6)
        .map(|i| OisChoiceButtonView {
            index: i,
            icon_id: i as u32,
            visited: i % 2 == 1,
            selected: i == 2,
        })
        .collect();
    for (tag, opts) in [("ois3", &ois3[..]), ("ois6", &ois6[..])] {
        let mut q = Vec::new();
        let h = push_ois_choice_ui_styled(&mut q, &mut atlas, opts, 2.0, style);
        assert_eq!(h.len(), opts.len());
        let flags = lint_ui_layout(&q, &h);
        assert!(flags.is_empty(), "{label} {tag}: {flags:?}");
    }

    // 4. Tsukkomi HUD (including out-of-bounds rect clamping)
    let mut tq = Vec::new();
    push_tsukkomi_hud_styled(
        &mut tq,
        &mut atlas,
        &TsukkomiHudView {
            rect: [-10, -5, 160, 90],
            progress: 0.65,
        },
        2.0,
        1.2,
        style,
    );
    let tflags = lint_ui_layout(&tq, &[]);
    assert!(tflags.is_empty(), "{label} tsukkomi: {tflags:?}");

    // 5. Backlog (populated > 5 rows with scrolling & empty)
    let bl_entries: Vec<BacklogEntryView<'_>> = (0..7)
        .map(|i| BacklogEntryView {
            entry_index: i,
            speaker: Some(if i % 2 == 0 { "話者A" } else { "話者B" }),
            line: &line,
            voiced: i % 2 == 0,
            is_playing: i == 4,
        })
        .collect();
    for (tag, entries, scroll) in [
        ("backlog_populated", &bl_entries[..], 1),
        ("backlog_empty", &[], 0),
    ] {
        let mut q = Vec::new();
        let h = push_backlog_overlay_interactive_styled(
            &mut q, &mut atlas, entries, scroll, 2.0, false, style,
        );
        let flags = lint_ui_layout(&q, &h);
        assert!(flags.is_empty(), "{label} {tag}: {flags:?}");
    }

    // 6. MP Topic Menu (topic stage & option stage)
    let topics = [
        MpTopicItemView {
            index: 0,
            title: "話題Ａ",
            selected: true,
        },
        MpTopicItemView {
            index: 1,
            title: "話題Ｂ",
            selected: false,
        },
    ];
    let opts = [
        MpTopicOptionView {
            index: 0,
            label: "普通に話す",
            selected: true,
        },
        MpTopicOptionView {
            index: 1,
            label: "強く言う",
            selected: false,
        },
    ];
    let mut mp1 = Vec::new();
    let mh1 = push_mp_topic_menu_ui_styled(
        &mut mp1,
        &mut atlas,
        &MpTopicMenuView {
            emotion_label: "喜",
            topics: &topics,
            expanded_topic_title: None,
            options: &[],
            header_y: None,
            max_bottom_y: None,
        },
        2.0,
        style,
    );
    assert!(lint_ui_layout(&mp1, &mh1).is_empty(), "{label} mp_topics");

    let mut mp2 = Vec::new();
    let mh2 = push_mp_topic_menu_ui_styled(
        &mut mp2,
        &mut atlas,
        &MpTopicMenuView {
            emotion_label: "喜",
            topics: &topics,
            expanded_topic_title: Some("話題Ａ"),
            options: &opts,
            header_y: None,
            max_bottom_y: None,
        },
        2.0,
        style,
    );
    assert!(lint_ui_layout(&mp2, &mh2).is_empty(), "{label} mp_opts");

    // 7. Toradora HUD (calendar, location, >4 inventory items open, map pins)
    let inv = vec![
        InventoryItemView {
            name: "アイテム1",
            description: "説明1",
        },
        InventoryItemView {
            name: "アイテム2",
            description: "説明2",
        },
        InventoryItemView {
            name: "アイテム3",
            description: "説明3",
        },
        InventoryItemView {
            name: "アイテム4",
            description: "説明4",
        },
        InventoryItemView {
            name: "アイテム5",
            description: "説明5",
        },
    ];
    let mut hq = Vec::new();
    push_toradora_hud_ui_styled(
        &mut hq,
        &mut atlas,
        &ToradoraHudView {
            calendar_date: Some((1, 4, 15)),
            location_name: Some("教室"),
            inventory: &inv,
            inventory_open: true,
            map_overlay_active: true,
            map_pins: &[TownMapPinView {
                name: "駅",
                x: 470,
                y: 80,
            }],
            map_event_labels: &["イベントA", "イベントB"],
        },
        2.0,
        style,
    );
    let hflags = lint_ui_layout(&hq, &[]);
    assert!(hflags.is_empty(), "{label} toradora_hud: {hflags:?}");

    // 8. Toradora Map Select (trigger & exploration)
    let map_events: Vec<ToradoraMapEventView<'_>> = (0..9)
        .map(|i| ToradoraMapEventView {
            index: i,
            zone: "学校",
            label: "場所",
            x: 40 + (i as i32 * 40) % 400,
            y: 120 + (i as i32 * 20) % 100,
            in_current_zone: i % 2 == 0,
            is_jump: i == 8,
            selected: i == 7,
        })
        .collect();
    let mut mq_trig = Vec::new();
    let mh_trig = push_toradora_map_select_ui_styled(
        &mut mq_trig,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "学校",
            trigger_scene_title: Some("放課後"),
            trigger_scene_actors: "A / B",
            events: &map_events[..1],
        },
        2.0,
        style,
    );
    assert!(
        lint_ui_layout(&mq_trig, &mh_trig).is_empty(),
        "{label} map_trigger"
    );

    let mut mq_exp = Vec::new();
    let mh_exp = push_toradora_map_select_ui_styled(
        &mut mq_exp,
        &mut atlas,
        &ToradoraMapSelectView {
            current_zone: "学校",
            trigger_scene_title: None,
            trigger_scene_actors: "",
            events: &map_events,
        },
        2.0,
        style,
    );
    assert!(
        lint_ui_layout(&mq_exp, &mh_exp).is_empty(),
        "{label} map_explore"
    );

    // 9. Oreimo Document (mail/BBS >6 lines & memo)
    let doc_lines: Vec<String> = (0..8).map(|i| format!("本文テスト行 #{i}")).collect();
    for is_mail_bbs in [true, false] {
        let mut dq = Vec::new();
        push_oreimo_document_ui_styled(
            &mut dq,
            &mut atlas,
            &OreimoDocumentView {
                is_mail_bbs,
                title: Some("文書タイトル"),
                author: Some("差出人"),
                date: Some("2026/12/25"),
                lines: &doc_lines,
            },
            2.0,
            0.4,
            style,
        );
        let dflags = lint_ui_layout(&dq, &[]);
        assert!(
            dflags.is_empty(),
            "{label} doc(mail={is_mail_bbs}): {dflags:?}"
        );
    }

    // 10. Banner
    let mut bq = Vec::new();
    push_banner_ui_at_styled(
        &mut bq,
        &mut atlas,
        "章タイトル",
        1.0,
        Some(8.0),
        12.0,
        2.0,
        style,
    );
    let bflags = lint_ui_layout(&bq, &[]);
    assert!(bflags.is_empty(), "{label} banner: {bflags:?}");
}

#[test]
fn styled_vn_ui_renders_legacy_skins_modern_mode_and_partial_fallbacks_cleanly() {
    use crate::ui_skin::{UiPaletteTokens, UiRenderStyle, UiSkinSet};

    let light_skin = synthetic_light_anime_skin();
    let dark_skin = synthetic_dark_classic_skin();
    let fallback_light = UiSkinSet {
        skin_id: "fallback-light".into(),
        palette: UiPaletteTokens::light_anime_default(),
        ..UiSkinSet::default()
    };
    let fallback_dark = UiSkinSet {
        skin_id: "fallback-dark".into(),
        palette: UiPaletteTokens::warm_parchment_default(),
        ..UiSkinSet::default()
    };

    assert_all_vn_ui_screens_clean_for_style(&UiRenderStyle::modern(), false, "modern");
    assert_all_vn_ui_screens_clean_for_style(
        &UiRenderStyle::legacy(Some(&light_skin)),
        true,
        "legacy_light",
    );
    assert_all_vn_ui_screens_clean_for_style(
        &UiRenderStyle::legacy(Some(&dark_skin)),
        true,
        "legacy_dark",
    );
    assert_all_vn_ui_screens_clean_for_style(
        &UiRenderStyle::legacy(Some(&fallback_light)),
        false,
        "fallback_light",
    );
    assert_all_vn_ui_screens_clean_for_style(
        &UiRenderStyle::legacy(Some(&fallback_dark)),
        false,
        "fallback_dark",
    );
    assert_all_vn_ui_screens_clean_for_style(&UiRenderStyle::legacy(None), false, "legacy_none");
}

#[test]
fn legacy_vn_ui_emits_expected_native_sprites_and_animates_wait_cursor() {
    use crate::text::TextRenderOptions;
    use crate::ui_skin::UiRenderStyle;

    let skin = synthetic_light_anime_skin();
    let style = UiRenderStyle::legacy(Some(&skin));
    let modern = UiRenderStyle::modern();
    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let line = DialogueLine::parse("テスト");

    let view = DialogueBoxView {
        speaker: Some("話者"),
        line: &line,
        revealed_chars: 10,
        typewriter_complete: true,
        is_notice: false,
        already_read: false,
        window_alpha: 1.0,
        auto_mode: true,
        skip_read_mode: true,
        voice_mouth_open: 0.0,
        text_left_inset: 0.0,
    };

    let mut q_t0 = Vec::new();
    push_dialogue_box_ui_styled(
        &mut q_t0,
        &mut atlas,
        &view,
        2.0,
        0.0,
        TextRenderOptions::default(),
        &style,
    );
    let mut q_t1 = Vec::new();
    push_dialogue_box_ui_styled(
        &mut q_t1,
        &mut atlas,
        &view,
        2.0,
        0.2, // floor(0.2 * 6.0) == 1 -> frame 1 of vertical 3-frame wait cursor
        TextRenderOptions::default(),
        &style,
    );
    let mut q_mod = Vec::new();
    push_dialogue_box_ui_styled(
        &mut q_mod,
        &mut atlas,
        &view,
        2.0,
        0.0,
        TextRenderOptions::default(),
        &modern,
    );

    assert!(has_cached_texture(&q_t0, "ui_win"));
    assert!(has_cached_texture(&q_t0, "ui_auto_skip"));
    assert!(has_cached_texture(&q_t0, "ui_wait"));
    assert!(!any_cached_texture(&q_mod));

    let uv0 = q_t0
        .iter()
        .find(|q| matches!(&q.texture, TextureRef::Cached(k) if k == "ui_wait"))
        .unwrap()
        .uv;
    let uv1 = q_t1
        .iter()
        .find(|q| matches!(&q.texture, TextureRef::Cached(k) if k == "ui_wait"))
        .unwrap()
        .uv;
    assert_ne!(
        uv0, uv1,
        "animated wait cursor UV should advance across frames"
    );

    // Choice 6-option compact sprite + cursor sprite
    let choices6: Vec<ChoiceButtonView<'_>> = (0..6)
        .map(|i| ChoiceButtonView {
            index: i,
            label: "opt",
            visited: i == 2,
            enabled: i != 3,
            selected: i == 1,
        })
        .collect();
    let mut qc = Vec::new();
    let _ = push_choice_menu_ui_styled(&mut qc, &mut atlas, &choices6, false, 2.0, &style);
    assert!(has_cached_texture(&qc, "ui_ch_cs"));
    assert!(has_cached_texture(&qc, "ui_ch_cn"));
    assert!(has_cached_texture(&qc, "ui_ch_v"));
    assert!(has_cached_texture(&qc, "ui_ch_d"));
    assert!(has_cached_texture(&qc, "ui_cursor"));

    // Backlog native bg + row frame + voice on/off + scrollbar
    let entries = [
        BacklogEntryView {
            entry_index: 0,
            speaker: Some("A"),
            line: &line,
            voiced: true,
            is_playing: true,
        },
        BacklogEntryView {
            entry_index: 1,
            speaker: Some("B"),
            line: &line,
            voiced: true,
            is_playing: false,
        },
        BacklogEntryView {
            entry_index: 2,
            speaker: Some("C"),
            line: &line,
            voiced: false,
            is_playing: false,
        },
        BacklogEntryView {
            entry_index: 3,
            speaker: Some("D"),
            line: &line,
            voiced: false,
            is_playing: false,
        },
        BacklogEntryView {
            entry_index: 4,
            speaker: Some("E"),
            line: &line,
            voiced: false,
            is_playing: false,
        },
        BacklogEntryView {
            entry_index: 5,
            speaker: Some("F"),
            line: &line,
            voiced: false,
            is_playing: false,
        },
    ];
    let mut qbl = Vec::new();
    let _ = push_backlog_overlay_interactive_styled(
        &mut qbl, &mut atlas, &entries, 1, 2.0, false, &style,
    );
    assert!(has_cached_texture(&qbl, "ui_bl_bg"));
    assert!(has_cached_texture(&qbl, "ui_bl_row"));
    assert!(has_cached_texture(&qbl, "ui_bl_von"));
    assert!(has_cached_texture(&qbl, "ui_bl_voff"));
    assert!(has_cached_texture(&qbl, "ui_sb_track"));
    assert!(has_cached_texture(&qbl, "ui_sb_thumb"));

    // O.I.S. native icon + focus ring
    let mut qois = Vec::new();
    let _ = push_ois_choice_ui_styled(
        &mut qois,
        &mut atlas,
        &[OisChoiceButtonView {
            index: 0,
            icon_id: 1,
            visited: false,
            selected: true,
        }],
        2.0,
        &style,
    );
    assert!(has_cached_texture(&qois, "ui_ois"));
    assert!(has_cached_texture(&qois, "ui_ois_focus"));

    // Notice dialogue uses notice window + integrated nameplate uses dark charcoal text without extra pill
    let mut qnotice = Vec::new();
    push_dialogue_box_ui_styled(
        &mut qnotice,
        &mut atlas,
        &DialogueBoxView {
            is_notice: true,
            ..view
        },
        2.0,
        0.0,
        TextRenderOptions::default(),
        &style,
    );
    assert!(has_cached_texture(&qnotice, "ui_win_notice"));
    assert!(
        qnotice
            .iter()
            .any(|q| matches!(q.texture, TextureRef::GlyphAtlas)
                && q.color == skin.palette.notice_text),
        "expected dialogue glyphs using palette notice_text"
    );
}

#[test]
fn mp_topic_menu_and_choices_clear_date_hud_and_dialogue_box() {
    use crate::ui_skin::{
        slice_from_pixels, NineSliceInsets, UiDialogueLayout, UiPaletteTokens, UiRenderStyle,
        UiSkinSet,
    };

    let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
    let bar_insets = NineSliceInsets {
        left: 16.0,
        top: 6.0,
        right: 18.0,
        bottom: 6.0,
    };
    let mut gen11_pal = UiPaletteTokens::warm_parchment_default();
    gen11_pal.dialogue_text = [0.98, 0.96, 0.90, 1.0];
    gen11_pal.dialogue_shadow = Some([0.05, 0.02, 0.01, 0.85]);
    gen11_pal.notice_text = [0.99, 0.94, 0.72, 1.0];
    let skin = UiSkinSet {
        skin_id: "gen1_1_test".into(),
        palette: gen11_pal,
        dialogue_layout: UiDialogueLayout {
            box_rect: [4.0, 170.0, 472.0, 98.0],
            nameplate_integrated: true,
            nameplate_rect: [18.0, 176.5, 112.0, 15.0],
            text_padding: [18.0, 25.0, 20.0, 16.0],
            wait_cursor_pos: [440.0, 244.0],
            wait_cursor_size: [14.0, 9.0],
            status_row_pos: [452.0, 195.0],
            window_face_rect: [16.0, 188.0, 68.0, 68.0],
        },
        toradora_topic_on: Some(
            slice_from_pixels("topic_on", 403, 36, [0, 0, 403, 36], false)
                .with_nine_slice(bar_insets),
        ),
        toradora_topic_off: Some(
            slice_from_pixels("topic_off", 403, 36, [0, 0, 403, 36], false)
                .with_nine_slice(bar_insets),
        ),
        ..Default::default()
    };

    let topics: Vec<MpTopicItemView<'_>> = (0..6)
        .map(|i| MpTopicItemView {
            index: i,
            title: match i {
                0 => "Option 1",
                1 => "Option 2",
                2 => "Option 3",
                3 => "Option 4",
                4 => "Option 5",
                _ => "Option 6",
            },
            selected: i == 0,
        })
        .collect();
    let line = DialogueLine::parse("Notice text");
    let dlg_view = DialogueBoxView {
        speaker: None,
        line: &line,
        revealed_chars: 11,
        typewriter_complete: true,
        is_notice: true,
        already_read: false,
        window_alpha: 1.0,
        auto_mode: false,
        skip_read_mode: false,
        voice_mouth_open: 0.0,
        text_left_inset: 0.0,
    };

    for (label, style, dlg_top) in [
        ("legacy", UiRenderStyle::legacy(Some(&skin)), 170.0_f32),
        ("modern", UiRenderStyle::modern(), 170.0_f32),
    ] {
        let mut hud_quads = Vec::new();
        push_toradora_hud_ui_styled(
            &mut hud_quads,
            &mut atlas,
            &ToradoraHudView {
                calendar_date: Some((0, 1, 1)),
                location_name: None,
                inventory: &[],
                inventory_open: false,
                map_overlay_active: false,
                map_pins: &[],
                map_event_labels: &[],
            },
            2.0,
            &style,
        );
        let date_bottom = hud_quads
            .iter()
            .filter(|q| {
                matches!(q.texture, TextureRef::SolidWhite)
                    && q.rect[2] >= 40.0
                    && q.rect[3] >= 15.0
            })
            .map(|q| q.rect[1] + q.rect[3])
            .fold(0.0_f32, f32::max);

        let mut dlg_quads = Vec::new();
        push_dialogue_box_ui_styled(
            &mut dlg_quads,
            &mut atlas,
            &dlg_view,
            2.0,
            0.0,
            TextRenderOptions::default(),
            &style,
        );
        if label == "legacy" {
            let has_bright_notice = dlg_quads.iter().any(|q| {
                matches!(q.texture, TextureRef::GlyphAtlas)
                    && 0.2126 * q.color[0] + 0.7152 * q.color[1] + 0.0722 * q.color[2] >= 0.85
            });
            assert!(
                has_bright_notice,
                "expected high-contrast notice glyphs in legacy dialogue box"
            );
        }

        let mut mp_quads = Vec::new();
        let hits = push_mp_topic_menu_ui_styled(
            &mut mp_quads,
            &mut atlas,
            &MpTopicMenuView {
                emotion_label: "哀①",
                topics: &topics,
                expanded_topic_title: None,
                options: &[],
                header_y: None,
                max_bottom_y: Some(dlg_top - 4.0),
            },
            2.0,
            &style,
        );
        assert_eq!(hits.len(), 6, "{label} expected 6 hits");
        assert!(
            lint_ui_layout(&mp_quads, &hits).is_empty(),
            "{label} mp_quads should pass lint_ui_layout"
        );

        let header_top = mp_quads
            .iter()
            .filter(|q| {
                matches!(q.texture, TextureRef::SolidWhite)
                    && q.rect[2] >= 180.0
                    && q.rect[3] >= 15.0
            })
            .map(|q| q.rect[1])
            .fold(f32::INFINITY, f32::min);
        assert!(
            header_top >= date_bottom + 4.0 - 1e-4,
            "{label} topic header ({header_top}) overlapped date HUD ({date_bottom})"
        );
        for hit in &hits {
            assert!(
                hit.rect[1] >= header_top + 16.0,
                "{label} hit #{0} ({1}) overlapped topic header ({header_top})",
                hit.index,
                hit.rect[1]
            );
            assert!(
                hit.rect[1] + hit.rect[3] <= dlg_top - 4.0 + 1e-4,
                "{label} hit #{0} bottom ({1}) failed 4px clearance above dialogue ({dlg_top})",
                hit.index,
                hit.rect[1] + hit.rect[3]
            );
        }

        if label == "legacy" {
            // Confirm 9-slice vertical borders were downscaled below raw 6px insets.
            let min_bar_edge_h = mp_quads
                .iter()
                .filter(|q| matches!(&q.texture, TextureRef::Cached(k) if k == "topic_on"))
                .map(|q| q.rect[3])
                .fold(f32::INFINITY, f32::min);
            assert!(
                min_bar_edge_h < 4.0,
                "expected downscaled 9-slice border height < 4.0, got {min_bar_edge_h}"
            );
        }
    }

    // Gen 1.1 legacy 5-choice menu also clears box_rect.y = 170.0 by >= 4px.
    let btns: Vec<ChoiceButtonView<'_>> = (0..5)
        .map(|i| ChoiceButtonView {
            index: i,
            label: "Choice",
            visited: false,
            enabled: true,
            selected: i == 0,
        })
        .collect();
    let mut choice_quads = Vec::new();
    let choice_hits = push_choice_menu_ui_styled(
        &mut choice_quads,
        &mut atlas,
        &btns,
        false,
        2.0,
        &UiRenderStyle::legacy(Some(&skin)),
    );
    assert_eq!(choice_hits.len(), 5);
    assert!(lint_ui_layout(&choice_quads, &choice_hits).is_empty());
    for hit in &choice_hits {
        assert!(
            hit.rect[1] + hit.rect[3] <= 166.0 + 1e-4,
            "legacy 5-choice hit #{} bottom ({}) grazed dialogue box at 170.0",
            hit.index,
            hit.rect[1] + hit.rect[3]
        );
    }
}
