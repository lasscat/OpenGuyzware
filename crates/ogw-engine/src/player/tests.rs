use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{UiHitRect, ViewportRect, HIT_CONFIRM_OK, HIT_DELETE_BASE};
use ogw_script::build_synthetic_obj;
use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2, MultiDiscMount};

use super::render::format_generation_label;
use super::*;
use crate::scene::{AudioCue, RuntimeBlock};

fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn build_m7_synthetic_disc(root: &Path) {
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

    // Script 0 (AASTARTPOINT), Script 1 (CH_000), Script 2 (CH_001)
    let jmp1 = 1u32.to_le_bytes();
    let obj0 = build_synthetic_obj("2012/01/01 00:00:00", &[(703, &jmp1)]);

    let t1 = utf16_prefixed("俺の妹");
    let op1800_0 = [0i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let mut msg1 = vec![0u8];
    msg1.extend_from_slice(&(-1i16).to_le_bytes());
    msg1.extend_from_slice(&(-1i16).to_le_bytes());
    msg1.extend_from_slice(&utf16_prefixed("桐乃「最初のセリフ」"));
    let jmp2 = 2u32.to_le_bytes();
    let obj1 = build_synthetic_obj(
        "2012/01/01 00:00:00",
        &[(700, &t1), (1800, &op1800_0), (100, &msg1), (703, &jmp2)],
    );

    let t2 = utf16_prefixed("バーストする部屋");
    let op1800_1 = [1i32.to_le_bytes(), 0i32.to_le_bytes()].concat();
    let mut msg2 = vec![0u8];
    msg2.extend_from_slice(&(-1i16).to_le_bytes());
    msg2.extend_from_slice(&(-1i16).to_le_bytes());
    msg2.extend_from_slice(&utf16_prefixed("京介「次のチャプター」"));
    let obj2 = build_synthetic_obj(
        "2012/01/01 00:00:00",
        &[(700, &t2), (1800, &op1800_1), (100, &msg2), (705, &[0; 4])],
    );

    let mut archive = vec![0u8; 32768];
    archive[2048..2048 + obj0.len()].copy_from_slice(&obj0);
    archive[8192..8192 + obj1.len()].copy_from_slice(&obj1);
    archive[16384..16384 + obj2.len()].copy_from_slice(&obj2);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm = format!(
        "res.dat 0 32768 0 0 1 \r\n\
         \tscript 2048 24576 0 0 3 \r\n\
         \t\tAASTARTPOINT 2048 4096 0 0 1 \r\n\
         \t\t\t000 2048 4096 0 0 1 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
         \t\tAKYO_0000A 8192 4096 0 0 1 \r\n\
         \t\t\t000 8192 4096 0 0 1 \r\n\
         \t\t\t\t000scriptAKYO_0000A.obj.gz 8192 {} {} \r\n\
         \t\tAKYO_0010A 16384 4096 0 0 1 \r\n\
         \t\t\t000 16384 4096 0 0 1 \r\n\
         \t\t\t\t000scriptAKYO_0010A.obj.gz 16384 {} {} \r\n",
        obj0.len(),
        crc32_mpeg2(&obj0),
        obj1.len(),
        crc32_mpeg2(&obj1),
        obj2.len(),
        crc32_mpeg2(&obj2),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[(
        "scriptname.txt",
        b"AASTARTPOINT.txt\r\nAKYO_0000A.txt\r\nAKYO_0010A.txt\r\n",
    )]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&3u32.to_le_bytes());
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&4u32.to_le_bytes());
    z1.extend_from_slice(&4u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&2u32.to_le_bytes());
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&2u32.to_le_bytes());
    z3.extend_from_slice(&2u32.to_le_bytes());
    z3.extend_from_slice(&2u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
}

#[test]
fn inspector_toggle_audio_failures_and_snapshot_round_trip() {
    use ogw_script::{ObjOperands, VmHost};
    let base = std::env::temp_dir().join(format!(
        "ogw_diag_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&base.join("saves")), false).unwrap();
    let mut audio = NullAudioBackend::default();
    core.runtime.update(0.016).unwrap();
    assert_eq!(core.runtime.diagnostics().counters.unhandled_ops, 0);
    assert_eq!(
        core.runtime.diagnostics().trace().back().unwrap().opcode,
        Some(100)
    );
    let host = core.runtime.host_mut();
    assert!(!host.dispatch_game_command(65535, "TEST", &ObjOperands::FixedI32(vec![])));
    host.on_unhandled_op(1, 2, 65535, "TEST");
    host.on_invalid_target(1, 2, "choice", 500, 4);
    host.on_load_bg_by_name("missing_bg", 0);
    host.on_play_se_by_name("missing_se");
    host.on_play_voice_by_name("missing_voice");
    host.on_play_bgm_by_name("missing_bgm", 0);
    host.on_play_se(100, 100);
    host.state.audio_cues.push(AudioCue::PlayVoice {
        voice_id: 37,
        script_id: 1,
        insn_index: 2,
        lip_sync: None,
    });
    core.dispatch_audio(&mut audio);
    let d = core.runtime.diagnostics();
    assert_eq!(d.counters.unhandled_ops, 1);
    assert_eq!(d.counters.audio_errors, 5);
    assert!(d.counters.missing_assets >= 1);
    assert!(d
        .warnings_and_errors()
        .iter()
        .any(|e| e.code == "invalid_target"));
    assert!(!core.debug_overlay_visible);
    core.handle_action(PlayerAction::ToggleDebugOverlay, &mut audio);
    assert!(core.debug_overlay_visible);
    let mut ui = Vec::new();
    core.render_debug_inspector(&mut ui, 1.0, &[]);
    assert!(!ui.is_empty());
    core.handle_action(PlayerAction::DumpDiagnosticSnapshot, &mut audio);
    assert!(core.take_diagnostic_dump_request());
    assert!(!core.take_diagnostic_dump_request());
    core.handle_action(PlayerAction::ToggleDebugOverlay, &mut audio);
    assert!(!core.debug_overlay_visible);
    let path = core
        .runtime
        .dump_report_to_dir(&base, Some(b"png"))
        .unwrap();
    assert_eq!(std::fs::read(path.with_extension("png")).unwrap(), b"png");
    let report: crate::DiagnosticReport =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    assert_eq!(report.script_stem, "AKYO_0000A");
    assert_eq!(report.counters, core.runtime.diagnostics().counters);
    assert_eq!(report.trace.len(), core.runtime.diagnostics().trace().len());
    assert_eq!(
        report.warnings_and_errors.len(),
        core.runtime.diagnostics().warnings_and_errors().len()
    );
    assert!(report.vm["local_vars"].is_object());
    std::fs::remove_dir_all(base).unwrap();
}

#[test]
fn title_menu_flowchart_settings_and_loose_translation_overrides_work_end_to_end() {
    use crate::save::SaveSnapshot;
    let base = std::env::temp_dir().join(format!(
        "ogw_m7_player_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    let override_dir = base.join("mods");
    build_m7_synthetic_disc(&disc);

    // Place a loose-file English translation override for AKYO_0000A!
    std::fs::create_dir_all(override_dir.join("NPJH-50568/translations")).unwrap();
    std::fs::write(
        override_dir.join("NPJH-50568/translations/AKYO_0000A.json"),
        r#"{ "2": "Kirino「First translated English line!」" }"#,
    )
    .unwrap();

    let mount = MultiDiscMount::open_discs(&[disc], &[override_dir], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // 1. Enter Title Screen & navigate to Settings -> toggle Unlock All & adjust Master Volume
    core.enter_title_screen(&mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);
    core.handle_action(PlayerAction::ChooseIndex(5), &mut audio); // Settings
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Settings);
    core.handle_action(PlayerAction::NavigateRight, &mut audio); // Master vol 85% -> 90%
    assert!((core.settings.master_volume - 0.90).abs() < 1e-4);
    assert!((audio.master_volume - 0.90).abs() < 1e-4);
    // Navigate to row 7 (Unlock All Gallery & Flow) and enable it
    for _ in 0..7 {
        core.handle_action(PlayerAction::NavigateDown, &mut audio);
    }
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert!(core.settings.unlock_all_gallery);
    assert!(save_dir.join("settings.json").is_file());
    // Return to Title Menu
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);

    // 2. Open Flowchart -> select node #1 (CH_001, unlocked via Unlock All) and jump!
    core.handle_action(PlayerAction::ChooseIndex(3), &mut audio); // Flowchart
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Flowchart);
    assert_eq!(core.flowchart.as_ref().unwrap().nodes.len(), 2);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.flowchart_selected, 1);
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(core.runtime.vm().state().script_id, 2);

    // 3. Return to Title Menu -> New Game -> verify loose JSON translation override took effect!
    core.enter_title_screen(&mut audio);
    core.handle_action(PlayerAction::ChooseIndex(0), &mut audio); // New Game -> script #1
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(core.runtime.vm().state().script_id, 1);
    let dlg = core.runtime.state().dialogue.as_ref().unwrap();
    assert_eq!(dlg.speaker_name.as_deref(), Some("Kirino"));
    assert!(dlg
        .line
        .plain_text()
        .contains("First translated English line!"));
    assert_eq!(core.runtime.state().stats.translation_overrides_applied, 1);

    // 4. Quick Save -> Title Menu -> Continue restores cleanly
    core.quick_save();
    assert!(core.save_manager.has_any_save(SAVE_SLOT_COUNT));
    core.enter_title_screen(&mut audio);
    assert!(core.transition_snapshot_dirty);
    core.handle_action(PlayerAction::ChooseIndex(1), &mut audio); // Continue
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(core.runtime.vm().state().script_id, 1);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn confirm_dialog_settings_sliders_backlog_replay_and_delete_slot_work() {
    use crate::save::SaveSnapshot;
    let base = std::env::temp_dir().join(format!(
        "ogw_wave2b_player_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // 1. Settings slider click maps exact proportional value on track `224..=360`
    assert!(core.set_settings_slider_from_virtual_x(0, 292.0, &mut audio));
    assert!((core.settings.master_volume - 0.5).abs() < 1e-3);
    assert!(!core.set_settings_slider_from_virtual_x(0, 100.0, &mut audio));
    assert!(core.set_settings_slider_from_virtual_x(10, 224.0 + 136.0 * 0.5, &mut audio));
    assert!((core.settings.font_scale - 1.1).abs() < 1e-3);
    assert!(core.set_settings_slider_from_virtual_x(11, 224.0 + 136.0, &mut audio));
    assert!((core.settings.dialogue_box_opacity - 1.0).abs() < 1e-3);

    // 2. Save to slot 0, delete slot 0 via confirm dialog (Cancel leaves it, Confirm removes it)
    core.save_slot(0);
    assert!(core.save_manager.slot_path(0).is_file());
    core.request_confirm(PendingConfirmAction::DeleteSave(0), &mut audio);
    assert_eq!(
        core.pending_confirm,
        Some((PendingConfirmAction::DeleteSave(0), false))
    );
    // Advance on default `false` (Cancel) keeps the slot
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert!(core.pending_confirm.is_none());
    assert!(core.save_manager.slot_path(0).is_file());

    // Toggle to Confirm (`true`) and advance -> deletes slot
    core.request_confirm(PendingConfirmAction::DeleteSave(0), &mut audio);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(
        core.pending_confirm,
        Some((PendingConfirmAction::DeleteSave(0), true))
    );
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert!(!core.save_manager.slot_path(0).exists());

    // 3. Backlog voice replay emits audio cues for numeric and named entries
    core.runtime
        .host_mut()
        .state
        .backlog
        .push_back(crate::save::BacklogEntry {
            script_id: 1,
            insn_index: 2,
            speaker: Some("A".into()),
            line: ogw_script::DialogueLine::parse("A「テスト」"),
            voice_id: 42,
            voice_name: None,
            voice_volume: 1.0,
        });
    core.runtime
        .host_mut()
        .state
        .backlog
        .push_back(crate::save::BacklogEntry {
            script_id: 1,
            insn_index: 3,
            speaker: Some("B".into()),
            line: ogw_script::DialogueLine::parse("B「名前」"),
            voice_id: -1,
            voice_name: Some("voice_clip_01".into()),
            voice_volume: 1.0,
        });
    assert!(core.runtime.replay_backlog_voice(0));
    assert!(matches!(
        core.runtime.drain_audio_cues().as_slice(),
        [AudioCue::PlayVoice { voice_id: 42, .. }]
    ));
    assert!(core.runtime.replay_backlog_voice(1));
    assert!(matches!(
        core.runtime.drain_audio_cues().as_slice(),
        [AudioCue::PlayNamedVoice { ref path, .. }] if path == "voice_clip_01"
    ));

    // 4. Clean `reset_for_new_game` clears transient overlays, backlog, and pending flags
    core.runtime.host_mut().state.banner_text = Some("Old".into());
    core.runtime.host_mut().state.banner_remaining_secs = 2.0;
    core.runtime.host_mut().state.window_open = false;
    core.runtime.host_mut().state.window_alpha = 0.0;
    core.runtime.auto_mode = true;
    core.runtime.skip_read_mode = true;
    core.runtime.ui_hidden = true;
    core.runtime.reset_for_new_game(1).unwrap();
    assert!(core.runtime.state().banner_text.is_none());
    assert!(core.runtime.state().backlog.is_empty());
    assert!(core.runtime.state().window_open);
    assert!((core.runtime.state().window_alpha - 1.0).abs() < 1e-5);
    assert!(!core.runtime.auto_mode);
    assert!(!core.runtime.skip_read_mode);
    assert!(!core.runtime.ui_hidden);

    // 5. Title screen generation labels are human-readable
    assert_eq!(
        format_generation_label(ogw_vfs::EngineGeneration::Gen3_0),
        "PS3 · Gen 3.0"
    );
    assert_eq!(
        format_generation_label(ogw_vfs::EngineGeneration::Gen2_1),
        "PSP · Gen 2.1"
    );
    assert_eq!(
        format_generation_label(ogw_vfs::EngineGeneration::Gen1_1),
        "PSP · Gen 1.1"
    );

    // 6. Gallery opened from InGame without playing audio preserves story BGM
    core.overlay_mode = PlayerOverlayMode::InGame;
    core.open_gallery(PlayerOverlayMode::InGame);
    let stopped_before = audio.stopped_all;
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(audio.stopped_all, stopped_before);

    // 7. Interactive backlog voiced tap keeps backlog open; outside tap closes it
    core.runtime
        .host_mut()
        .state
        .backlog
        .push_back(crate::save::BacklogEntry {
            script_id: 1,
            insn_index: 2,
            speaker: Some("A".into()),
            line: ogw_script::DialogueLine::parse("A「再生テスト」"),
            voice_id: 77,
            voice_name: None,
            voice_volume: 1.0,
        });
    core.runtime.backlog_open = true;
    core.backlog_hit_rects = vec![UiHitRect {
        index: 0,
        rect: [40.0, 60.0, 380.0, 24.0],
    }];
    let vp = ViewportRect::fit_aspect(960, 544);
    core.last_viewport = vp;
    let _ = core.handle_pointer_tap(120.0, 140.0, &mut audio);
    assert!(core.runtime.backlog_open);
    assert_eq!(core.backlog_playing_entry, Some(0));
    let _ = core.handle_pointer_tap(20.0, 20.0, &mut audio);
    assert!(!core.runtime.backlog_open);

    // 8. Mouse wheel, flowchart pan & search helpers
    core.overlay_mode = PlayerOverlayMode::Settings;
    core.settings_selected = 0;
    core.handle_mouse_wheel(-1, &mut audio);
    assert_eq!(core.settings_selected, 1);
    core.handle_mouse_wheel(1, &mut audio);
    assert_eq!(core.settings_selected, 0);

    core.overlay_mode = PlayerOverlayMode::SaveSlot;
    core.load_slot_selected = 0;
    core.handle_mouse_wheel(-1, &mut audio);
    assert_eq!(core.load_slot_selected, 6);

    core.open_flowchart(PlayerOverlayMode::TitleMenu);
    core.pan_flowchart(32.0, 48.0);
    assert!(core.flowchart_scroll.0 >= 32.0);
    assert!(core.flowchart_scroll.1 >= 48.0);
    core.set_flowchart_search("CH_001");
    assert!(!core.matching_flowchart_indices().is_empty());
    core.clear_flowchart_search();
    assert_eq!(core.matching_flowchart_indices().len(), 2);

    // 9. Confirm dialog pointer click on HIT_CONFIRM_OK deletes slot
    core.save_slot(0);
    assert!(core.save_manager.slot_path(0).is_file());
    core.overlay_mode = PlayerOverlayMode::SaveSlot;
    core.choice_hit_rects = vec![UiHitRect {
        index: HIT_DELETE_BASE + 1,
        rect: [100.0, 40.0, 30.0, 18.0],
    }];
    let _ = core.handle_pointer_tap(220.0, 96.0, &mut audio);
    assert_eq!(
        core.pending_confirm,
        Some((PendingConfirmAction::DeleteSave(0), false))
    );
    core.choice_hit_rects = vec![UiHitRect {
        index: HIT_CONFIRM_OK,
        rect: [260.0, 150.0, 100.0, 22.0],
    }];
    let _ = core.handle_pointer_tap(600.0, 320.0, &mut audio);
    assert!(core.pending_confirm.is_none());
    assert!(!core.save_manager.slot_path(0).exists());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gen3_free_photo_studio_costume_stage_filter_camera_and_hide_hud() {
    use crate::gen3_catalog::{
        Gen3CostumeCatalogEntry, Gen3FreePhotoCatalog, Gen3StageCatalogEntry,
    };
    use crate::save::SaveSnapshot;
    use ogw_gfx::{HIT_ACTION_M, HIT_ACTION_N, HIT_ACTION_O};
    use ogw_script::{MotionKind, MotionListCsv, MotionListEntry};
    use std::collections::BTreeMap;

    let base = std::env::temp_dir().join(format!(
        "ogw_m18_fp_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    let mut motion_lists = BTreeMap::new();
    motion_lists.insert(
        "adv_kiri_a".to_string(),
        MotionListCsv {
            entries: vec![
                MotionListEntry {
                    motion_name: "KIR_IDLE_A".into(),
                    kind: MotionKind::Idle,
                    clip_stem: "kir_idle_a".into(),
                },
                MotionListEntry {
                    motion_name: "KIR_WAVE_B".into(),
                    kind: MotionKind::Behave,
                    clip_stem: "kir_wave_b".into(),
                },
            ],
        },
    );
    motion_lists.insert(
        "adv_ayas_a".to_string(),
        MotionListCsv {
            entries: vec![MotionListEntry {
                motion_name: "AYA_IDLE_A".into(),
                kind: MotionKind::Idle,
                clip_stem: "aya_idle_a".into(),
            }],
        },
    );

    core.gen3_free_photo_catalog = Some(Gen3FreePhotoCatalog {
        costumes: vec![
            Gen3CostumeCatalogEntry {
                heroine_name: "Kirino".into(),
                costume_name: "School Uniform".into(),
                call_name: "kir_uni".into(),
                model_bundle_stem: Some("kirino_uni_a".into()),
                motion_bundle_stem: Some("adv_kiri_a".into()),
                thumbnail_name: None,
                // Only stages 0 and 2 allowed
                stage_allowed: vec![true, false, true],
            },
            Gen3CostumeCatalogEntry {
                heroine_name: "Ayase".into(),
                costume_name: "Casual Dress".into(),
                call_name: "aya_clo".into(),
                model_bundle_stem: Some("ayase_clo_a".into()),
                motion_bundle_stem: Some("adv_ayas_a".into()),
                thumbnail_name: None,
                // All false -> gracefully allow all stages
                stage_allowed: vec![false, false, false],
            },
            Gen3CostumeCatalogEntry {
                heroine_name: "Kuroneko".into(),
                costume_name: "Gothic".into(),
                call_name: "kur_gos".into(),
                model_bundle_stem: Some("kuroneko_clo_a".into()),
                motion_bundle_stem: None,
                thumbnail_name: None,
                // Empty -> gracefully allow all stages
                stage_allowed: vec![],
            },
        ],
        stages: vec![
            Gen3StageCatalogEntry {
                index: 0,
                display_name: "Classroom".into(),
                call_name: "st0".into(),
                bg_texture: None,
                stage_bundle_stem: Some("stage001_classroom".into()),
            },
            Gen3StageCatalogEntry {
                index: 1,
                display_name: "Beach".into(),
                call_name: "st1".into(),
                bg_texture: None,
                stage_bundle_stem: Some("stage005_sea".into()),
            },
            Gen3StageCatalogEntry {
                index: 2,
                display_name: "Park".into(),
                call_name: "st2".into(),
                bg_texture: None,
                stage_bundle_stem: Some("stage003_park".into()),
            },
        ],
        accessories: Vec::new(),
        heroine_defaults: Vec::new(),
        motion_lists,
    });

    assert!(core.gen3_free_photo_catalog().is_some());
    assert!(core
        .available_gallery_tabs()
        .contains(&GalleryTab::FreePhoto));

    core.open_gallery_tab(GalleryTab::FreePhoto, PlayerOverlayMode::TitleMenu);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Gallery);
    assert_eq!(core.active_gallery_tab(), GalleryTab::FreePhoto);
    assert_eq!(core.gallery_ui.free_photo.costume_index, 0);
    assert_eq!(core.gallery_ui.free_photo.stage_index, 0);
    assert_eq!(core.gallery_ui.free_photo.active_motions.len(), 2);

    // Stage cycling skips disallowed index 1 for costume 0 (0 -> 2 -> 0)
    core.step_gen3_free_photo_stage(1);
    assert_eq!(core.gallery_ui.free_photo.stage_index, 2);
    core.step_gen3_free_photo_stage(1);
    assert_eq!(core.gallery_ui.free_photo.stage_index, 0);

    // Motion clip & facial expression cycling drive actor state
    core.step_gen3_free_photo_motion(1);
    assert_eq!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .motion_name
            .as_deref(),
        Some("KIR_WAVE_B")
    );
    core.step_gen3_free_photo_expression(2);
    assert_eq!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .expression
            .as_deref(),
        Some("Happy")
    );
    assert_eq!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .face_clip_name
            .as_deref(),
        Some("kirino_laugh")
    );

    // Switch to costume 1 (all-false stage_allowed -> all 3 stages allowed)
    core.step_gen3_free_photo_costume(1);
    assert_eq!(core.gallery_ui.free_photo.costume_index, 1);
    core.step_gen3_free_photo_stage(1);
    assert_eq!(core.gallery_ui.free_photo.stage_index, 1);
    assert_eq!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .motion_name
            .as_deref(),
        Some("AYA_IDLE_A")
    );

    // Switch to costume 2 (empty stage_allowed -> all 3 stages allowed)
    core.step_gen3_free_photo_costume(1);
    assert_eq!(core.gallery_ui.free_photo.costume_index, 2);
    core.step_gen3_free_photo_stage(1);
    assert_eq!(core.gallery_ui.free_photo.stage_index, 2);

    // Camera orbit, pan, pinch zoom, mouse wheel zoom, auto-turntable tick, and reset
    let initial_yaw = core.gallery_ui.free_photo.yaw_deg;
    let initial_pitch = core.gallery_ui.free_photo.pitch_deg;
    assert!(core.handle_pointer_drag(40.0, 20.0, false));
    assert!((core.gallery_ui.free_photo.yaw_deg - initial_yaw).abs() > 1.0);
    assert!((core.gallery_ui.free_photo.pitch_deg - initial_pitch).abs() > 1.0);

    assert!(core.handle_pointer_drag(50.0, -30.0, true));
    assert!(core.gallery_ui.free_photo.pan_x.abs() > 0.01);
    assert!(core.gallery_ui.free_photo.pan_y.abs() > 0.01);

    let zoom_before = core.gallery_ui.free_photo.zoom_distance;
    assert!(core.handle_pinch_zoom(0.25));
    assert!(core.gallery_ui.free_photo.zoom_distance < zoom_before);
    let zoom_after_pinch = core.gallery_ui.free_photo.zoom_distance;
    core.handle_mouse_wheel(-2, &mut audio);
    assert!(core.gallery_ui.free_photo.zoom_distance > zoom_after_pinch);

    // Auto-turntable advances yaw + actor clip time during tick()
    core.handle_gen3_free_photo_action_button(HIT_ACTION_N, &mut audio);
    assert!(core.gallery_ui.free_photo.auto_turntable);
    let yaw_t0 = core.gallery_ui.free_photo.yaw_deg;
    core.tick(0.05, &mut audio).unwrap();
    assert!((core.gallery_ui.free_photo.yaw_deg - yaw_t0).abs() > 0.1);
    assert!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .clip_time_secs
            > 0.0
    );

    // Reset camera restores defaults
    core.handle_gen3_free_photo_action_button(HIT_ACTION_O, &mut audio);
    assert!((core.gallery_ui.free_photo.yaw_deg - 0.0).abs() < 1e-4);
    assert!((core.gallery_ui.free_photo.pan_x - 0.0).abs() < 1e-4);
    assert!((core.gallery_ui.free_photo.pan_y - 0.0).abs() < 1e-4);
    assert!((core.gallery_ui.free_photo.zoom_distance - 2.65).abs() < 1e-4);

    // Hide HUD photo mode toggles via H key, CancelOrHideUi restores without leaving Gallery,
    // and HIT_ACTION_M button toggles it cleanly too.
    assert!(!core.gallery_ui.free_photo.hud_hidden);
    core.handle_action(PlayerAction::ToggleUiHidden, &mut audio);
    assert!(core.gallery_ui.free_photo.hud_hidden);
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert!(!core.gallery_ui.free_photo.hud_hidden);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Gallery);
    core.handle_gen3_free_photo_action_button(HIT_ACTION_M, &mut audio);
    assert!(core.gallery_ui.free_photo.hud_hidden);
    core.handle_gen3_free_photo_action_button(HIT_ACTION_M, &mut audio);
    assert!(!core.gallery_ui.free_photo.hud_hidden);

    // CancelOrHideUi when HUD is visible exits Gallery back to return_mode
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gen3_sns_timeline_route_switching_and_scrolling_work() {
    use crate::gen3_catalog::{Gen3SnsCatalog, Gen3SnsRouteCatalog};
    use crate::save::SaveSnapshot;
    use ogw_script::{SnsEventTriggerEntry, SnsPostEntry, SnsRecordKind, SnsScheduleEntry};

    let base = std::env::temp_dir().join(format!(
        "ogw_m18_sns_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    let route_names = [
        "csv01_kirino",
        "csv02_kuroneko",
        "csv03_ayase",
        "csv04_kanako",
        "csv05_manami",
    ];
    let routes: Vec<Gen3SnsRouteCatalog> = route_names
        .iter()
        .enumerate()
        .map(|(ridx, name)| Gen3SnsRouteCatalog {
            route_index: ridx,
            route_name: (*name).to_string(),
            posts: (0..6)
                .map(|pidx| SnsPostEntry {
                    kind: if pidx == 0 {
                        SnsRecordKind::Select
                    } else {
                        SnsRecordKind::Chat
                    },
                    thread_id: format!("TH_{ridx}_{pidx}"),
                    speaker_code: name.split('_').nth(1).unwrap_or("kir").to_string(),
                    icon_expr_id: pidx as u16,
                    body_text: format!("Synthetic post {pidx} on route {ridx}"),
                    extra_tags: vec!["TAG_A".into()],
                })
                .collect(),
            schedule: vec![SnsScheduleEntry {
                thread_id: format!("TH_{ridx}_0"),
                slot_or_priority: 1,
                flag_a: 0,
                flag_b: 0,
                month: (ridx + 4) as u8,
                reserved: 0,
            }],
            b_event_triggers: vec![SnsEventTriggerEntry {
                event_script_stem: format!("TH_{ridx}_0"),
                param: 0,
                start_month: 4,
                start_day: 1,
                end_month: 4,
                end_day: 15,
                reserved: 0,
                condition_expr: None,
                unlock_hint: None,
            }],
            sa_event_triggers: Vec::new(),
        })
        .collect();

    core.gen3_sns_catalog = Some(Gen3SnsCatalog {
        env: None,
        routes,
        avatar_names: vec!["kir_icon_00.dds.phyre".into()],
    });

    assert!(core.gen3_sns_catalog().is_some());
    assert!(core.available_gallery_tabs().contains(&GalleryTab::Sns));

    core.open_gallery_tab(GalleryTab::Sns, PlayerOverlayMode::TitleMenu);
    assert_eq!(core.active_gallery_tab(), GalleryTab::Sns);
    assert_eq!(core.gallery_ui.sns.route_index, 0);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);

    // Keyboard Down/Up scrolling
    core.handle_action(PlayerAction::NavigateDown, &mut audio);
    assert_eq!(core.gallery_ui.sns.scroll_index, 1);
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);

    // Mouse wheel & pointer drag scrolling
    core.handle_mouse_wheel(-1, &mut audio);
    assert_eq!(core.gallery_ui.sns.scroll_index, 1);
    core.last_viewport = ViewportRect::fit_aspect(960, 544);
    assert!(core.handle_pointer_drag(0.0, -120.0, false));
    assert!(core.gallery_ui.sns.scroll_index >= 2);
    assert!(core.handle_pointer_drag(0.0, 200.0, false));
    assert!(core.gallery_ui.sns.scroll_index <= 1);

    // Route switching via NavigateRight/Left across all 5 routes resets scroll index
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.gallery_ui.sns.route_index, 1);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);
    core.handle_action(PlayerAction::NavigateLeft, &mut audio);
    core.handle_action(PlayerAction::NavigateLeft, &mut audio);
    assert_eq!(core.gallery_ui.sns.route_index, 4);

    // Cancel exits back to TitleMenu
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gen3_free_photo_v2_accessory_crossfade_and_snap_lifecycle() {
    use crate::assets::{Gen3PhyreModelBundle, Gen3PhyrePart, Gen3PhyrePartRole};
    use crate::gen3_catalog::{
        match_gen3_accessory_bundle_stem, Gen3AccessoryCatalogEntry, Gen3CostumeCatalogEntry,
        Gen3FreePhotoCatalog, Gen3StageCatalogEntry,
    };
    use crate::save::SaveSnapshot;
    use ogw_gfx::hub_ui::{HIT_ACTION_P, HIT_ACTION_Q, HIT_ACTION_R};
    use ogw_gfx::{mat4_identity, PhyreMesh, PhyreSkeleton};
    use ogw_script::{MotionKind, MotionListCsv, MotionListEntry};
    use std::collections::{BTreeMap, HashMap};
    use std::sync::Arc;

    // 1. Catalog bundle stem matching resolves heroine-specific & shared ALL_* accessories.
    let available = vec![
        "acc_kirino_acce_headphone".to_string(),
        "acc_ayase_acce_headphone".to_string(),
        "acc_kirino_swi_glasses".to_string(),
        "acc_kuroneko_swi_garland".to_string(),
        "acc_manami_acce_glasses".to_string(),
        "acc_manami_bat_headband".to_string(),
    ];
    assert_eq!(
        match_gen3_accessory_bundle_stem(
            "kiri_headphone.dds.phyre",
            "HeroA_Headphone",
            None,
            &available
        )
        .as_deref(),
        Some("acc_kirino_acce_headphone")
    );
    assert_eq!(
        match_gen3_accessory_bundle_stem(
            "all_hanakazari.dds.phyre",
            "ALL_Flower",
            Some("ayase"),
            &available
        )
        .as_deref(),
        Some("acc_kuroneko_swi_garland")
    );
    assert_eq!(
        match_gen3_accessory_bundle_stem(
            "all_megane.dds.phyre",
            "ALL_Glasses",
            Some("manami"),
            &available
        )
        .as_deref(),
        Some("acc_manami_acce_glasses")
    );
    assert_eq!(
        match_gen3_accessory_bundle_stem(
            "all_headband.dds.phyre",
            "ALL_Headband",
            Some("kirino"),
            &available
        )
        .as_deref(),
        Some("acc_manami_bat_headband")
    );
    assert_eq!(
        match_gen3_accessory_bundle_stem("unknown_item.dds.phyre", "Unknown", None, &available),
        None
    );

    let base = std::env::temp_dir().join(format!(
        "ogw_m19_fp_v2_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    let mut motion_lists = BTreeMap::new();
    motion_lists.insert(
        "adv_kiri_a".to_string(),
        MotionListCsv {
            entries: vec![
                MotionListEntry {
                    motion_name: "SYNTH_IDLE_A".into(),
                    kind: MotionKind::Idle,
                    clip_stem: "synth_idle_a".into(),
                },
                MotionListEntry {
                    motion_name: "SYNTH_WAVE_B".into(),
                    kind: MotionKind::Behave,
                    clip_stem: "synth_wave_b".into(),
                },
            ],
        },
    );

    core.gen3_free_photo_catalog = Some(Gen3FreePhotoCatalog {
        costumes: vec![Gen3CostumeCatalogEntry {
            heroine_name: "Kirino".into(),
            costume_name: "Uniform".into(),
            call_name: "kir_uni".into(),
            model_bundle_stem: Some("kirino_uni_a".into()),
            motion_bundle_stem: Some("adv_kiri_a".into()),
            thumbnail_name: None,
            stage_allowed: vec![true],
        }],
        stages: vec![Gen3StageCatalogEntry {
            index: 0,
            display_name: "Studio".into(),
            call_name: "st0".into(),
            bg_texture: None,
            stage_bundle_stem: None,
        }],
        accessories: vec![
            Gen3AccessoryCatalogEntry {
                label: "Headphones".into(),
                thumbnail_name: "kiri_headphone.dds.phyre".into(),
                bundle_stem: Some("acc_kirino_acce_headphone".into()),
            },
            Gen3AccessoryCatalogEntry {
                label: "Glasses".into(),
                thumbnail_name: "all_megane.dds.phyre".into(),
                bundle_stem: Some("acc_manami_acce_glasses".into()),
            },
        ],
        heroine_defaults: Vec::new(),
        motion_lists,
    });

    core.open_gallery_tab(GalleryTab::FreePhoto, PlayerOverlayMode::TitleMenu);
    assert_eq!(core.gen3_free_photo_accessory_count(), 2);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 0);

    // 2. Accessory cycling (0 -> 1 -> 2 -> 0) and clearing actor.accessories on None.
    core.handle_gen3_free_photo_action_button(HIT_ACTION_R, &mut audio);
    assert_eq!(core.gallery_ui.free_photo.focused_row, 4);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 1);
    // Attach a synthetic accessory bundle and verify selecting None clears it.
    let synth_acc = Arc::new(Gen3PhyreModelBundle {
        bundle_name: "acc_synth".into(),
        meshes: Vec::new(),
        parts: Vec::new(),
        textures: HashMap::new(),
        texture_alpha_modes: HashMap::new(),
    });
    core.gallery_ui
        .free_photo
        .actor
        .as_mut()
        .unwrap()
        .accessories
        .push(synth_acc);
    assert_eq!(
        core.gallery_ui
            .free_photo
            .actor
            .as_ref()
            .unwrap()
            .accessories
            .len(),
        1
    );
    core.handle_gen3_free_photo_action_button(HIT_ACTION_R, &mut audio);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 2);
    core.handle_gen3_free_photo_action_button(HIT_ACTION_R, &mut audio);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 0);
    assert!(core
        .gallery_ui
        .free_photo
        .actor
        .as_ref()
        .unwrap()
        .accessories
        .is_empty());

    // Reverse wrap (0 -> 2) and direct select helper
    core.handle_gen3_free_photo_action_button(HIT_ACTION_Q, &mut audio);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 2);
    core.select_gen3_free_photo_accessory(0);
    assert_eq!(core.gallery_ui.free_photo.accessory_index, 0);

    // 3. Pose cross-fade snapshots body pose on motion switch, advances, and clears after 0.30s.
    let synth_mesh = Arc::new(PhyreMesh {
        submeshes: Vec::new(),
        bounds_min: [0.0; 3],
        bounds_max: [1.0; 3],
        texture_refs: Vec::new(),
        asset_refs: Vec::new(),
        skeleton: Some(PhyreSkeleton {
            inverse_bind_matrices: vec![mat4_identity()],
            default_pose: vec![mat4_identity()],
            current_pose: vec![mat4_identity()],
            matrix_names: vec!["root".into()],
            matrix_parents: vec![-1],
        }),
        nodes: Vec::new(),
        materials: Vec::new(),
        import_refs: Vec::new(),
    });
    core.gallery_ui.free_photo.actor.as_mut().unwrap().bundle =
        Some(Arc::new(Gen3PhyreModelBundle {
            bundle_name: "synth_body".into(),
            meshes: Vec::new(),
            parts: vec![Gen3PhyrePart {
                mesh_name: "synth_body.dae.phyre".into(),
                role: Gen3PhyrePartRole::Body,
                mesh: synth_mesh,
                segment_textures: Vec::new(),
                default_texture_key: None,
            }],
            textures: HashMap::new(),
            texture_alpha_modes: HashMap::new(),
        }));

    core.step_gen3_free_photo_motion(1);
    {
        let actor = core.gallery_ui.free_photo.actor.as_ref().unwrap();
        assert!(actor.prev_body_pose.is_some());
        assert!((actor.blend_duration_secs - 0.30).abs() < 1e-5);
        assert_eq!(actor.blend_elapsed_secs, 0.0);
        assert_eq!(actor.motion_name.as_deref(), Some("SYNTH_WAVE_B"));
    }
    // Tick in 0.10s chunks (player tick clamps dt <= 0.10): midpoint still blending.
    core.tick(0.10, &mut audio).unwrap();
    core.tick(0.05, &mut audio).unwrap();
    {
        let actor = core.gallery_ui.free_photo.actor.as_ref().unwrap();
        assert!(actor.prev_body_pose.is_some());
        assert!(actor.blend_elapsed_secs > 0.10 && actor.blend_elapsed_secs < 0.30);
    }
    core.tick(0.10, &mut audio).unwrap();
    core.tick(0.10, &mut audio).unwrap();
    {
        let actor = core.gallery_ui.free_photo.actor.as_ref().unwrap();
        assert!(actor.prev_body_pose.is_none());
        assert!(actor.blend_elapsed_secs >= actor.blend_duration_secs);
    }

    // 4. Photo-snap lifecycle via HIT_ACTION_P and PlayerAction::SnapFreePhoto.
    core.set_gen3_free_photo_hud_hidden(false);
    core.handle_gen3_free_photo_action_button(HIT_ACTION_P, &mut audio);
    assert!(core.has_pending_free_photo_snap());
    assert!(core.gallery_ui.free_photo.hud_hidden);

    let rgba = vec![255u8; 4 * 4 * 4];
    let saved_path = core.save_free_photo_rgba(4, 4, &rgba).unwrap();
    assert!(!core.has_pending_free_photo_snap());
    assert!(!core.gallery_ui.free_photo.hud_hidden);
    assert!(saved_path.is_file());
    assert!(saved_path.starts_with(save_dir.join("photos")));
    let raw_png = std::fs::read(&saved_path).unwrap();
    let decoded = ogw_gfx::decode_png_rgba(&raw_png).unwrap();
    assert_eq!((decoded.width, decoded.height), (4, 4));
    assert!(core
        .toast_message
        .as_ref()
        .is_some_and(|(m, _)| m.starts_with("Saved photo: ")));

    // When HUD was already hidden before snapping, restore it back to hidden afterwards.
    core.set_gen3_free_photo_hud_hidden(true);
    core.handle_action(PlayerAction::SnapFreePhoto, &mut audio);
    assert!(core.has_pending_free_photo_snap());
    assert!(core.gallery_ui.free_photo.hud_hidden);
    let _ = core.take_free_photo_snap_request().unwrap();
    assert!(!core.has_pending_free_photo_snap());
    assert!(core.gallery_ui.free_photo.hud_hidden);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gen3_sns_avatar_mapping_sheet_crop_and_post_filters() {
    use super::gen3_extras::{crop_tweeticon_cell, match_sns_avatar_name, Gen3SnsPostFilter};
    use crate::gen3_catalog::{Gen3SnsCatalog, Gen3SnsRouteCatalog};
    use crate::save::SaveSnapshot;
    use ogw_gfx::{
        DecodedGim, GimPixelFormat, HIT_ACTION_C, HIT_ACTION_D, HIT_ACTION_E, HIT_ACTION_F,
    };
    use ogw_script::{SnsEventTriggerEntry, SnsPostEntry, SnsRecordKind};

    // 1. Real Gen 3.0 `tweeticon_00..19` mapping + prefix fallback + None fallback.
    let sheet_names: Vec<String> = (0..20)
        .map(|i| format!("tweeticon_{i:02}.dds.phyre"))
        .collect();
    assert_eq!(
        match_sns_avatar_name(&sheet_names, "KYO", 1).as_deref(),
        Some("tweeticon_00.dds.phyre")
    );
    assert_eq!(
        match_sns_avatar_name(&sheet_names, "KIR", 5).as_deref(),
        Some("tweeticon_01.dds.phyre")
    );
    assert_eq!(
        match_sns_avatar_name(&sheet_names, "KUR", 16).as_deref(),
        Some("tweeticon_02.dds.phyre")
    );
    assert_eq!(
        match_sns_avatar_name(&sheet_names, "SAY", 2).as_deref(),
        Some("tweeticon_19.dds.phyre")
    );
    assert_eq!(match_sns_avatar_name(&sheet_names, "ZZZ", 1), None);
    let prefix_names = vec!["kir_icon_02.dds.phyre".to_string()];
    assert_eq!(
        match_sns_avatar_name(&prefix_names, "KIR", 2).as_deref(),
        Some("kir_icon_02.dds.phyre")
    );
    assert_eq!(match_sns_avatar_name(&[], "KIR", 1), None);

    // 2. Expression cell cropping on a synthetic 576×340 5-column sheet.
    let w = 576u32;
    let h = 340u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // Paint cell 0 (row=0, col=0) red and cell 6 (row=1, col=1) green.
    for y in 2..112u32 {
        for x in 2..112u32 {
            let p = ((y * w + x) * 4) as usize;
            rgba[p..p + 4].copy_from_slice(&[220, 40, 40, 255]);
        }
    }
    for y in 114..224u32 {
        for x in 114..224u32 {
            let p = ((y * w + x) * 4) as usize;
            rgba[p..p + 4].copy_from_slice(&[40, 220, 80, 255]);
        }
    }
    let sheet = DecodedGim {
        width: w,
        height: h,
        rgba,
        pixel_format: GimPixelFormat::Rgba8888,
        swizzled: false,
        file_info: None,
    };
    let (idx7, cell7) = crop_tweeticon_cell(&sheet, 7).unwrap();
    assert_eq!(idx7, 6);
    assert_eq!((cell7.width, cell7.height), (110, 110));
    assert_eq!(&cell7.rgba[0..4], &[40, 220, 80, 255]);
    // Empty cell falls back to cell 0
    let (idx_fb, cell_fb) = crop_tweeticon_cell(&sheet, 3).unwrap();
    assert_eq!(idx_fb, 0);
    assert_eq!(&cell_fb.rgba[0..4], &[220, 40, 40, 255]);

    // 3. Post filtering (All / Choices / Events / Photos) + scroll clamping via HIT_ACTION_C..=F.
    let base = std::env::temp_dir().join(format!(
        "ogw_m19_sns_filter_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    let posts = vec![
        SnsPostEntry {
            kind: SnsRecordKind::Select,
            thread_id: "TH_0".into(),
            speaker_code: "KIR".into(),
            icon_expr_id: 1,
            body_text: "Choice 1".into(),
            extra_tags: Vec::new(),
        },
        SnsPostEntry {
            kind: SnsRecordKind::Good,
            thread_id: "TH_0".into(),
            speaker_code: "KYO".into(),
            icon_expr_id: 1,
            body_text: "Good reply".into(),
            extra_tags: Vec::new(),
        },
        SnsPostEntry {
            kind: SnsRecordKind::Chat,
            thread_id: "EV_B_01".into(),
            speaker_code: "KUR".into(),
            icon_expr_id: 1,
            body_text: "Event chat".into(),
            extra_tags: Vec::new(),
        },
        SnsPostEntry {
            kind: SnsRecordKind::Photo,
            thread_id: "TH_PH".into(),
            speaker_code: "AYA".into(),
            icon_expr_id: 1,
            body_text: "Photo post".into(),
            extra_tags: Vec::new(),
        },
        SnsPostEntry {
            kind: SnsRecordKind::Bad,
            thread_id: "TH_1".into(),
            speaker_code: "MAN".into(),
            icon_expr_id: 1,
            body_text: "Bad reply".into(),
            extra_tags: Vec::new(),
        },
        SnsPostEntry {
            kind: SnsRecordKind::Through,
            thread_id: "TH_1".into(),
            speaker_code: "KAN".into(),
            icon_expr_id: 1,
            body_text: "Through reply".into(),
            extra_tags: Vec::new(),
        },
    ];
    core.gen3_sns_catalog = Some(Gen3SnsCatalog {
        env: None,
        routes: vec![Gen3SnsRouteCatalog {
            route_index: 0,
            route_name: "csv01_kirino".into(),
            posts,
            schedule: Vec::new(),
            b_event_triggers: vec![SnsEventTriggerEntry {
                event_script_stem: "EV_B_01".into(),
                param: 0,
                start_month: 5,
                start_day: 1,
                end_month: 5,
                end_day: 10,
                reserved: 0,
                condition_expr: None,
                unlock_hint: None,
            }],
            sa_event_triggers: Vec::new(),
        }],
        avatar_names: sheet_names,
    });

    core.open_gallery_tab(GalleryTab::Sns, PlayerOverlayMode::TitleMenu);
    core.last_viewport = ViewportRect::fit_aspect(960, 544);
    core.choice_hit_rects = vec![
        UiHitRect {
            index: HIT_ACTION_C,
            rect: [10.0, 64.0, 40.0, 14.0],
        },
        UiHitRect {
            index: HIT_ACTION_D,
            rect: [55.0, 64.0, 50.0, 14.0],
        },
        UiHitRect {
            index: HIT_ACTION_E,
            rect: [110.0, 64.0, 45.0, 14.0],
        },
        UiHitRect {
            index: HIT_ACTION_F,
            rect: [160.0, 64.0, 45.0, 14.0],
        },
    ];

    // All: 6 posts, scrolling reaches 5
    core.step_gen3_sns_scroll(10);
    assert_eq!(core.gallery_ui.sns.scroll_index, 5);

    // Tap Choices (HIT_ACTION_D): 4 posts (Select, Good, Bad, Through), scroll resets & clamps to 3
    core.handle_gallery_tap(75.0, 70.0, &mut audio);
    assert_eq!(core.gallery_ui.sns.filter, Gen3SnsPostFilter::Choices);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);
    core.step_gen3_sns_scroll(10);
    assert_eq!(core.gallery_ui.sns.scroll_index, 3);

    // Tap Events (HIT_ACTION_E): 1 post (`EV_B_01`), scroll clamps to 0
    core.handle_gallery_tap(130.0, 70.0, &mut audio);
    assert_eq!(core.gallery_ui.sns.filter, Gen3SnsPostFilter::Events);
    core.step_gen3_sns_scroll(10);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);

    // Tap Photos (HIT_ACTION_F): 1 post, scroll clamps to 0
    core.handle_gallery_tap(180.0, 70.0, &mut audio);
    assert_eq!(core.gallery_ui.sns.filter, Gen3SnsPostFilter::Photos);
    core.step_gen3_sns_scroll(10);
    assert_eq!(core.gallery_ui.sns.scroll_index, 0);

    // Tap All (HIT_ACTION_C): restores all 6 posts
    core.handle_gallery_tap(25.0, 70.0, &mut audio);
    assert_eq!(core.gallery_ui.sns.filter, Gen3SnsPostFilter::All);
    core.step_gen3_sns_scroll(10);
    assert_eq!(core.gallery_ui.sns.scroll_index, 5);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn visual_debug_bounds_toggle_and_human_flag_bundle_roundtrip() {
    let base = std::env::temp_dir().join(format!(
        "ogw_human_flag_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&base.join("saves")), false).unwrap();
    let mut audio = NullAudioBackend::default();
    core.runtime.update(0.016).unwrap();

    // 1. ToggleVisualDebugBounds flips flag and sets toast notification.
    assert!(!core.visual_debug_bounds_visible);
    core.handle_action(PlayerAction::ToggleVisualDebugBounds, &mut audio);
    assert!(core.visual_debug_bounds_visible);
    core.handle_action(PlayerAction::ToggleVisualDebugBounds, &mut audio);
    assert!(!core.visual_debug_bounds_visible);

    // 2. Deterministic bug_key & clean-room note/trace sanitization.
    let raw_note =
        "Portrait clipped near /Users/alice/roms/secret.iso\nline2 C:\\Users\\bob\\g.iso";
    let flag_a = core.build_human_bug_flag(
        HumanFlagCategory::PortraitAlignment,
        HumanFlagSeverity::High,
        raw_note,
        vec!["hit_oob".into(), "hit_oob".into()],
    );
    let flag_b = core.build_human_bug_flag(
        HumanFlagCategory::PortraitAlignment,
        HumanFlagSeverity::High,
        "different note",
        vec![],
    );
    let flag_c = core.build_human_bug_flag(
        HumanFlagCategory::UiOverlap,
        HumanFlagSeverity::High,
        "different category",
        vec![],
    );
    assert_eq!(flag_a.bug_key.len(), 16);
    assert_eq!(flag_a.bug_key, flag_b.bug_key);
    assert_ne!(flag_a.bug_key, flag_c.bug_key);
    assert!(!flag_a.note.contains("/Users/alice"));
    assert!(!flag_a.note.contains("C:\\Users\\bob"));
    assert!(!flag_a.note.contains('\n'));
    assert!(flag_a.note.contains("<local-path>"));
    assert_eq!(flag_a.qa_flag_codes, vec!["hit_oob".to_string()]);
    assert_eq!(flag_a.clean_screenshot, "clean.png");
    assert_eq!(flag_a.annotated_screenshot, "annotated.png");
    // Ensure clean-room VM trace tail never contains raw dialogue strings from the synthetic disc.
    assert!(flag_a
        .vm_trace_tail
        .iter()
        .all(|line| !line.contains("最初のセリフ")));
    assert!(flag_a.repro_command.contains("--script AKYO_0000A"));

    // 3. Bundle writes clean.png, annotated.png, and roundtrip flag.json.
    let clean_bytes = b"clean-png-bytes";
    let annotated_bytes = b"annotated-png-bytes";
    let bundle_dir = write_human_flag_bundle(
        &base.join("human-flags"),
        &flag_a,
        clean_bytes,
        annotated_bytes,
    )
    .unwrap();
    assert_eq!(
        std::fs::read(bundle_dir.join("clean.png")).unwrap(),
        clean_bytes
    );
    assert_eq!(
        std::fs::read(bundle_dir.join("annotated.png")).unwrap(),
        annotated_bytes
    );
    let parsed: HumanBugFlag =
        serde_json::from_slice(&std::fs::read(bundle_dir.join("flag.json")).unwrap()).unwrap();
    assert_eq!(parsed, flag_a);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn human_flag_legacy_deserialization_crud_ppsspp_compare_and_issue_formatting() {
    let base = std::env::temp_dir().join(format!(
        "ogw_human_flag_crud_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let flags_dir = base.join("human-flags");
    std::fs::create_dir_all(&flags_dir).unwrap();

    // 1. Legacy flag.json without the new fields deserializes cleanly.
    let legacy_json = r#"{
        "bug_key": "deadbeef01234567",
        "created_at_unix_secs": 1000,
        "disc_id": "ULJS-00293",
        "generation": "Gen2_0b",
        "overlay_mode": "InGame",
        "script_id": 1,
        "script_stem": "SCR_01",
        "pc": 12,
        "category": "portrait_alignment",
        "severity": "medium",
        "note": "legacy note",
        "visible_layers": 1,
        "visible_portraits": 1,
        "visible_3d_actors": 0,
        "qa_flag_codes": ["ui_quad_oob"],
        "vm_trace_tail": ["1:12 OP 5"],
        "repro_command": "cargo run --release -p ogw-cli -- diagnose <path-to-iso>",
        "clean_screenshot": "clean.png",
        "annotated_screenshot": "annotated.png"
    }"#;
    let legacy: HumanBugFlag = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(legacy.title, None);
    assert_eq!(legacy.status, crate::audit::ReviewStatus::Pending);
    assert_eq!(legacy.updated_at_unix_secs, 0);
    assert_eq!(legacy.ppsspp_screenshot, None);
    assert_eq!(legacy.reference_emulator, None);
    assert_eq!(legacy.effective_reference_emulator(), None);
    assert_eq!(legacy.compare_screenshot, None);
    assert_eq!(legacy.github_issue_url, None);

    // 1b. Legacy flag.json with ppsspp_screenshot and no reference_emulator infers "PPSSPP".
    let legacy_with_ref_json = legacy_json.replace(
        "\"annotated_screenshot\": \"annotated.png\"",
        "\"annotated_screenshot\": \"annotated.png\",\n        \"ppsspp_screenshot\": \"ppsspp.png\"",
    );
    let legacy_with_ref: HumanBugFlag = serde_json::from_str(&legacy_with_ref_json).unwrap();
    assert_eq!(legacy_with_ref.reference_emulator, None);
    assert_eq!(
        legacy_with_ref.effective_reference_emulator(),
        Some("PPSSPP")
    );

    // 1c. Label normalization helpers.
    assert_eq!(
        normalize_reference_emulator_label("ppsspp").as_deref(),
        Some("PPSSPP")
    );
    assert_eq!(
        normalize_reference_emulator_label("  rpcs3  ").as_deref(),
        Some("RPCS3")
    );
    assert_eq!(
        normalize_reference_emulator_label("vita3k").as_deref(),
        Some("Vita3K")
    );
    assert_eq!(
        normalize_reference_emulator_label("CustomEmu /Users/alice/emu").as_deref(),
        Some("CustomEmu <local-path>")
    );
    assert_eq!(normalize_reference_emulator_label("   "), None);
    assert_eq!(reference_emulator_header_label("ppsspp"), "PPSSPP");
    assert_eq!(reference_emulator_header_label("rpcs3"), "RPCS3");
    assert_eq!(reference_emulator_header_label("vita3k"), "VITA3K");
    assert_eq!(reference_emulator_header_label("   "), "PPSSPP");

    // 2. Real PNG encoding + labeled side-by-side comparison PNG composition.
    let red_rgba = [220u8, 40, 40, 255].repeat(16 * 9);
    let blue_rgba = [40u8, 80, 220, 255].repeat(16 * 9);
    let engine_png = ogw_gfx::encode_png_rgba(16, 9, &red_rgba).unwrap();
    let ppsspp_png = ogw_gfx::encode_png_rgba(16, 9, &blue_rgba).unwrap();
    let compare_png = compose_side_by_side_comparison_png(&engine_png, &ppsspp_png).unwrap();
    let compare_ppsspp_labeled =
        compose_side_by_side_comparison_png_labeled(&engine_png, &ppsspp_png, "ppsspp").unwrap();
    let compare_rpcs3 =
        compose_side_by_side_comparison_png_labeled(&engine_png, &ppsspp_png, "rpcs3").unwrap();
    let compare_vita3k =
        compose_side_by_side_comparison_png_labeled(&engine_png, &ppsspp_png, "vita3k").unwrap();
    assert_eq!(compare_png, compare_ppsspp_labeled);

    let decoded_compare = ogw_gfx::decode_png_rgba(&compare_png).unwrap();
    let decoded_rpcs3 = ogw_gfx::decode_png_rgba(&compare_rpcs3).unwrap();
    let decoded_vita3k = ogw_gfx::decode_png_rgba(&compare_vita3k).unwrap();
    assert!(decoded_compare.width >= 480 * 2);
    assert!(decoded_compare.height >= 272);
    assert_eq!(decoded_compare.width, decoded_rpcs3.width);
    assert_eq!(decoded_compare.height, decoded_rpcs3.height);
    assert_eq!(decoded_compare.width, decoded_vita3k.width);
    assert_eq!(decoded_compare.height, decoded_vita3k.height);
    let header_bytes = (decoded_compare.width as usize) * 24 * 4;
    assert_ne!(
        &decoded_compare.rgba[..header_bytes],
        &decoded_rpcs3.rgba[..header_bytes]
    );
    assert_ne!(
        &decoded_compare.rgba[..header_bytes],
        &decoded_vita3k.rgba[..header_bytes]
    );
    assert_ne!(
        &decoded_rpcs3.rgba[..header_bytes],
        &decoded_vita3k.rgba[..header_bytes]
    );

    // 3. write_human_flag_bundle_with_reference writes all files and sanitizes title/note.
    let mut older_flag = legacy.clone();
    older_flag.title = Some("Portrait shifted /Users/alice/rom.iso".to_string());
    older_flag.note = "Check C:\\Users\\bob\\game.iso".to_string();
    let older_dir = write_human_flag_bundle_with_reference(
        &flags_dir,
        &older_flag,
        &engine_png,
        &engine_png,
        Some(&ppsspp_png),
        Some(&compare_png),
    )
    .unwrap();
    assert!(older_dir.join("clean.png").is_file());
    assert!(older_dir.join("annotated.png").is_file());
    assert!(older_dir.join("ppsspp.png").is_file());
    assert!(older_dir.join("compare.png").is_file());

    // Newer bundle without reference initially; attach PPSSPP reference afterwards.
    let mut newer_flag = legacy.clone();
    newer_flag.bug_key = "1122334455667788".to_string();
    newer_flag.created_at_unix_secs = 2000;
    newer_flag.script_stem = "SCR_02".to_string();
    let newer_dir =
        write_human_flag_bundle(&flags_dir, &newer_flag, &engine_png, &engine_png).unwrap();
    assert!(!newer_dir.join("ppsspp.png").exists());
    assert!(!newer_dir.join("compare.png").exists());

    // 4. list_human_flag_bundles returns newest-first with resolved image paths.
    let listed = list_human_flag_bundles(&flags_dir);
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].flag.bug_key, "1122334455667788");
    assert_eq!(listed[1].flag.bug_key, "deadbeef01234567");
    assert!(!listed[1]
        .flag
        .title
        .as_deref()
        .unwrap()
        .contains("/Users/alice"));
    assert!(!listed[1].flag.note.contains("C:\\Users\\bob"));
    assert!(listed[1].ppsspp_image_path.is_some());
    assert!(listed[1].compare_image_path.is_some());
    assert!(listed[0].ppsspp_image_path.is_none());
    assert!(listed[0].compare_image_path.is_none());

    // 5. attach_ppsspp_reference_to_bundle generates ppsspp.png + compare.png and updates flag.json.
    attach_ppsspp_reference_to_bundle(&newer_dir, &mut newer_flag, &ppsspp_png).unwrap();
    assert!(newer_dir.join("ppsspp.png").is_file());
    assert!(newer_dir.join("compare.png").is_file());
    assert_eq!(newer_flag.ppsspp_screenshot.as_deref(), Some("ppsspp.png"));
    assert_eq!(newer_flag.reference_emulator.as_deref(), Some("PPSSPP"));
    assert_eq!(
        newer_flag.compare_screenshot.as_deref(),
        Some("compare.png")
    );
    assert!(newer_flag.updated_at_unix_secs > 0);

    // 5b. attach_reference_to_bundle supports RPCS3 and Vita3K with normalized labels.
    let mut rpcs3_flag = legacy.clone();
    rpcs3_flag.bug_key = "aa22334455667788".to_string();
    rpcs3_flag.created_at_unix_secs = 2100;
    rpcs3_flag.disc_id = "BLJS-10238".to_string();
    let rpcs3_dir =
        write_human_flag_bundle(&flags_dir, &rpcs3_flag, &engine_png, &engine_png).unwrap();
    attach_reference_to_bundle(&rpcs3_dir, &mut rpcs3_flag, &ppsspp_png, "rpcs3").unwrap();
    assert_eq!(rpcs3_flag.ppsspp_screenshot.as_deref(), Some("ppsspp.png"));
    assert_eq!(rpcs3_flag.reference_emulator.as_deref(), Some("RPCS3"));
    assert_eq!(rpcs3_flag.effective_reference_emulator(), Some("RPCS3"));
    assert_eq!(
        std::fs::read(rpcs3_dir.join("compare.png")).unwrap(),
        compare_rpcs3
    );
    let rpcs3_reloaded: HumanBugFlag =
        serde_json::from_slice(&std::fs::read(rpcs3_dir.join("flag.json")).unwrap()).unwrap();
    assert_eq!(rpcs3_reloaded.reference_emulator.as_deref(), Some("RPCS3"));

    let mut vita3k_flag = legacy.clone();
    vita3k_flag.bug_key = "bb22334455667788".to_string();
    vita3k_flag.created_at_unix_secs = 2200;
    vita3k_flag.disc_id = "PCSG-00100".to_string();
    let vita3k_dir =
        write_human_flag_bundle(&flags_dir, &vita3k_flag, &engine_png, &engine_png).unwrap();
    attach_reference_to_bundle(&vita3k_dir, &mut vita3k_flag, &ppsspp_png, "vita3k").unwrap();
    assert_eq!(vita3k_flag.ppsspp_screenshot.as_deref(), Some("ppsspp.png"));
    assert_eq!(vita3k_flag.reference_emulator.as_deref(), Some("Vita3K"));
    assert_eq!(vita3k_flag.effective_reference_emulator(), Some("Vita3K"));
    assert_eq!(
        std::fs::read(vita3k_dir.join("compare.png")).unwrap(),
        compare_vita3k
    );
    let vita3k_reloaded: HumanBugFlag =
        serde_json::from_slice(&std::fs::read(vita3k_dir.join("flag.json")).unwrap()).unwrap();
    assert_eq!(
        vita3k_reloaded.reference_emulator.as_deref(),
        Some("Vita3K")
    );
    let rpcs3_body = format_human_flag_issue_body(&rpcs3_reloaded, &[]);
    assert!(rpcs3_body.contains("Reference Emulator"));
    assert!(rpcs3_body.contains("`RPCS3`"));
    let vita3k_body = format_human_flag_issue_body(&vita3k_reloaded, &[]);
    assert!(vita3k_body.contains("Reference Emulator"));
    assert!(vita3k_body.contains("`Vita3K`"));
    delete_human_flag_bundle(&rpcs3_dir).unwrap();
    delete_human_flag_bundle(&vita3k_dir).unwrap();

    // 6. update_human_flag_bundle sanitizes fields and rejects invalid github_issue_url.
    newer_flag.title = Some("   ".to_string());
    newer_flag.note = "Updated note /home/charlie/dump.iso".to_string();
    newer_flag.status = crate::audit::ReviewStatus::ConfirmedFix;
    newer_flag.github_issue_url = Some("https://evil.example/issue/1".to_string());
    update_human_flag_bundle(&newer_dir, &mut newer_flag).unwrap();
    assert_eq!(newer_flag.title, None);
    assert_eq!(newer_flag.github_issue_url, None);
    assert!(!newer_flag.note.contains("/home/charlie"));

    newer_flag.github_issue_url = Some("https://github.com/org/repo/issues/42".to_string());
    update_human_flag_bundle(&newer_dir, &mut newer_flag).unwrap();
    let reloaded: HumanBugFlag =
        serde_json::from_slice(&std::fs::read(newer_dir.join("flag.json")).unwrap()).unwrap();
    assert_eq!(
        reloaded.github_issue_url.as_deref(),
        Some("https://github.com/org/repo/issues/42")
    );
    assert_eq!(reloaded.status, crate::audit::ReviewStatus::ConfirmedFix);

    // 7. Issue title & body formatting (dedup marker + local path redaction).
    assert_eq!(
        format_human_flag_issue_title(&reloaded),
        "[ULJS-00293] Portrait Alignment @ SCR_02#12"
    );
    let mut titled_flag = reloaded.clone();
    titled_flag.title = Some("Misaligned bustup /Users/alice/test.iso".to_string());
    assert_eq!(
        format_human_flag_issue_title(&titled_flag),
        "[ULJS-00293] Misaligned bustup <local-path>"
    );
    titled_flag.title = Some("[ULJS-00293] Already tagged".to_string());
    assert_eq!(
        format_human_flag_issue_title(&titled_flag),
        "[ULJS-00293] Already tagged"
    );
    titled_flag.vm_trace_tail = vec!["1:12 OP 5 /Users/alice/trace".to_string()];
    let body = format_human_flag_issue_body(
        &titled_flag,
        &[
            ("Clean", "https://github.com/org/repo/releases/clean.png"),
            ("Local", "/Users/alice/secret.png"),
        ],
    );
    assert!(body.contains(&format!(
        "{}{}{}",
        crate::audit::BUG_KEY_MARKER_PREFIX,
        titled_flag.bug_key,
        crate::audit::BUG_KEY_MARKER_SUFFIX
    )));
    assert_eq!(
        crate::audit::extract_bug_key_from_issue_body(&body),
        Some(titled_flag.bug_key.as_str())
    );
    assert!(body.contains("![Clean](https://github.com/org/repo/releases/clean.png)"));
    assert!(body.contains("Reference Emulator"));
    assert!(body.contains("`PPSSPP`"));
    assert!(!body.contains("/Users/alice"));
    assert!(!body.contains("/home/charlie"));

    // 8. delete_human_flag_bundle refuses directory without flag.json, deletes valid bundle.
    let unrelated_dir = base.join("not-a-bundle");
    std::fs::create_dir_all(&unrelated_dir).unwrap();
    let err = delete_human_flag_bundle(&unrelated_dir).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
    assert!(unrelated_dir.is_dir());

    delete_human_flag_bundle(&older_dir).unwrap();
    assert!(!older_dir.exists());
    assert_eq!(list_human_flag_bundles(&flags_dir).len(), 1);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn legacy_vs_modern_ui_mode_defaults_settings_row_14_and_persists() {
    use ogw_gfx::UiThemeMode;

    let base = std::env::temp_dir().join(format!(
        "ogw_ui_theme_mode_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(std::slice::from_ref(&disc), &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // 1. Default mode is Legacy (Native Game UI) with a resolved UI skin.
    assert_eq!(SETTINGS_ROW_COUNT, 20);
    assert!(!core.is_modern_ui());
    assert!(!core.settings.modern_ui);
    assert!(core.resolved_ui_skin.is_some());
    assert!(!core.ui_skin_textures_uploaded);
    {
        let style = core.active_ui_render_style();
        assert_eq!(style.mode, UiThemeMode::Legacy);
        assert!(style.active_legacy_skin().is_some());
    }

    // 2. Navigating to Settings row 14 and toggling flips to Modern UI and persists.
    core.open_settings(PlayerOverlayMode::InGame);
    assert_eq!(core.settings_selected, 0);
    for _ in 0..14 {
        core.handle_action(PlayerAction::NavigateDown, &mut audio);
    }
    assert_eq!(core.settings_selected, 14);
    assert!(!core.set_settings_slider_from_virtual_x(14, 280.0, &mut audio));
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert!(core.settings.modern_ui);
    assert!(core.is_modern_ui());
    {
        let style = core.active_ui_render_style();
        assert_eq!(style.mode, UiThemeMode::Modern);
        assert!(style.active_legacy_skin().is_none());
    }
    let persisted = core.save_manager.load_or_default_settings();
    assert!(persisted.modern_ui);
    assert_eq!(persisted.ui_theme_mode(), UiThemeMode::Modern);

    // Re-opening a fresh player core over the same save_dir loads Modern UI cleanly.
    let mount2 = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let core2 = VnPlayerCore::open(mount2, None, Some(&save_dir), false).unwrap();
    assert!(core2.is_modern_ui());
    assert_eq!(core2.active_ui_render_style().mode, UiThemeMode::Modern);

    // 3. Clicking row 14 in Settings toggles back to Legacy UI and persists.
    core.last_viewport = ViewportRect::fit_aspect(960, 544);
    core.choice_hit_rects = vec![UiHitRect {
        index: 14,
        rect: [16.0, 200.0, 440.0, 21.5],
    }];
    let _ = core.handle_pointer_tap(300.0, 420.0, &mut audio);
    assert!(!core.settings.modern_ui);
    assert!(!core.is_modern_ui());
    {
        let style = core.active_ui_render_style();
        assert_eq!(style.mode, UiThemeMode::Legacy);
        assert!(style.active_legacy_skin().is_some());
    }
    let persisted_legacy = core.save_manager.load_or_default_settings();
    assert!(!persisted_legacy.modern_ui);
    assert_eq!(persisted_legacy.ui_theme_mode(), UiThemeMode::Legacy);

    // 4. Direct helper set_modern_ui toggles & persists cleanly.
    core.set_modern_ui(true);
    assert!(core.is_modern_ui());
    assert!(core.save_manager.load_or_default_settings().modern_ui);
    core.set_modern_ui(false);
    assert!(!core.is_modern_ui());
    assert!(!core.save_manager.load_or_default_settings().modern_ui);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn settings_rows_15_16_17_update_ui_upscale_persist_and_mark_skin_dirty() {
    use ogw_gfx::{UiUpscaleConfig, UiUpscaleMethod};

    let base = std::env::temp_dir().join(format!(
        "ogw_ui_upscale_settings_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(std::slice::from_ref(&disc), &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    assert_eq!(core.ui_upscale_config().method, UiUpscaleMethod::Auto);
    assert_eq!(core.ui_upscale_config().target_scale, 2);
    assert!(core.ui_upscale_config().allow_loose_hd_packs);

    core.open_settings(PlayerOverlayMode::InGame);
    core.ui_skin_textures_uploaded = true;
    core.compositor_cache_dirty = false;
    core.ui_skin_cache_dirty = false;

    // Row 17 (wrap up 3 times from row 0: 0 -> 19 -> 18 -> 17): Loose HD UI Packs ON -> OFF
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 19);
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 18);
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 17);
    assert!(core.runtime.host().vfs().allow_png_overrides());
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert!(!core.settings.allow_loose_hd_packs);
    assert!(!core.runtime.host().vfs().allow_png_overrides());
    assert!(core.compositor_cache_dirty);
    assert!(core.ui_skin_cache_dirty);
    assert!(!core.ui_skin_textures_uploaded);
    assert!(
        !core
            .save_manager
            .load_or_default_settings()
            .allow_loose_hd_packs
    );

    // Row 16: UI Upscale Scale 2x -> 3x -> 4x -> 2x (scoped UI skin eviction only)
    core.ui_skin_textures_uploaded = true;
    core.compositor_cache_dirty = false;
    core.ui_skin_cache_dirty = false;
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 16);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.settings.ui_upscale_scale, 3);
    assert!(!core.compositor_cache_dirty);
    assert!(core.ui_skin_cache_dirty);
    assert!(!core.ui_skin_textures_uploaded);
    assert_eq!(
        core.save_manager
            .load_or_default_settings()
            .ui_upscale_scale,
        3
    );
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.settings.ui_upscale_scale, 4);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.settings.ui_upscale_scale, 2);
    core.handle_action(PlayerAction::NavigateLeft, &mut audio);
    assert_eq!(core.settings.ui_upscale_scale, 4);

    // Row 15: UI Texture Upscale Auto -> LanczosSharpen -> CrispAnime (scoped UI skin eviction only)
    core.ui_skin_textures_uploaded = true;
    core.compositor_cache_dirty = false;
    core.ui_skin_cache_dirty = false;
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 15);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(
        core.settings.effective_ui_upscale_method(),
        UiUpscaleMethod::LanczosSharpen
    );
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(
        core.settings.effective_ui_upscale_method(),
        UiUpscaleMethod::CrispAnime
    );
    assert!(!core.compositor_cache_dirty);
    assert!(core.ui_skin_cache_dirty);
    assert!(!core.ui_skin_textures_uploaded);
    assert!(core.resolved_ui_skin.is_some());
    let persisted = core.save_manager.load_or_default_settings();
    assert_eq!(
        persisted.effective_ui_upscale_method(),
        UiUpscaleMethod::CrispAnime
    );
    assert_eq!(persisted.ui_upscale_scale, 4);
    assert!(!persisted.allow_loose_hd_packs);

    // Re-opening player core preserves all three upscale settings.
    let mount2 = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core2 = VnPlayerCore::open(mount2, None, Some(&save_dir), false).unwrap();
    let cfg2 = core2.ui_upscale_config();
    assert_eq!(cfg2.method, UiUpscaleMethod::CrispAnime);
    assert_eq!(cfg2.target_scale, 4);
    assert!(!cfg2.allow_loose_hd_packs);

    // apply_ui_upscale_config with enabled: false switches method to None and syncs legacy bool.
    core2.apply_ui_upscale_config(
        UiUpscaleConfig {
            enabled: false,
            target_scale: 3,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: true,
        },
        true,
    );
    assert!(!core2.settings.recomp_ui_upscale);
    assert_eq!(
        core2.settings.effective_ui_upscale_method(),
        UiUpscaleMethod::None
    );
    assert_eq!(core2.settings.ui_upscale_scale, 3);
    assert!(core2.settings.allow_loose_hd_packs);
    assert!(core2.runtime.host().vfs().allow_png_overrides());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn settings_rows_18_19_update_scene_upscale_persist_and_propagate_post_fx() {
    use ogw_gfx::SceneUpscaleFilter;

    let base = std::env::temp_dir().join(format!(
        "ogw_scene_upscale_settings_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);

    let mount = MultiDiscMount::open_discs(std::slice::from_ref(&disc), &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    assert_eq!(core.scene_upscale_filter(), SceneUpscaleFilter::Off);
    assert!((core.scene_upscale_strength() - 0.5).abs() < 1e-5);

    core.open_settings(PlayerOverlayMode::InGame);
    // Wrap up once -> row 19 (Scene Sharpen Strength)
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 19);
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert!((core.scene_upscale_strength() - 0.55).abs() < 1e-4);
    assert!(core.set_settings_slider_from_virtual_x(19, 224.0 + 136.0 * 0.8, &mut audio));
    assert!((core.scene_upscale_strength() - 0.8).abs() < 1e-3);

    // Row 18: Scene GPU Sharpen Off -> Cas -> AnimeCrisp -> Off
    core.handle_action(PlayerAction::NavigateUp, &mut audio);
    assert_eq!(core.settings_selected, 18);
    assert!(!core.set_settings_slider_from_virtual_x(18, 280.0, &mut audio));
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    assert_eq!(core.scene_upscale_filter(), SceneUpscaleFilter::Cas);
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.scene_upscale_filter(), SceneUpscaleFilter::AnimeCrisp);

    let persisted = core.save_manager.load_or_default_settings();
    assert_eq!(
        persisted.scene_upscale_filter,
        SceneUpscaleFilter::AnimeCrisp
    );
    assert!((persisted.scene_upscale_strength - 0.8).abs() < 1e-3);

    // Verify PostEffectState wiring preserves defaults and receives settings values.
    let mut post_fx = core.runtime.state().build_post_effect_state();
    assert_eq!(post_fx.scene_upscale_filter, SceneUpscaleFilter::Off);
    post_fx.scene_upscale_filter = core.settings.scene_upscale_filter;
    post_fx.scene_upscale_strength = core.settings.scene_upscale_strength;
    assert_eq!(post_fx.scene_upscale_filter, SceneUpscaleFilter::AnimeCrisp);
    assert!((post_fx.scene_upscale_strength - 0.8).abs() < 1e-3);

    // Non-persisting CLI launch override updates active settings without overwriting settings.json.
    core.apply_scene_upscale_settings(SceneUpscaleFilter::Cas, 0.35, false);
    assert_eq!(core.scene_upscale_filter(), SceneUpscaleFilter::Cas);
    assert!((core.scene_upscale_strength() - 0.35).abs() < 1e-5);
    assert_eq!(
        core.save_manager
            .load_or_default_settings()
            .scene_upscale_filter,
        SceneUpscaleFilter::AnimeCrisp
    );

    let _ = std::fs::remove_dir_all(&base);
}

fn build_single_script_player_disc(root: &Path, insns: &[(u16, &[u8])]) {
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

    let obj0 = build_synthetic_obj("2012/01/01 00:00:00", insns);
    let mut archive = vec![0u8; 16384];
    archive[2048..2048 + obj0.len()].copy_from_slice(&obj0);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm = format!(
        "res.dat 0 16384 0 0 1 \r\n\
         \tscript 2048 8192 0 0 1 \r\n\
         \t\tAASTARTPOINT 2048 4096 0 0 1 \r\n\
         \t\t\t000 2048 4096 0 0 1 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n",
        obj0.len(),
        crc32_mpeg2(&obj0),
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&(insns.len() as u32).to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let z3 = 0u32.to_le_bytes().to_vec();
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
}

fn synthetic_ending_insns() -> (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>) {
    let cal: Vec<u8> = [0i32, 1, 1, 0, 0, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let banner = utf16_prefixed("Bonus unlocked");
    let set_g34: Vec<u8> = [1i32, 34, 0, 1]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    let fade_black: Vec<u8> = [0i32, 0, 255, 1000, 7, 0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    (cal, banner, set_g34, fade_black)
}

#[test]
fn halted_ending_waits_for_fade_and_banner_then_returns_to_title_and_persists_globals() {
    let base = std::env::temp_dir().join(format!(
        "ogw_halted_ending_auto_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    let (cal, banner, set_g34, fade_black) = synthetic_ending_insns();
    build_single_script_player_disc(
        &disc,
        &[
            (1004, &cal),
            (302, &banner),
            (0, &set_g34),
            (202, &fade_black),
            (705, &[0; 4]),
        ],
    );

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // First tick runs through OP 1004, OP 302, OP 0, OP 202, and OP 705 -> Halted.
    core.tick(0.1, &mut audio).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Halted);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(core.runtime.state().calendar_date, Some((0, 1, 1)));
    assert!(core.runtime.state().screen_overlay.is_fading());
    assert!(core.runtime.state().banner_remaining_secs > 0.0);

    // After 1.2s the 1000ms fade has finished, but the 4s unlock banner is still visible.
    for _ in 0..12 {
        core.tick(0.1, &mut audio).unwrap();
    }
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert!(!core.runtime.state().screen_overlay.is_fading());
    assert!(core.runtime.state().banner_remaining_secs > 0.0);

    // Ticking past the remaining banner duration auto-transitions to TitleMenu and persists G[34]=1.
    for _ in 0..30 {
        core.tick(0.1, &mut audio).unwrap();
    }
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);
    assert_eq!(core.system_save.global_vars.get(&34), Some(&1));
    let series_id = core.runtime.logical_series_id().to_string();
    let persisted = core
        .save_manager
        .load_or_init_system_save(&series_id)
        .unwrap();
    assert_eq!(persisted.global_vars.get(&34), Some(&1));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn advance_while_halted_skips_fade_and_banner_to_title_and_persists_system_save() {
    let base = std::env::temp_dir().join(format!(
        "ogw_halted_ending_skip_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    let (cal, banner, set_g34, fade_black) = synthetic_ending_insns();
    build_single_script_player_disc(
        &disc,
        &[
            (1004, &cal),
            (302, &banner),
            (0, &set_g34),
            (202, &fade_black),
            (705, &[0; 4]),
        ],
    );

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    core.tick(0.1, &mut audio).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Halted);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert!(core.runtime.state().screen_overlay.is_fading());
    assert!(core.runtime.state().banner_remaining_secs > 0.0);

    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);
    assert_eq!(core.system_save.global_vars.get(&34), Some(&1));
    let series_id = core.runtime.logical_series_id().to_string();
    let persisted = core
        .save_manager
        .load_or_init_system_save(&series_id)
        .unwrap();
    assert_eq!(persisted.global_vars.get(&34), Some(&1));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn halted_eof_wait_script_returns_to_title_and_resets_gen3_chat_state() {
    use crate::scene::Gen3ChatPanelState;

    let base = std::env::temp_dir().join(format!(
        "ogw_halted_eof_wait_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    let wait_1ms = 1u32.to_le_bytes();
    build_single_script_player_disc(&disc, &[(704, &wait_1ms)]);

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    {
        let g3 = &mut core.runtime.host_mut().state.gen3;
        g3.chat_mode = true;
        g3.chat_bg_slot = Some(Gen3ChatPanelState {
            slot: 99,
            visible: true,
            image_id: 1,
            center_x_1280: 640.0,
            center_y_1280: 360.0,
            native_w: 640.0,
            native_h: 360.0,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: Some("bg.gim".into()),
            texture: None,
        });
        g3.chat_portrait_slot = Some(Gen3ChatPanelState {
            slot: 0,
            visible: true,
            image_id: 2,
            center_x_1280: 640.0,
            center_y_1280: 360.0,
            native_w: 320.0,
            native_h: 360.0,
            scale_pct: 100.0,
            alpha: 1.0,
            texture_path: Some("ch.gim".into()),
            texture: None,
        });
        g3.window_face_path = Some("face.gim".into());
    }

    // Tick 1 executes OP 704 (1ms wait); tick 2 expires the wait, hits EOF -> Halted, and returns to TitleMenu.
    core.tick(0.016, &mut audio).unwrap();
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    core.tick(0.016, &mut audio).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Halted);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);
    let g3 = &core.runtime.state().gen3;
    assert!(!g3.chat_mode);
    assert!(g3.chat_bg_slot.is_none());
    assert!(g3.chat_portrait_slot.is_none());
    assert!(g3.window_face_path.is_none());
    assert!(g3.window_face_texture.is_none());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn gen3_progression_hub_sns_replies_mini_events_save_load_and_ending_to_title() {
    use crate::gen3_catalog::{Gen3SnsCatalog, Gen3SnsRouteCatalog};
    use ogw_script::{SnsEventTriggerEntry, SnsPostEntry, SnsRecordKind, VarScope};
    use ogw_vfs::{build_synthetic_gpda64, GpdaArchive};

    let base = std::env::temp_dir().join(format!(
        "ogw_gen3_hub_progression_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc");
    let save_dir = base.join("saves");
    let usrdir = disc.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(disc.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();

    // Scripts:
    // 0: BST_KIRI0000 -> OP 704 WAIT 1 -> EOF (enters Gen3Hub)
    // 1: DSCH_KIRI0001 -> OP 703 JMP_SCRIPT 2 (BST_KIRI0001)
    // 2: BST_KIRI0001 -> OP 704 WAIT 1 -> EOF (returns to Gen3Hub)
    // 3: HMINIA_KIRI0001 -> OP 704 WAIT 1 -> EOF (mini-event returns to Gen3Hub with stat boost)
    // 4: EDG_KIRI0001 -> OP 705 RETURN (ending returns to TitleMenu, not Gen3Hub)
    let wait_1ms = 1u32.to_le_bytes();
    let jmp_2 = 2u32.to_le_bytes();
    let ret_0 = 0u32.to_le_bytes();
    let obj_wait = build_synthetic_obj("2013/08/01 00:00:00", &[(704, &wait_1ms)]);
    let obj_jmp2 = build_synthetic_obj("2013/08/01 00:00:00", &[(703, &jmp_2)]);
    let obj_ret = build_synthetic_obj("2013/08/01 00:00:00", &[(705, &ret_0)]);
    let dummy_vp = build_synthetic_gpda(&[]);

    let make_script_bundle = |stem: &str, obj: &[u8]| {
        let obj_name = format!("{stem}.obj.gz");
        let vp_name = format!("{stem}.dat.gz");
        build_synthetic_gpda64(&[(&obj_name, obj, 0), (&vp_name, &dummy_vp, 0)])
    };
    let b0 = make_script_bundle("BST_KIRI0000", &obj_wait);
    let b1 = make_script_bundle("DSCH_KIRI0001", &obj_jmp2);
    let b2 = make_script_bundle("BST_KIRI0001", &obj_wait);
    let b3 = make_script_bundle("HMINIA_KIRI0001", &obj_wait);
    let b4 = make_script_bundle("EDG_KIRI0001", &obj_ret);

    let script_dat = build_synthetic_gpda64(&[
        ("BST_KIRI0000.dat", &b0, 0),
        ("DSCH_KIRI0001.dat", &b1, 0),
        ("BST_KIRI0001.dat", &b2, 0),
        ("HMINIA_KIRI0001.dat", &b3, 0),
        ("EDG_KIRI0001.dat", &b4, 0),
    ]);
    let resource_dat = build_synthetic_gpda64(&[("script.dat", &script_dat, 0)]);
    std::fs::write(usrdir.join("RESOURCE.DAT"), &resource_dat).unwrap();

    let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
    let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 1", resource_dat.len())];
    for (i, e) in res_gpda.entries().iter().enumerate() {
        let child_bytes = res_gpda.entry_bytes(i).unwrap();
        let child_gpda = GpdaArchive::parse(child_bytes).unwrap();
        sm_lines.push(format!(
            "\t{} {} {} 0 0 {}",
            e.name,
            e.offset,
            e.size,
            child_gpda.entries().len()
        ));
        for ce in child_gpda.entries() {
            sm_lines.push(format!(
                "\t\t{} {} {} 0",
                ce.name,
                e.offset + ce.offset,
                ce.size
            ));
        }
    }
    let sm_str = sm_lines.join("\r\n") + "\r\n";

    let first_script = build_synthetic_gpda64(&[
        ("zz1.tmp", &[0u8; 4], 0),
        ("zz2.tmp", &[0u8; 4], 0),
        ("zz3.tmp", &[0u8; 4], 0),
    ]);
    let script_names =
        b"BST_KIRI0000\r\nDSCH_KIRI0001\r\nBST_KIRI0001\r\nHMINIA_KIRI0001\r\nEDG_KIRI0001\r\n";
    let event_list_kir = b"ON,2013,5,1,BST_KIRI0001,NORMAL\r\n";
    let first_text = build_synthetic_gpda64(&[
        ("scriptname.txt", script_names, 0),
        ("EventList_01_KIR.csv", event_list_kir, 0),
    ]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // Populate a synthetic SNS route catalog with one interactive thread and one May mini-event.
    core.gen3_sns_catalog = Some(Gen3SnsCatalog {
        env: None,
        routes: vec![Gen3SnsRouteCatalog {
            route_index: 0,
            route_name: "csv01_kirino".into(),
            posts: vec![
                SnsPostEntry {
                    kind: SnsRecordKind::Select,
                    thread_id: "TH_SYNTH_01".into(),
                    speaker_code: "KIR".into(),
                    icon_expr_id: 1,
                    body_text: "Synthetic SNS prompt".into(),
                    extra_tags: Vec::new(),
                },
                SnsPostEntry {
                    kind: SnsRecordKind::Good,
                    thread_id: "TH_SYNTH_01".into(),
                    speaker_code: "KYO".into(),
                    icon_expr_id: 1,
                    body_text: "Synthetic good reply".into(),
                    extra_tags: Vec::new(),
                },
            ],
            schedule: Vec::new(),
            b_event_triggers: vec![SnsEventTriggerEntry {
                event_script_stem: "HMINIA_KIRI0001".into(),
                param: 0,
                start_month: 5,
                start_day: 1,
                end_month: 5,
                end_day: 31,
                reserved: 0,
                condition_expr: None,
                unlock_hint: None,
            }],
            sa_event_triggers: Vec::new(),
        }],
        avatar_names: Vec::new(),
    });

    // 1. BST_KIRI0000 halts -> enters Gen3Hub (not TitleMenu) and marks BST_KIRI0000 complete.
    core.runtime.vm_mut().set_var(VarScope::Local, 400, 0);
    core.tick(0.016, &mut audio).unwrap();
    core.tick(0.016, &mut audio).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Halted);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Gen3Hub);
    assert!(core.runtime.state().gen3.progression.hub_active);
    assert!(core
        .runtime
        .state()
        .gen3
        .progression
        .completed_scripts
        .contains("BST_KIRI0000"));

    // 2. Navigate to SNS pane and submit GOOD reply -> boosts L[500], L[501], L[503], L[504].
    core.handle_action(PlayerAction::NavigateRight, &mut audio);
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 500), 25);
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 501), 5);
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 503), 10);
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 504), 2);
    assert!(core
        .runtime
        .state()
        .gen3
        .progression
        .replied_sns_threads
        .contains_key("TH_SYNTH_01"));

    // 3. Quick Save + Quick Load round-trip restores Gen3Hub and progression state.
    core.quick_save();
    core.overlay_mode = PlayerOverlayMode::TitleMenu;
    core.quick_load(&mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Gen3Hub);
    assert!(core.runtime.state().gen3.progression.hub_active);
    assert!(core
        .runtime
        .state()
        .gen3
        .progression
        .replied_sns_threads
        .contains_key("TH_SYNTH_01"));
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 503), 10);

    // 4. Switch back to Events pane, select mini-event (index 1: HMINIA_KIRI0001), launch & complete.
    core.handle_action(PlayerAction::NavigateLeft, &mut audio);
    core.handle_action(PlayerAction::NavigateDown, &mut audio);
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    assert_eq!(core.runtime.vm().state().script_id, 3);
    core.tick(0.016, &mut audio).unwrap();
    core.tick(0.016, &mut audio).unwrap();
    assert_eq!(core.overlay_mode, PlayerOverlayMode::Gen3Hub);
    assert!(core
        .runtime
        .state()
        .gen3
        .progression
        .completed_scripts
        .contains("HMINIA_KIRI0001"));
    // Mini-event completion boosts heroine affection/params while preserving earlier SNS gains.
    assert!(core.runtime.vm().get_var(VarScope::Local, 503) >= 15);

    // 5. Launch next main story event (index 0: DSCH_KIRI0001 -> jumps to BST_KIRI0001) preserving L[503].
    let fav_before = core.runtime.vm().get_var(VarScope::Local, 503);
    core.handle_action(PlayerAction::Advance, &mut audio);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::InGame);
    // DSCH_KIRI0001 immediately jumps to script 2 (BST_KIRI0001) and waits 1ms.
    assert_eq!(core.runtime.vm().state().script_id, 2);
    assert_eq!(core.runtime.vm().get_var(VarScope::Local, 503), fav_before);

    // 6. Ending script (EDG_KIRI0001) halts -> returns to TitleMenu (not Gen3Hub).
    core.runtime.start_script_id(4).unwrap();
    core.overlay_mode = PlayerOverlayMode::InGame;
    core.tick(0.016, &mut audio).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Halted);
    assert_eq!(core.overlay_mode, PlayerOverlayMode::TitleMenu);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn save_slot_cache_invalidation_and_has_any_save_cache() {
    use crate::save::SaveSnapshot;
    let base = std::env::temp_dir().join(format!(
        "ogw_save_cache_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();

    assert!(!core.has_any_save_cached());
    assert_eq!(core.cached_has_any_save, Some(false));

    core.ensure_save_slots_cached();
    assert!(core.cached_save_slots.as_ref().unwrap().is_empty());
    assert!(core.cached_quicksave_info.as_ref().unwrap().is_none());

    // Saving invalidates cached metadata and thumbnail row.
    core.save_slot(0);
    assert!(core.cached_save_slots.is_none());
    assert!(core.cached_has_any_save.is_none());
    assert!(core.has_any_save_cached());

    core.ensure_save_slots_cached();
    assert_eq!(core.cached_save_slots.as_ref().unwrap().len(), 1);

    // Opening Save/Load overlay invalidates metadata cache so external changes are picked up.
    core.open_load_slot_overlay(PlayerOverlayMode::TitleMenu);
    assert!(core.cached_save_slots.is_none());
    assert!(core.cached_quicksave_info.is_none());

    // Deleting a slot invalidates cache and clears thumbnail upload tracking.
    core.slot_thumb_gpu_uploaded.insert(1, (123, 0));
    assert!(core.delete_save_slot(0));
    assert!(core.cached_save_slots.is_none());
    assert!(!core.slot_thumb_gpu_uploaded.contains_key(&1));
    assert!(!core.has_any_save_cached());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn title_backdrop_is_pre_cropped_once_on_reload() {
    use crate::assets::ResolvedGimAsset;
    use ogw_gfx::{DecodedGim, GimPixelFormat};
    use std::sync::Arc;

    let base = std::env::temp_dir().join(format!(
        "ogw_title_crop_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc1");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&base.join("saves")), false).unwrap();

    let mut rgba = vec![0u8; 512 * 272 * 4];
    for y in 0..272usize {
        for x in 0..512usize {
            let off = (y * 512 + x) * 4;
            rgba[off] = if x < 480 { 0x42 } else { 0xFF };
            rgba[off + 3] = 255;
        }
    }
    let asset = ResolvedGimAsset {
        path: "synth/title_bg.gim".into(),
        layers: Arc::new(vec![DecodedGim {
            width: 512,
            height: 272,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        }]),
    };
    core.title_backdrop = Some(asset);
    pre_crop_title_backdrop(&mut core.title_backdrop);
    let cropped = core
        .title_backdrop
        .as_ref()
        .unwrap()
        .layers
        .first()
        .unwrap();
    assert_eq!(cropped.width, 480);
    assert_eq!(cropped.height, 272);
    assert_eq!(cropped.rgba.len(), 480 * 272 * 4);
    assert_eq!(cropped.rgba[0], 0x42);
    assert_eq!(cropped.rgba[479 * 4], 0x42);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn debounced_settings_save_flushes_on_tick_and_on_close() {
    let base = std::env::temp_dir().join(format!(
        "ogw_settings_debounce_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc1");
    let save_dir = base.join("saves");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&save_dir), false).unwrap();
    let mut audio = NullAudioBackend::default();

    let settings_path = save_dir.join("settings.json");
    assert!(!settings_path.exists());

    // Dragging a slider schedules a debounced write rather than hitting disk immediately.
    assert!(core.set_settings_slider_from_virtual_x(0, 292.0, &mut audio));
    assert!(!settings_path.exists());
    assert!(core.needs_continuous_redraw());

    // Ticking briefly keeps the debounce pending; ticking past 0.35s flushes to disk.
    core.tick(0.10, &mut audio).unwrap();
    assert!(!settings_path.exists());
    for _ in 0..4 {
        core.tick(0.10, &mut audio).unwrap();
    }
    assert!(settings_path.is_file());
    assert!(core.settings_save_dirty_secs.is_none());

    // Closing Settings flushes a pending slider change immediately without waiting for timer.
    core.open_settings(PlayerOverlayMode::TitleMenu);
    assert!(core.set_settings_slider_from_virtual_x(1, 360.0, &mut audio));
    assert!(core.settings_save_dirty_secs.is_some());
    core.handle_action(PlayerAction::CancelOrHideUi, &mut audio);
    assert!(core.settings_save_dirty_secs.is_none());
    let reloaded = core.save_manager.load_or_default_settings();
    assert!((reloaded.bgm_volume - 1.0).abs() < 1e-3);

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn needs_continuous_redraw_distinguishes_static_and_animated_screens() {
    let base = std::env::temp_dir().join(format!(
        "ogw_redraw_test_{}_{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let disc = base.join("disc1");
    build_m7_synthetic_disc(&disc);
    let mount = MultiDiscMount::open_discs(&[disc], &[], false).unwrap();
    let mut core = VnPlayerCore::open(mount, None, Some(&base.join("saves")), false).unwrap();
    let mut audio = NullAudioBackend::default();

    // Static overlays return false when no toast or debounce is active.
    core.enter_title_screen(&mut audio);
    core.transition_snapshot_dirty = false;
    assert!(!core.needs_continuous_redraw());

    // Active toast keeps redraw active until it expires.
    core.notify("Hello");
    assert!(core.needs_continuous_redraw());
    core.toast_message = None;
    assert!(!core.needs_continuous_redraw());

    core.overlay_mode = PlayerOverlayMode::SaveSlot;
    assert!(!core.needs_continuous_redraw());
    core.overlay_mode = PlayerOverlayMode::LoadSlot;
    assert!(!core.needs_continuous_redraw());
    core.overlay_mode = PlayerOverlayMode::Flowchart;
    assert!(!core.needs_continuous_redraw());
    core.overlay_mode = PlayerOverlayMode::Settings;
    assert!(!core.needs_continuous_redraw());
    core.overlay_mode = PlayerOverlayMode::Gen3Hub;
    assert!(!core.needs_continuous_redraw());

    // Gallery static tabs return false; Clock Mode returns true.
    core.overlay_mode = PlayerOverlayMode::Gallery;
    core.gallery_ui.tab = GalleryTab::Cg;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.tab = GalleryTab::Music;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.tab = GalleryTab::Movies;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.tab = GalleryTab::Sns;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.tab = GalleryTab::ToradoraExtras;
    core.gallery_ui.toradora_tab = ToradoraExtraTab::VoiceGallery;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.toradora_tab = ToradoraExtraTab::MpClock;
    assert!(core.needs_continuous_redraw());
    core.gallery_ui.toradora_tab = ToradoraExtraTab::CardAlbum;
    core.gallery_ui.card_auto_spin = false;
    core.gallery_ui.card_rig_preview = None;
    assert!(!core.needs_continuous_redraw());
    core.gallery_ui.card_auto_spin = true;
    assert!(core.needs_continuous_redraw());

    // In-game typewriter reveal returns true, settled static dialogue returns false.
    core.overlay_mode = PlayerOverlayMode::InGame;
    core.runtime.start_script_id(1).unwrap();
    core.runtime.update(0.016).unwrap();
    assert_eq!(*core.runtime.block(), RuntimeBlock::Dialogue);
    assert!(core.needs_continuous_redraw());
    if let Some(ref mut dlg) = core.runtime.host_mut().state.dialogue {
        dlg.reveal_all();
        dlg.voice_playing = false;
    }
    // Chapter banner set by OP 1800 keeps redraw active until it expires.
    if core.runtime.state().banner_remaining_secs > 0.0 {
        assert!(core.needs_continuous_redraw());
        core.runtime.host_mut().state.banner_remaining_secs = 0.0;
    }
    assert!(!core.needs_continuous_redraw());

    // Auto mode and screen fade wake continuous redraw.
    core.runtime.auto_mode = true;
    assert!(core.needs_continuous_redraw());
    core.runtime.auto_mode = false;
    core.runtime
        .host_mut()
        .state
        .screen_overlay
        .apply(0, 0, 255, 500, 0, false);
    assert!(core.needs_continuous_redraw());

    let _ = std::fs::remove_dir_all(&base);
}
