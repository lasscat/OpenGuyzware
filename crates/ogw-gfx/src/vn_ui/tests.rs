use ogw_script::DialogueLine;

use super::debug::inspector_text;
use super::*;
use crate::compositor::{QuadCommand, TextureRef, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::text::{GlyphAtlas, JapaneseFont};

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
