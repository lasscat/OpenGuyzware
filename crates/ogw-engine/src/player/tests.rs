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
