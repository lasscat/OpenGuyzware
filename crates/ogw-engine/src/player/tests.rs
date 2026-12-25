use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{UiHitRect, ViewportRect, HIT_CONFIRM_OK, HIT_DELETE_BASE};
use ogw_script::build_synthetic_obj;
use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2, MultiDiscMount};

use super::render::format_generation_label;
use super::*;
use crate::scene::AudioCue;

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
