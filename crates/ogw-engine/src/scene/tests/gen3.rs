use super::*;
use crate::script_host::{gen3_speaker_name, gen3_speaker_name_from_asset};
use ogw_gfx::TransitionKind;
use ogw_script::{DialogueLine, Gen3Event, TextSegment, VarScope, VmHost};
use ogw_vfs::GpdaArchive;

#[test]
fn gen3_ps3_integrates_events_phyre_assets_and_flowchart() {
    use ogw_gfx::build_synthetic_phyre_texture;
    use ogw_script::{build_synthetic_obj, EventListCsv, SceneListCsv};
    use ogw_vfs::build_synthetic_gpda64;

    let dir = std::env::temp_dir().join(format!(
        "ogw_gen3_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let usrdir = dir.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();
    std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
    std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();

    let bg_tex = build_synthetic_phyre_texture(
        4,
        4,
        ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
        0x0000_aa93,
        16,
        "ARGB8",
        &[0x20, 0x40, 0x80, 0xff].repeat(16),
    );
    let ev_tex = build_synthetic_phyre_texture(
        4,
        4,
        ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
        0x0000_aa93,
        16,
        "ARGB8",
        &[0xaa, 0x30, 0x60, 0xff].repeat(16),
    );
    let ch_tex = build_synthetic_phyre_texture(
        4,
        4,
        ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
        0x0000_aa93,
        16,
        "ARGB8",
        &[0xff, 0xcc, 0x99, 0xff].repeat(16),
    );
    let bg_err = build_synthetic_phyre_texture(
        4,
        4,
        ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
        0x0000_aa93,
        16,
        "ARGB8",
        &[0xff, 0x00, 0x00, 0xff].repeat(16),
    );

    let script_bg = build_synthetic_gpda64(&[
        ("BG_000.dds.phyre", &bg_tex, 0),
        ("ERROR.dds.phyre", &bg_err, 0),
    ]);
    let script_event = build_synthetic_gpda64(&[("EV_000.dds.phyre", &ev_tex, 0)]);
    let script_char = build_synthetic_gpda64(&[("CH_KIR_000.dds.phyre", &ch_tex, 0)]);

    let dummy_obj = build_synthetic_obj("2013/08/01 00:00:00", &[]);
    let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
    let apr_bundle = build_synthetic_gpda64(&[
        ("APR_NONE0000.obj.gz", &dummy_obj, 0),
        ("APR_NONE0000.dat.gz", &dummy_vp, 0),
        ("APR_NONE0000.dat", &dummy_vp, 0),
    ]);
    let script_dat = build_synthetic_gpda64(&[("APR_NONE0000.dat", &apr_bundle, 0)]);
    let resource_dat = build_synthetic_gpda64(&[
        ("script_bg.dat", &script_bg, 0),
        ("script_event.dat", &script_event, 0),
        ("script_character.dat", &script_char, 0),
        ("script.dat", &script_dat, 0),
    ]);
    let res_path = usrdir.join("RESOURCE.DAT");
    std::fs::write(&res_path, &resource_dat).unwrap();

    // Build real offsets via parsed GPDA archive (leaf entries have 4 fields: name offset size crc32).
    let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
    let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 4", resource_dat.len())];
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

    let zz1 = vec![0u8; 4];
    let zz2 = vec![0u8; 4];
    let zz3 = vec![0u8; 4];
    let first_script = build_synthetic_gpda64(&[
        ("zz1.tmp", &zz1, 0),
        ("zz2.tmp", &zz2, 0),
        ("zz3.tmp", &zz3, 0),
    ]);
    let scene_csv = b"ON,0,KIR,08/01,Prologue,Desc,0,APR_NONE0000.obj,SC000\r\n";
    let model_csv = b"uniform,kirino_uni_a\r\n";
    let first_text = build_synthetic_gpda64(&[
        ("scriptname.txt", b"APR_NONE0000\r\n", 0),
        ("bgm.txt", b"BGM_00\r\n", 0),
        ("selist.txt", b"se000.hca\r\n", 0),
        ("voice.txt", b"V_000\r\n", 0),
        ("scene_list.csv", scene_csv, 0),
        ("model.csv", model_csv, 0),
    ]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&dir).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen3_0);
    let mut host = SceneHost::open(vfs).unwrap();
    assert_eq!(host.entry_script_id(), 0);
    assert_eq!(gen3_speaker_name(1), Some("桐乃"));
    assert_eq!(
        gen3_speaker_name_from_asset("CH_KIR_000.dds.phyre"),
        Some("桐乃")
    );

    // Drive key Gen3Event variants through VmHost::on_gen3_event
    // OP 206 (`?L202`) sets `LayerSlot::Background`; OP 203 (`?L203`) sets `BackgroundOverlay`.
    host.on_gen3_event(&Gen3Event::BgOffset {
        expr_id: "0".into(),
        mode: 0,
        x: 1.22,
        y: -3.0,
        z: 1.7,
    });
    assert!(host.state.layers.contains_key(&LayerSlot::Background));
    assert_eq!(host.state.stats.bg_resolved, 1);

    host.on_gen3_event(&Gen3Event::BgImage {
        mode: 0,
        expr_id: "0".into(),
        param_a: 0,
        alpha_from: 255,
        alpha_to: 255,
        duration_ms: 0,
        scale_pct: 100,
        extra: vec![],
    });
    assert!(host
        .state
        .layers
        .contains_key(&LayerSlot::BackgroundOverlay));
    assert_eq!(host.state.stats.bg_resolved, 2);

    // Index 1 is ERROR.dds.phyre — should be skipped cleanly without replacing overlay
    host.on_gen3_event(&Gen3Event::BgImage {
        mode: 0,
        expr_id: "1".into(),
        param_a: 0,
        alpha_from: 255,
        alpha_to: 255,
        duration_ms: 0,
        scale_pct: 100,
        extra: vec![],
    });
    assert_eq!(host.state.stats.bg_resolved, 2);

    // Clearing OP 203 with "-1" removes only BackgroundOverlay and preserves OP 206 Background
    host.on_gen3_event(&Gen3Event::BgImage {
        mode: 1,
        expr_id: "-1".into(),
        param_a: 0,
        alpha_from: 0,
        alpha_to: 0,
        duration_ms: 0,
        scale_pct: 0,
        extra: vec![],
    });
    assert!(!host
        .state
        .layers
        .contains_key(&LayerSlot::BackgroundOverlay));
    assert!(host.state.layers.contains_key(&LayerSlot::Background));

    // `OP 208` brackets `OP 203` as a transition rule rather than loading `LayerSlot::EventCg`.
    host.on_gen3_event(&Gen3Event::EventCg {
        mode: 1,
        expr_id: String::new(),
        param_a: 0,
        cg_id: 31,
        param_b: 0,
        duration_ms: 250,
    });
    assert!(!host.state.layers.contains_key(&LayerSlot::EventCg));
    assert!(host.state.scene_transition.is_active());
    host.on_gen3_event(&Gen3Event::EventCg {
        mode: 0,
        expr_id: String::new(),
        param_a: 0,
        cg_id: 31,
        param_b: 0,
        duration_ms: 0,
    });
    assert!(host.state.scene_transition.is_active());

    // Fade in leaves overlay transparent
    host.on_gen3_event(&Gen3Event::FadeRule {
        flag: 0,
        rule_id: 0,
        duration_ms: 0,
        color_or_mode: 0,
    });
    assert!(host.state.screen_overlay.alpha <= 0.001);

    // `gen3_parse_i32_expr` trims trailing ')' (e.g. "193)" -> 193)
    assert_eq!(SceneHost::gen3_parse_i32_expr("193)"), Some(193));

    // OP 203 with alpha_from=0, alpha_to=255 stays visible immediately for transition swaps
    host.on_gen3_event(&Gen3Event::BgImage {
        mode: 1,
        expr_id: "0".into(),
        param_a: 0,
        alpha_from: 0,
        alpha_to: 255,
        duration_ms: 255,
        scale_pct: 0,
        extra: vec![],
    });
    assert!(
        host.state
            .layers
            .get(&LayerSlot::BackgroundOverlay)
            .unwrap()
            .alpha
            > 0.99
    );

    // OP 1008 + OP 500 uses params[0]=sprite_id, params[1]=x, params[2]=y
    host.on_gen3_event(&Gen3Event::StateOp {
        opcode: 1008,
        mnemonic: "SET_CHARA".into(),
        ints: vec![0, 0],
        strings: vec![],
    });
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 500,
        slot_expr: "0".into(),
        img_expr: None,
        var_expr: None,
        params: vec![0, 640, 360],
    });
    let p0 = host.state.portraits.get(&0).unwrap();
    assert!(p0.visible);
    assert!((p0.x - 240.0).abs() < 0.5);
    assert!((p0.y - 136.0).abs() < 0.5);
    assert_eq!(
        host.state
            .gen3
            .slot_speaker_names
            .get(&0)
            .map(String::as_str),
        Some("桐乃")
    );

    // OP 506 reads sprite_id from params[0]
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 506,
        slot_expr: "3".into(),
        img_expr: None,
        var_expr: None,
        params: vec![0, 0, 0],
    });
    assert!(host.state.portraits.get(&3).unwrap().visible);

    // OP 507 loads script_bg into Background (and ignores slot 99 when BG is already loaded)
    host.state.layers.remove(&LayerSlot::Background);
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 507,
        slot_expr: "0".into(),
        img_expr: Some("0)".into()),
        var_expr: None,
        params: vec![],
    });
    assert_eq!(
        host.state
            .layers
            .get(&LayerSlot::Background)
            .unwrap()
            .image_id,
        0
    );
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 507,
        slot_expr: "99".into(),
        img_expr: Some("193)".into()),
        var_expr: None,
        params: vec![],
    });
    assert_eq!(
        host.state
            .layers
            .get(&LayerSlot::Background)
            .unwrap()
            .image_id,
        0
    );

    // 3D actor + camera + scene unlock + route select
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1022,
        actor: "kirino".into(),
        secondary: Some("?L255".into()),
        mode: None,
        floats: vec![],
        ints: vec![],
        labels: vec!["uniform".into()],
    });
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1003,
        actor: "kirino".into(),
        secondary: None,
        mode: None,
        floats: vec![0.25],
        ints: vec![],
        labels: vec![],
    });
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1025,
        actor: "kirino".into(),
        secondary: None,
        mode: None,
        floats: vec![],
        ints: vec![],
        labels: vec![],
    });
    // Japanese actor name with no prior OP 1022 still resolves + marks visible on OP 1025
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1025,
        actor: "あやせ".into(),
        secondary: None,
        mode: None,
        floats: vec![],
        ints: vec![],
        labels: vec![],
    });
    assert!(host.state.gen3.actors.get("あやせ").unwrap().visible);
    assert_eq!(
        host.state
            .gen3
            .actors
            .get("あやせ")
            .unwrap()
            .bundle_name
            .as_deref(),
        Some("ayase_uni_a")
    );
    // Kyosuke has no 3D model bundle — should skip gracefully
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1025,
        actor: "KYOname".into(),
        secondary: None,
        mode: None,
        floats: vec![],
        ints: vec![],
        labels: vec![],
    });
    assert!(host
        .state
        .gen3
        .actors
        .get("kyoname")
        .unwrap()
        .bundle_name
        .is_none());
    // `subcmd == 2` is the fixed 40.0 preset and must NOT overwrite telephoto `fov_y_deg`.
    host.on_gen3_event(&Gen3Event::Camera {
        subcmd: 8,
        params: [7.5, 0.0, f32::from_bits(1), 0.0, 0.0],
    });
    host.on_gen3_event(&Gen3Event::Camera {
        subcmd: 2,
        params: [40.0, 0.0, f32::from_bits(1), 0.0, 0.0],
    });
    host.on_gen3_event(&Gen3Event::SceneUnlock {
        scene_id: "SC000".into(),
    });
    host.on_gen3_event(&Gen3Event::RouteSelect { route_id: 2 });
    let actor = host.state.gen3.actors.get("kirino").unwrap();
    assert!(actor.visible);
    assert_eq!(actor.bundle_name.as_deref(), Some("kirino_uni_a"));
    assert!((actor.x_offset - 0.25).abs() < 0.001);
    assert!((host.state.gen3.camera.fov_y_deg - 7.5).abs() < 0.001);
    assert!(host.state.gen3.unlocked_scenes.contains("SC000"));
    assert_eq!(host.state.gen3.active_route_id, Some(2));

    // Flowchart extraction from scene_list.csv + EventList
    let parsed_scene = SceneListCsv::parse(scene_csv).unwrap();
    let parsed_ev = EventListCsv::parse(b"ON,2013,8,2,APR_NONE0000,EV\r\n").unwrap();
    let graph = crate::flowchart::FlowchartGraph::extract_from_gen3_tables(
        "BLJS-10238",
        Some(&parsed_scene),
        &[parsed_ev],
        &[(0, "APR_NONE0000".into())],
    );
    assert_eq!(graph.generation, EngineGeneration::Gen3_0);
    assert_eq!(graph.nodes.len(), 1);
    assert_eq!(graph.nodes[0].id, "G3_SC000");

    // Snapshot restore for Gen 3.0 portraits resolves `script_character` by saved
    // `asset_path` / `slot_sprites` with zero `missing_asset` warnings.
    let mut rt = SceneRuntime::open(MountedVfs::open(&dir).unwrap(), None).unwrap();
    rt.host_mut().on_gen3_event(&Gen3Event::Portrait {
        opcode: 500,
        slot_expr: "3".into(),
        img_expr: None,
        var_expr: None,
        params: vec![0, 640, 360],
    });
    let snap = rt.save_snapshot();
    assert_eq!(snap.portraits.len(), 1);
    assert!(snap.portraits[0].asset_path.is_some());
    rt.host_mut().state.portraits.clear();
    rt.host_mut().state.gen3.slot_sprites.clear();
    rt.host_mut().diagnostics = RuntimeDiagnostics::default();
    rt.restore_snapshot(snap).unwrap();
    let restored_p3 = rt.state().portraits.get(&3).unwrap();
    assert!(restored_p3.visible);
    assert!(restored_p3.layers.is_some());
    assert!(rt.diagnostics().warnings_and_errors().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gen3_stage_motion_face_camera_route_ui_and_chat_geometry() {
    // Stage aliases (6 Japanese OP 1009 names + ENV_FREE_PHOTO_SESSION mismatches)
    assert_eq!(gen3_stage_bundle_for_name("山"), Some("stage007_mountain"));
    assert_eq!(gen3_stage_bundle_for_name("洋館"), Some("stage006_gosic"));
    assert_eq!(gen3_stage_bundle_for_name("神社"), Some("stage012_temple"));
    assert_eq!(gen3_stage_bundle_for_name("教会"), Some("stage014_church"));
    assert_eq!(
        gen3_stage_bundle_for_name("教室"),
        Some("stage001_classroom")
    );
    assert_eq!(gen3_stage_bundle_for_name("花見"), Some("stage013_cherry"));
    assert_eq!(
        gen3_stage_bundle_for_name("Stage007_maunten.dds.phyre"),
        Some("stage007_mountain")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("stage005_sea_e_w.dds.phyre"),
        Some("stage005_sea_we")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("Stage15_cherry_l.dds.phyre"),
        Some("stage013_cherry_l")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("Stage14_temple.dds.phyre"),
        Some("stage012_temple")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("Stage16_church.dds.phyre"),
        Some("stage014_church")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("Stage17_Studio_q.dds.phyre"),
        Some("stage015_studio_q")
    );
    assert_eq!(
        gen3_stage_bundle_for_name("Stage17_Photostudio.dds.phyre"),
        Some("stage016_photostudio")
    );

    // Typo aliases verified in Wave 1A
    assert_eq!(gen3_motion_name_alias("KAN_A1_C_DAT"), "KAN_A1_C");
    assert_eq!(gen3_motion_name_alias("KIR_A1"), "KIR_A1");
    assert_eq!(gen3_face_expr_alias("ayase_unique"), "ayase_unipue");
    assert_eq!(gen3_face_expr_alias("kirino_anger"), "kirino_anger");

    // Center-anchored 2D Chat-ADV panel geometry (`1280×720` rects match Wave 1B Section 4.2)
    let bg_panel = Gen3ChatPanelState {
        slot: 99,
        visible: true,
        image_id: 10,
        center_x_1280: 300.0,
        center_y_1280: 535.0,
        native_w: 512.0,
        native_h: 272.0,
        scale_pct: 100.0,
        alpha: 1.0,
        texture_path: None,
        texture: None,
    };
    assert_eq!(bg_panel.rect_1280(), [44.0, 399.0, 512.0, 272.0]);
    let sp_panel = Gen3ChatPanelState {
        slot: 0,
        visible: true,
        image_id: 127,
        center_x_1280: 980.0,
        center_y_1280: 520.0,
        native_w: 512.0,
        native_h: 388.0,
        scale_pct: 100.0,
        alpha: 1.0,
        texture_path: None,
        texture: None,
    };
    assert_eq!(sp_panel.rect_1280(), [724.0, 326.0, 512.0, 388.0]);

    // Camera tween & shake delta helpers
    let mut g3 = Gen3SubsystemState::default();
    assert!((g3.camera.fov_y_deg - 7.5).abs() < 0.001);
    assert!((g3.camera.eye[2] - 8.0).abs() < 0.001);
    g3.camera_start_eye = [0.0, 1.22, 8.0];
    g3.camera_target_eye = [0.33, 1.28, 5.0];
    g3.camera_tween_elapsed = 0.0;
    g3.camera_tween_duration = 1.0;
    g3.camera_shake_start = [0.0; 3];
    g3.camera_shake_target = [-0.09, -0.09, -0.02];
    g3.camera_shake_elapsed = 0.0;
    g3.camera_shake_duration = 0.04;
    g3.update_camera(0.04);
    let eff = g3.effective_camera();
    assert!((eff.eye[0] - (g3.camera.eye[0] - 0.09)).abs() < 0.001);
    assert!((eff.eye[1] - (g3.camera.eye[1] - 0.09)).abs() < 0.001);
    assert!((eff.eye[2] - (g3.camera.eye[2] - 0.02)).abs() < 0.001);

    // `reset_transient_for_script` preserves unlocked scenes/route id while clearing stage/chat
    g3.stage_name = Some("山".into());
    g3.chat_mode = true;
    g3.unlocked_scenes.insert("SC001".into());
    g3.active_route_id = Some(1);
    g3.reset_transient_for_script();
    assert!(g3.stage_name.is_none());
    assert!(!g3.chat_mode);
    assert!(g3.unlocked_scenes.contains("SC001"));
    assert_eq!(g3.active_route_id, Some(1));

    // `blank_dialogue` suppression: closed window (RC4), active 3D stage (RC2), and chat BG
    let make_dialogue = || {
        let line = DialogueLine {
            raw: "Test line".into(),
            speaker_name: None,
            segments: vec![TextSegment::Text("Test line".into())],
        };
        DialoguePresentation::new(0, 1, None, false, -1, -1, None, line, None, false, None)
    };
    let stats = AssetResolutionStats::default();
    let mut diag = RuntimeDiagnostics::default();
    let mut st = SceneState {
        dialogue: Some(make_dialogue()),
        ..Default::default()
    };
    // Open window, no BG -> emits blank_dialogue
    diag.check_scene_anomalies(&st, &stats);
    assert_eq!(diag.counters.blank_dialogue_frames, 1);

    // Closed window (WIN_CLOSE) -> suppressed
    st.window_open = false;
    let mut diag_closed = RuntimeDiagnostics::default();
    diag_closed.check_scene_anomalies(&st, &stats);
    assert_eq!(diag_closed.counters.blank_dialogue_frames, 0);

    // Open window + active 3D stage (`OP 1009`) -> suppressed
    st.window_open = true;
    st.gen3.stage_name = Some("洋館".into());
    let mut diag_stage = RuntimeDiagnostics::default();
    diag_stage.check_scene_anomalies(&st, &stats);
    assert_eq!(diag_stage.counters.blank_dialogue_frames, 0);

    // Open window + chat-ADV BG panel -> suppressed
    st.gen3.stage_name = None;
    st.gen3.chat_mode = true;
    let mut chat_bg = bg_panel;
    let dummy = Arc::new(vec![DecodedGim {
        width: 1,
        height: 1,
        pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
        swizzled: false,
        rgba: vec![0, 0, 0, 255],
        file_info: None,
    }]);
    chat_bg.texture = Some(dummy);
    st.gen3.chat_bg_slot = Some(chat_bg);
    let mut diag_chat = RuntimeDiagnostics::default();
    diag_chat.check_scene_anomalies(&st, &stats);
    assert_eq!(diag_chat.counters.blank_dialogue_frames, 0);

    // `OP 721` var expr parser
    assert_eq!(
        SceneHost::parse_gen3_var_expr("?L41"),
        Some((VarScope::Local, 41))
    );
    assert_eq!(
        SceneHost::parse_gen3_var_expr("?G50"),
        Some((VarScope::Global, 50))
    );
}

#[test]
fn camera_shake_short_duration_and_gen3_shake_decay_and_flash_clear() {
    // Short 100ms shake should start near full amplitude (not clamped to 0.3x by remaining * 3.0).
    let mut cam = CameraState::default();
    cam.start_shake(10.0, 8.0, 100);
    cam.update(0.015); // ~15% elapsed -> 85% decay remaining, near sine peak
    let d = cam.shake_delta();
    assert!(d[0].abs() > 5.0, "expected strong initial shake, got {d:?}");
    cam.update(0.10);
    assert_eq!(cam.shake_delta(), [0.0, 0.0]);

    // Smoothstep transition curve should ease slowly at endpoints and reach 1.0 cleanly.
    let mut tr = SceneTransitionState::default();
    tr.start(TransitionKind::IrisIn, 400, true, [0.0, 0.0, 0.0]);
    tr.update(0.04); // 10% elapsed -> smoothstep(0.1) = 0.028 < 0.1
    assert!(tr.progress < 0.05);
    tr.update(0.36);
    assert!((tr.progress - 1.0).abs() < 1e-5);
    assert!(!tr.is_active());

    // Flash flag clears cleanly on overlay fade completion.
    let mut ov = ScreenOverlayState::default();
    ov.apply(1, 255, 0, 200, 0, true);
    assert!(ov.is_flash);
    ov.update(0.25);
    assert!(!ov.is_flash);
    assert!(ov.alpha <= 1e-5);

    // Gen 3.0 camera uses 1280/720 aspect ratio and decays completed shake offsets to zero.
    let mut g3 = Gen3SubsystemState::default();
    assert!((g3.camera.aspect - 1280.0 / 720.0).abs() < 1e-4);
    g3.camera_shake_start = [0.0; 3];
    g3.camera_shake_target = [0.2, -0.1, 0.0];
    g3.camera_shake_elapsed = 0.0;
    g3.camera_shake_duration = 0.05;
    g3.update_camera(0.05);
    assert!((g3.camera_shake_offset[0] - 0.2).abs() < 1e-4);
    for _ in 0..30 {
        g3.update_camera(0.1);
    }
    assert_eq!(g3.camera_shake_offset, [0.0; 3]);
    assert_eq!(g3.camera_shake_target, [0.0; 3]);
}

#[test]
fn reset_transient_overlays_restores_window_and_clears_banners() {
    let mut st = SceneState {
        banner_text: Some("Banner".into()),
        banner_remaining_secs: 2.0,
        ois_active: true,
        window_open: false,
        window_alpha: 0.0,
        map_overlay_active: true,
        ..Default::default()
    };
    st.map_event_labels.push("Pin".into());
    st.active_speaker_slots.push(3);
    st.reset_transient_overlays();
    assert!(st.banner_text.is_none());
    assert_eq!(st.banner_remaining_secs, 0.0);
    assert!(!st.ois_active);
    assert!(!st.map_overlay_active);
    assert!(st.map_event_labels.is_empty());
    assert!(st.active_speaker_slots.is_empty());
    assert!(st.window_open);
    assert!((st.window_alpha - 1.0).abs() < 1e-5);
}

#[test]
fn gen3_chat_mode_routing_and_script_jump_cleanup() {
    use ogw_gfx::build_synthetic_phyre_texture;
    use ogw_script::{build_synthetic_obj, IrOp, IrScript, ScriptVm};
    use ogw_vfs::build_synthetic_gpda64;

    let dir = std::env::temp_dir().join(format!(
        "ogw_gen3_chat_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let usrdir = dir.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();
    std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
    std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();

    let tex = |rgb: [u8; 4]| {
        build_synthetic_phyre_texture(
            4,
            4,
            ogw_gfx::CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa93,
            16,
            "ARGB8",
            &rgb.repeat(16),
        )
    };
    let script_bg =
        build_synthetic_gpda64(&[("BG_000.dds.phyre", &tex([0x10, 0x20, 0x30, 0xff]), 0)]);
    let script_chat_bg =
        build_synthetic_gpda64(&[("CH_BG000.dds.phyre", &tex([0x40, 0x50, 0x60, 0xff]), 0)]);
    let script_char = build_synthetic_gpda64(&[
        ("CH_KYO_01.dds.phyre", &tex([0xaa, 0xbb, 0xcc, 0xff]), 0),
        ("CH_KIR_01.dds.phyre", &tex([0xff, 0xaa, 0x55, 0xff]), 0),
    ]);
    let dummy_obj = build_synthetic_obj("2013/08/01 00:00:00", &[]);
    let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
    let s0_bundle = build_synthetic_gpda64(&[
        ("CHAT0.obj.gz", &dummy_obj, 0),
        ("CHAT0.dat.gz", &dummy_vp, 0),
        ("CHAT0.dat", &dummy_vp, 0),
    ]);
    let s1_bundle = build_synthetic_gpda64(&[
        ("ADV1.obj.gz", &dummy_obj, 0),
        ("ADV1.dat.gz", &dummy_vp, 0),
        ("ADV1.dat", &dummy_vp, 0),
    ]);
    let script_dat =
        build_synthetic_gpda64(&[("CHAT0.dat", &s0_bundle, 0), ("ADV1.dat", &s1_bundle, 0)]);
    let resource_dat = build_synthetic_gpda64(&[
        ("script_bg.dat", &script_bg, 0),
        ("script_chat_bg.dat", &script_chat_bg, 0),
        ("script_character.dat", &script_char, 0),
        ("script.dat", &script_dat, 0),
    ]);
    std::fs::write(usrdir.join("RESOURCE.DAT"), &resource_dat).unwrap();

    let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
    let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 4", resource_dat.len())];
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
    let first_text = build_synthetic_gpda64(&[("scriptname.txt", b"CHAT0\r\nADV1\r\n", 0)]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    let mut host = SceneHost::open(MountedVfs::open(&dir).unwrap()).unwrap();

    // Enter Chat-ADV mode via OP 500 slot 99, bind slot 0, then swap to slot 1 via OP 508/506.
    host.state
        .portraits
        .insert(5, crate::portrait::StaticSpritePortrait::new(5));
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 500,
        slot_expr: "99".into(),
        img_expr: None,
        var_expr: None,
        params: vec![-1, 300, 535, 0],
    });
    assert!(host.state.gen3.chat_mode);
    assert!(host.state.portraits.is_empty());

    // OP 507 on slot 0 in chat mode resolves from script_chat_bg (not script_character).
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 507,
        slot_expr: "0".into(),
        img_expr: Some("0".into()),
        var_expr: None,
        params: vec![],
    });
    assert!(host
        .state
        .gen3
        .chat_bg_slot
        .as_ref()
        .is_some_and(|p| p.visible && p.image_id == 0));
    assert!(host
        .state
        .gen3
        .chat_portrait_slot
        .as_ref()
        .is_none_or(|p| !p.visible));

    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 500,
        slot_expr: "0".into(),
        img_expr: None,
        var_expr: None,
        params: vec![0, 980, 520, 0, 0],
    });
    assert_eq!(host.state.gen3.chat_portrait_slot.as_ref().unwrap().slot, 0);

    // OP 508/506 on slot 1 updates chat_portrait_slot instead of spawning state.portraits[1].
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 508,
        slot_expr: "1".into(),
        img_expr: None,
        var_expr: Some("?L350".into()),
        params: vec![1],
    });
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 506,
        slot_expr: "1".into(),
        img_expr: None,
        var_expr: None,
        params: vec![1, 0, 0, 0, 0],
    });
    assert!(!host.state.portraits.contains_key(&1));
    let ch = host.state.gen3.chat_portrait_slot.as_ref().unwrap();
    assert!(ch.visible);
    assert_eq!(ch.slot, 1);
    assert_eq!(ch.image_id, 1);

    // OP 1012 disabling inactive slot 0 must not hide active slot 1.
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1012,
        actor: "0".into(),
        secondary: None,
        mode: Some(0),
        floats: vec![],
        ints: vec![0, 0],
        labels: vec![],
    });
    assert!(host.state.gen3.chat_portrait_slot.as_ref().unwrap().visible);

    // OP 703 JumpScript clears Chat-ADV state and stale portraits via VmHost::on_script_jump.
    let mut vm = ScriptVm::new(None, None);
    let jump_ir = IrScript {
        script_id: Some(0),
        name: Some("CHAT0".into()),
        generation: EngineGeneration::Gen3_0,
        compile_timestamp: "2013/08/01 00:00:00".into(),
        instructions: vec![ogw_script::IrInstruction {
            source_index: 0,
            opcode: 703,
            op: IrOp::JumpScript {
                target_script_id: 1,
            },
        }],
    };
    host.ir_cache.insert(0, jump_ir);
    host.state
        .portraits
        .insert(5, crate::portrait::StaticSpritePortrait::new(5));
    vm.start_script(&mut host, 0).unwrap();
    let _ = vm.step(&mut host).unwrap();
    assert!(!host.state.gen3.chat_mode);
    assert!(host.state.gen3.chat_bg_slot.is_none());
    assert!(host.state.gen3.chat_portrait_slot.is_none());
    assert!(host.state.gen3.window_face_path.is_none());
    assert!(host.state.portraits.is_empty());

    // Defensively exiting chat_mode on OP 206 full-screen BG works even without a script jump.
    host.on_gen3_event(&Gen3Event::Portrait {
        opcode: 500,
        slot_expr: "99".into(),
        img_expr: None,
        var_expr: None,
        params: vec![-1, 300, 535, 0],
    });
    assert!(host.state.gen3.chat_mode);
    host.on_gen3_event(&Gen3Event::BgOffset {
        expr_id: "0".into(),
        mode: 0,
        x: 0.0,
        y: 0.0,
        z: 0.0,
    });
    assert!(!host.state.gen3.chat_mode);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gen3_op1004_hides_actors_and_op1025_lazily_shows_without_scene_overlap() {
    use ogw_gfx::build_synthetic_phyre_mesh;
    use ogw_vfs::build_synthetic_gpda64;

    let dir = std::env::temp_dir().join(format!(
        "ogw_gen3_op1004_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let usrdir = dir.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();

    // Minimal valid synthetic Phyre3D mesh (1 triangle) for each synthetic actor bundle.
    let syn_mesh = build_synthetic_phyre_mesh(
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        &[0, 1, 2],
        &[],
    );
    let make_bundle = |stem: &str| {
        let entry_name = format!("{stem}_body.dae.phyre");
        build_synthetic_gpda64(&[(&entry_name, &syn_mesh, 0)])
    };

    let bundle_a = make_bundle("actor_a_v1");
    let bundle_a_alt = make_bundle("actor_a_v2");
    let bundle_b = make_bundle("actor_b_v1");
    let bundle_c = make_bundle("actor_c_v1");
    let bundle_d = make_bundle("actor_d_v1");
    let model_dat = build_synthetic_gpda64(&[
        ("actor_a_v1.dat", &bundle_a, 0),
        ("actor_a_v2.dat", &bundle_a_alt, 0),
        ("actor_b_v1.dat", &bundle_b, 0),
        ("actor_c_v1.dat", &bundle_c, 0),
        ("actor_d_v1.dat", &bundle_d, 0),
    ]);
    let dummy_obj = build_synthetic_obj("2013/08/01 00:00:00", &[]);
    let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
    let scene_bundle = build_synthetic_gpda64(&[
        ("TEST_SCENE.obj.gz", &dummy_obj, 0),
        ("TEST_SCENE.dat.gz", &dummy_vp, 0),
    ]);
    let script_dat = build_synthetic_gpda64(&[("TEST_SCENE.dat", &scene_bundle, 0)]);
    let resource_dat =
        build_synthetic_gpda64(&[("model.dat", &model_dat, 0), ("script.dat", &script_dat, 0)]);
    std::fs::write(usrdir.join("RESOURCE.DAT"), &resource_dat).unwrap();

    let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
    let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 2", resource_dat.len())];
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

    let model_csv = concat!(
        "costume_a1,actor_a_v1\r\n",
        "costume_a2,actor_a_v2\r\n",
        "costume_b1,actor_b_v1\r\n",
        "costume_c1,actor_c_v1\r\n",
        "costume_d1,actor_d_v1\r\n",
    );
    let first_script = build_synthetic_gpda64(&[
        ("zz1.tmp", &[0u8; 4], 0),
        ("zz2.tmp", &[0u8; 4], 0),
        ("zz3.tmp", &[0u8; 4], 0),
    ]);
    let first_text = build_synthetic_gpda64(&[
        ("scriptname.txt", b"TEST_SCENE\r\n", 0),
        ("model.csv", model_csv.as_bytes(), 0),
    ]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    let mut host = SceneHost::open(MountedVfs::open(&dir).unwrap()).unwrap();

    let actor_cmd = |opcode: u16,
                     actor: &str,
                     secondary: Option<&str>,
                     mode: Option<i32>,
                     floats: Vec<f32>,
                     labels: Vec<&str>| Gen3Event::ActorCmd {
        opcode,
        actor: actor.into(),
        secondary: secondary.map(str::to_string),
        mode,
        floats,
        ints: vec![],
        labels: labels.into_iter().map(str::to_string).collect(),
    };

    // 1. OP 1004 on an unseen actor must be a clean no-op (does not insert or show).
    host.on_gen3_event(&actor_cmd(1004, "actor_a", None, None, vec![], vec![]));
    assert!(!host.state.gen3.actors.contains_key("actor_a"));

    // 2. OP 1022 registers costume lazily (still hidden, bundle not decoded yet).
    //    A follow-up OP 1004 during a black-screen monologue keeps actor_a hidden.
    host.on_gen3_event(&actor_cmd(
        1022,
        "actor_a",
        Some("?L255"),
        None,
        vec![],
        vec!["costume_a1"],
    ));
    host.on_gen3_event(&actor_cmd(1004, "actor_a", None, None, vec![], vec![]));
    {
        let a = host.state.gen3.actors.get("actor_a").unwrap();
        assert!(!a.visible);
        assert_eq!(a.bundle_name.as_deref(), Some("actor_a_v1"));
        assert!(a.bundle.is_none());
    }

    // 3. OP 1003 + OP 1025 places & shows actor_a and actor_b, lazily loading their Phyre bundles.
    host.on_gen3_event(&actor_cmd(1003, "actor_a", None, None, vec![-0.33], vec![]));
    host.on_gen3_event(&actor_cmd(1025, "actor_a", None, None, vec![], vec![]));
    host.on_gen3_event(&actor_cmd(
        1022,
        "actor_b",
        Some("?L256"),
        None,
        vec![],
        vec!["costume_b1"],
    ));
    host.on_gen3_event(&actor_cmd(1003, "actor_b", None, None, vec![0.33], vec![]));
    host.on_gen3_event(&actor_cmd(1025, "actor_b", None, None, vec![], vec![]));
    {
        let a = host.state.gen3.actors.get("actor_a").unwrap();
        let b = host.state.gen3.actors.get("actor_b").unwrap();
        assert!(a.visible && a.bundle.is_some());
        assert!(b.visible && b.bundle.is_some());
        assert!((a.x_offset - (-0.33)).abs() < 1e-4);
        assert!((b.x_offset - 0.33).abs() < 1e-4);
    }

    // 4. Scene transition: dismiss A + B with OP 1004, then place & show C + D with OP 1003 + OP 1025.
    //    Only C + D remain visible; A + B are hidden with no overlap.
    host.on_gen3_event(&actor_cmd(1004, "actor_a", None, None, vec![], vec![]));
    host.on_gen3_event(&actor_cmd(1004, "actor_b", None, None, vec![], vec![]));
    host.on_gen3_event(&actor_cmd(
        1022,
        "actor_c",
        Some("?L257"),
        None,
        vec![],
        vec!["costume_c1"],
    ));
    host.on_gen3_event(&actor_cmd(1003, "actor_c", None, None, vec![-0.33], vec![]));
    host.on_gen3_event(&actor_cmd(1025, "actor_c", None, None, vec![], vec![]));
    host.on_gen3_event(&actor_cmd(
        1022,
        "actor_d",
        Some("?L258"),
        None,
        vec![],
        vec!["costume_d1"],
    ));
    host.on_gen3_event(&actor_cmd(1003, "actor_d", None, None, vec![0.33], vec![]));
    host.on_gen3_event(&actor_cmd(1025, "actor_d", None, None, vec![], vec![]));

    let visible_keys: Vec<&str> = host
        .state
        .gen3
        .actors
        .iter()
        .filter(|(_, st)| st.visible)
        .map(|(k, _)| k.as_str())
        .collect();
    assert_eq!(visible_keys, vec!["actor_c", "actor_d"]);
    assert!(host.state.gen3.actors["actor_c"].bundle.is_some());
    assert!(host.state.gen3.actors["actor_d"].bundle.is_some());

    // 5. Re-showing actor_a after a costume change while hidden loads the new bundle cleanly
    //    at the new OP 1003 slot, and OP 1005 offscreen sentinel hides without corrupting x_offset.
    host.on_gen3_event(&actor_cmd(
        1022,
        "actor_a",
        Some("?L255"),
        None,
        vec![],
        vec!["costume_a2"],
    ));
    assert!(!host.state.gen3.actors["actor_a"].visible);
    assert!(host.state.gen3.actors["actor_a"].bundle.is_none());

    host.on_gen3_event(&actor_cmd(1003, "actor_a", None, None, vec![0.0], vec![]));
    host.on_gen3_event(&actor_cmd(1025, "actor_a", None, None, vec![], vec![]));
    {
        let a = &host.state.gen3.actors["actor_a"];
        assert!(a.visible);
        assert_eq!(a.bundle_name.as_deref(), Some("actor_a_v2"));
        assert!(a.bundle.is_some());
        assert!((a.x_offset - 0.0).abs() < 1e-4);
    }

    host.on_gen3_event(&actor_cmd(
        1005,
        "actor_a",
        None,
        Some(1),
        vec![-500.0, -500.0],
        vec![],
    ));
    assert!(!host.state.gen3.actors["actor_a"].visible);
    assert!((host.state.gen3.actors["actor_a"].x_offset - 0.0).abs() < 1e-4);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gen3_event_list_per_heroine_csvs_and_op303_tutorial_prompt() {
    use ogw_script::{build_synthetic_obj, VarScope};
    use ogw_vfs::build_synthetic_gpda64;

    let dir = std::env::temp_dir().join(format!(
        "ogw_gen3_eventlist_op303_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let usrdir = dir.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();

    // Synthetic script emitting OP 303 (tutorial skip prompt writing ?L5) then OP 705 (return).
    let op303_payload = 0i32.to_le_bytes();
    let op705_payload = 0u32.to_le_bytes();
    let obj_bytes = build_synthetic_obj(
        "2013/08/01 00:00:00",
        &[(303, &op303_payload), (705, &op705_payload)],
    );
    let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
    let s0_bundle = build_synthetic_gpda64(&[
        ("BST_KIRI0000.obj.gz", &obj_bytes, 0),
        ("BST_KIRI0000.dat.gz", &dummy_vp, 0),
    ]);
    let script_dat = build_synthetic_gpda64(&[("BST_KIRI0000.dat", &s0_bundle, 0)]);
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
    let first_text = build_synthetic_gpda64(&[
        ("scriptname.txt", b"BST_KIRI0000\r\n", 0),
        (
            "EventList_01_KIR.csv",
            b"ON,2013,5,1,BST_KIRI0001,NORMAL\r\n",
            0,
        ),
        (
            "EventList_02_KUR.csv",
            b"ON,2013,5,2,BST_KURO0001,NORMAL\r\n",
            0,
        ),
        (
            "EventList_03_AYA.csv",
            b"ON,2013,5,3,BST_AYAS0001,NORMAL\r\n",
            0,
        ),
        (
            "EventList_04_KAN.csv",
            b"ON,2013,5,4,BST_KANA0001,NORMAL\r\n",
            0,
        ),
        (
            "EventList_05_MAN.csv",
            b"ON,2013,5,5,BST_MANA0001,NORMAL\r\n",
            0,
        ),
    ]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    // 1. All 5 per-heroine EventList CSVs load cleanly into tables.gen3_event_lists.
    let mut rt = SceneRuntime::open(MountedVfs::open(&dir).unwrap(), None).unwrap();
    let lists = &rt.host().tables().gen3_event_lists;
    assert_eq!(lists.len(), 5);
    assert_eq!(lists[0].entries[0].script_stem, "BST_KIRI0001");
    assert_eq!(lists[4].entries[0].script_stem, "BST_MANA0001");

    // 2. OP 303 yields a Choice prompt where option 0 writes L[5]=0 (skip tutorial)
    //    and option 1 writes L[5]=1 (keep tutorial / enter hub).
    rt.start_script_id(0).unwrap();
    rt.update(0.016).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Choice);
    assert_eq!(rt.state().choice.as_ref().unwrap().options.len(), 2);
    rt.choose(0).unwrap();
    assert_eq!(rt.vm().get_var(VarScope::Local, 5), 0);
    assert_eq!(*rt.block(), RuntimeBlock::Halted);

    rt.start_script_id(0).unwrap();
    rt.update(0.016).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Choice);
    rt.choose(1).unwrap();
    assert_eq!(rt.vm().get_var(VarScope::Local, 5), 1);
    assert_eq!(*rt.block(), RuntimeBlock::Halted);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn gen3_find_anim_clip_suffix_fallback_and_exact_priority() {
    use ogw_gfx::{PhyreAnimationClip, PhyreAnimationSet};

    let clip = |name: &str, dur: f32| PhyreAnimationClip {
        name: name.to_string(),
        start_time: 0.0,
        end_time: dur,
        channels: Vec::new(),
        constant_channels: Vec::new(),
    };

    let anim_set = PhyreAnimationSet {
        clips: vec![
            clip("./ADV/exp/AYA_C20_clo_a_body", 1.0),
            clip("./ADV/exp/AYA_C2_long_variant_body", 1.0),
            clip("./ADV/exp/AYA_C2_clo_a_body", 1.0),
            clip("./ADV/exp/AYA_E1_clo_a_body", 1.0),
            clip("./ADV/exp/AYA_E1_body", 1.0),
        ],
        targets: Vec::new(),
        slot_indices: Vec::new(),
    };

    // Suffix fallback matches `AYA_C2` -> `./ADV/exp/AYA_C2_clo_a_body` (ignores `AYA_C20_*`,
    // picks shortest basename deterministically over `AYA_C2_long_variant_body`).
    assert_eq!(
        crate::scene::find_gen3_anim_clip(&anim_set, "AYA_C2", "body").map(|c| c.name.as_str()),
        Some("./ADV/exp/AYA_C2_clo_a_body")
    );
    // Exact match still wins over suffixed variants.
    assert_eq!(
        crate::scene::find_gen3_anim_clip(&anim_set, "AYA_E1", "body").map(|c| c.name.as_str()),
        Some("./ADV/exp/AYA_E1_body")
    );
    // Empty stem never matches arbitrary clips.
    assert!(crate::scene::find_gen3_anim_clip(&anim_set, "", "body").is_none());
}

#[test]
fn gen3_behave_to_idle_preserves_clips_and_clamps_without_tpose() {
    use crate::assets::Gen3PhyreMotionBundle;
    use crate::scene::gen3::Gen3IdleClipCache;
    use ogw_gfx::{PhyreAnimEase, PhyreAnimationClip, PhyreAnimationSet};

    let clip = |name: &str, dur: f32| PhyreAnimationClip {
        name: name.to_string(),
        start_time: 0.0,
        end_time: dur,
        channels: Vec::new(),
        constant_channels: Vec::new(),
    };
    let mb = Arc::new(Gen3PhyreMotionBundle {
        bundle_name: "adv_h_ayas_clo_a".into(),
        body_anim: Some(Arc::new(PhyreAnimationSet {
            clips: vec![
                clip("./ADV/exp/AYA_C2_clo_a_body", 2.0),
                clip("./ADV/exp/AYA_G1_clo_a_body", 0.5),
            ],
            targets: Vec::new(),
            slot_indices: Vec::new(),
        })),
        hair_anim: Some(Arc::new(PhyreAnimationSet {
            clips: vec![
                clip("./ADV/exp/AYA_C2_clo_a_hair", 2.0),
                clip("./ADV/exp/AYA_G1_clo_a_hair", 0.5),
            ],
            targets: Vec::new(),
            slot_indices: Vec::new(),
        })),
        face_anim: None,
    });

    let make_actor = |idle_motion_name: Option<&str>| Gen3ActorState {
        name: "ayase".into(),
        visible: true,
        x_offset: 0.0,
        yaw_rad: 0.0,
        scale: 1.0,
        motion_id: Some(1),
        motion_name: Some("AYA_G1".into()),
        motion_is_behave: true,
        idle_motion_name: idle_motion_name.map(str::to_string),
        motion_bundle_name: Some("adv_h_ayas_clo_a".into()),
        motion_bundle: Some(Arc::clone(&mb)),
        active_body_clip: Some("./ADV/exp/AYA_G1_clo_a_body".into()),
        active_hair_clip: Some("./ADV/exp/AYA_G1_clo_a_hair".into()),
        clip_time_secs: 0.0,
        prev_body_pose: None,
        prev_hair_pose: None,
        blend_elapsed_secs: 0.0,
        blend_duration_secs: 0.0,
        blend_ease: PhyreAnimEase::EaseInOut,
        expression: None,
        face_clip_name: None,
        face_clip_time_secs: 0.0,
        blink_timer_secs: 0.0,
        costume_var: None,
        costume_labels: Vec::new(),
        bundle_name: Some("ayase_clo_a".into()),
        bundle: None,
        accessories: Vec::new(),
        fallback_sprite_slot: None,
    };

    // Case A: Cached resolved idle clip survives BEHAVE -> IDLE even when motion key != clip stem.
    let mut g3 = Gen3SubsystemState::default();
    g3.actors
        .insert("ayase".into(), make_actor(Some("AYA_IDLE_ALIAS")));
    g3.idle_clips.insert(
        "ayase".into(),
        Gen3IdleClipCache {
            clip_stem: Some("AYA_C2_clo_a".into()),
            body_clip: Some("./ADV/exp/AYA_C2_clo_a_body".into()),
            hair_clip: Some("./ADV/exp/AYA_C2_clo_a_hair".into()),
        },
    );
    g3.advance_animations(0.6, 0.0);
    let a = g3.actors.get("ayase").unwrap();
    assert!(!a.motion_is_behave);
    assert_eq!(
        a.active_body_clip.as_deref(),
        Some("./ADV/exp/AYA_C2_clo_a_body")
    );
    assert_eq!(
        a.active_hair_clip.as_deref(),
        Some("./ADV/exp/AYA_C2_clo_a_hair")
    );

    // Case B: Raw `idle_motion_name = "AYA_C2"` without CSV/cache falls back to suffixed clip.
    let mut raw_actor = make_actor(Some("AYA_C2"));
    raw_actor.advance_animation(0.6, 0.0);
    assert!(!raw_actor.motion_is_behave);
    assert_eq!(
        raw_actor.active_body_clip.as_deref(),
        Some("./ADV/exp/AYA_C2_clo_a_body")
    );
    assert_eq!(
        raw_actor.active_hair_clip.as_deref(),
        Some("./ADV/exp/AYA_C2_clo_a_hair")
    );

    // Case C: Missing/unresolvable idle clamps at final frame rather than clearing to T/A-pose.
    for missing in [None, Some("UNKNOWN_IDLE")] {
        let mut clamped = make_actor(missing);
        clamped.advance_animation(0.9, 0.0);
        assert!(clamped.motion_is_behave);
        assert!((clamped.clip_time_secs - 0.5).abs() < 1e-5);
        assert_eq!(
            clamped.active_body_clip.as_deref(),
            Some("./ADV/exp/AYA_G1_clo_a_body")
        );
        assert_eq!(
            clamped.active_hair_clip.as_deref(),
            Some("./ADV/exp/AYA_G1_clo_a_hair")
        );
    }
}

#[test]
fn gen3_motion_bundle_costume_selection_op1022_switch_and_save_restore() {
    use ogw_gfx::{build_synthetic_phyre_anim, build_synthetic_phyre_mesh, SyntheticAnimClipDesc};
    use ogw_script::{build_synthetic_obj, MotionChangeListCsv, MotionListCsv};
    use ogw_vfs::build_synthetic_gpda64;

    let dir = std::env::temp_dir().join(format!(
        "ogw_gen3_motion_fix_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let usrdir = dir.join("PS3_GAME/USRDIR");
    std::fs::create_dir_all(&usrdir).unwrap();
    std::fs::write(dir.join("PS3_DISC.SFB"), b"BLJS-10238\0").unwrap();

    let syn_mesh = build_synthetic_phyre_mesh(
        &[[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
        &[[0.0, 0.0, 1.0]; 3],
        &[[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]],
        &[0, 1, 2],
        &[],
    );
    let make_model_bundle = |stem: &str| {
        let entry_name = format!("{stem}_body.dae.phyre");
        build_synthetic_gpda64(&[(&entry_name, &syn_mesh, 0)])
    };
    let make_motion_bundle = |suffix: &str| {
        let idle_body = format!("./ADV/exp/AYA_C2_{suffix}_body");
        let behave_body = format!("./ADV/exp/AYA_G1_{suffix}_body");
        let idle_hair = format!("./ADV/exp/AYA_C2_{suffix}_hair");
        let behave_hair = format!("./ADV/exp/AYA_G1_{suffix}_hair");
        let body_ags = build_synthetic_phyre_anim(&[
            SyntheticAnimClipDesc {
                name: &idle_body,
                start_time: 0.0,
                end_time: 2.0,
                channels: &[],
                constant_channels: &[],
            },
            SyntheticAnimClipDesc {
                name: &behave_body,
                start_time: 0.0,
                end_time: 0.5,
                channels: &[],
                constant_channels: &[],
            },
        ]);
        let hair_ags = build_synthetic_phyre_anim(&[
            SyntheticAnimClipDesc {
                name: &idle_hair,
                start_time: 0.0,
                end_time: 2.0,
                channels: &[],
                constant_channels: &[],
            },
            SyntheticAnimClipDesc {
                name: &behave_hair,
                start_time: 0.0,
                end_time: 0.5,
                channels: &[],
                constant_channels: &[],
            },
        ]);
        let body_name = format!("adv_h_ayas_{suffix}_body.ags.phyre");
        let hair_name = format!("adv_h_ayas_{suffix}_hair.ags.phyre");
        build_synthetic_gpda64(&[(&body_name, &body_ags, 0), (&hair_name, &hair_ags, 0)])
    };

    let m_uni = make_model_bundle("ayase_uni_a");
    let m_clo = make_model_bundle("ayase_clo_a");
    let m_san = make_model_bundle("ayase_san");
    let model_dat = build_synthetic_gpda64(&[
        ("ayase_uni_a.dat", &m_uni, 0),
        ("ayase_clo_a.dat", &m_clo, 0),
        ("ayase_san.dat", &m_san, 0),
    ]);

    let mb_uni = make_motion_bundle("uni_a");
    let mb_clo = make_motion_bundle("clo_a");
    let mb_san = make_motion_bundle("san");
    let motion_dat = build_synthetic_gpda64(&[
        ("adv_h_ayas_uni_a.dat", &mb_uni, 0),
        ("adv_h_ayas_clo_a.dat", &mb_clo, 0),
        ("adv_h_ayas_san.dat", &mb_san, 0),
    ]);

    let dummy_obj = build_synthetic_obj("2013/08/01 00:00:00", &[]);
    let dummy_vp = ogw_vfs::build_synthetic_gpda(&[]);
    let scene_bundle = build_synthetic_gpda64(&[
        ("TEST_MOTION.obj.gz", &dummy_obj, 0),
        ("TEST_MOTION.dat.gz", &dummy_vp, 0),
    ]);
    let script_dat = build_synthetic_gpda64(&[("TEST_MOTION.dat", &scene_bundle, 0)]);
    let resource_dat = build_synthetic_gpda64(&[
        ("model.dat", &model_dat, 0),
        ("motion.dat", &motion_dat, 0),
        ("script.dat", &script_dat, 0),
    ]);
    std::fs::write(usrdir.join("RESOURCE.DAT"), &resource_dat).unwrap();

    let res_gpda = GpdaArchive::parse(&resource_dat).unwrap();
    let mut sm_lines = vec![format!("RESOURCE.DAT 0 {} 0 0 3", resource_dat.len())];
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

    let model_csv = b"uniform,ayase_uni_a\r\ncasual,ayase_clo_a\r\nsanta,ayase_san\r\n";
    let mcl_csv = b"uniform,adv_h_ayas_uni_a\r\ncasual,adv_h_ayas_clo_a\r\nsanta,adv_h_ayas_san\r\nmissing_label,adv_h_ayas_missing\r\n";
    let ml_uni = b"ON,AYA_IDLE,IDLE,AYA_C2_uni_a\r\nON,AYA_REACT,BEHAVE,AYA_G1_uni_a\r\n";
    let ml_clo = b"ON,AYA_IDLE,IDLE,AYA_C2_clo_a\r\nON,AYA_REACT,BEHAVE,AYA_G1_clo_a\r\n";
    let ml_san = b"ON,AYA_IDLE,IDLE,AYA_C2_san\r\nON,AYA_REACT,BEHAVE,AYA_G1_san\r\n";
    let motion_list_gpda = build_synthetic_gpda64(&[
        ("adv_h_ayas_uni_a.csv", ml_uni, 0),
        ("adv_h_ayas_clo_a.csv", ml_clo, 0),
        ("adv_h_ayas_san.csv", ml_san, 0),
    ]);
    let first_script = build_synthetic_gpda64(&[
        ("zz1.tmp", &[0u8; 4], 0),
        ("zz2.tmp", &[0u8; 4], 0),
        ("zz3.tmp", &[0u8; 4], 0),
    ]);
    let first_text = build_synthetic_gpda64(&[
        ("scriptname.txt", b"TEST_MOTION\r\n", 0),
        ("model.csv", model_csv, 0),
        ("motion_change_list.csv", mcl_csv, 0),
        ("motion_list", &motion_list_gpda, 0),
    ]);
    let seekmap_gpda = build_synthetic_gpda64(&[("res.map", sm_str.as_bytes(), 0)]);
    let first_dat = build_synthetic_gpda64(&[
        ("seekmap", &seekmap_gpda, 0),
        ("script.dat", &first_script, 0),
        ("text.dat", &first_text, 0),
    ]);
    std::fs::write(usrdir.join("FIRST.DAT"), &first_dat).unwrap();

    let mut rt = SceneRuntime::open(MountedVfs::open(&dir).unwrap(), None).unwrap();
    // Ensure motion_change_list and motion_lists loaded cleanly (also populate if table loader
    // expects a different extension in synthetic tests).
    if rt.host().tables().gen3_motion_change_list.is_none() {
        rt.host_mut().tables.gen3_motion_change_list =
            Some(MotionChangeListCsv::parse(mcl_csv).unwrap());
    }
    if rt.host().tables().gen3_motion_lists.is_empty() {
        rt.host_mut().tables.gen3_motion_lists.insert(
            "adv_h_ayas_uni_a".into(),
            MotionListCsv::parse(ml_uni).unwrap(),
        );
        rt.host_mut().tables.gen3_motion_lists.insert(
            "adv_h_ayas_clo_a".into(),
            MotionListCsv::parse(ml_clo).unwrap(),
        );
        rt.host_mut().tables.gen3_motion_lists.insert(
            "adv_h_ayas_san".into(),
            MotionListCsv::parse(ml_san).unwrap(),
        );
    }

    let labels = vec![
        "uniform".to_string(),
        "casual".to_string(),
        "santa".to_string(),
    ];
    // 1. `costume_idx` picks the exact costume's motion bundle.
    assert_eq!(
        rt.host()
            .resolve_gen3_motion_bundle_stem(Some("ayase_uni_a"), &labels, Some(2))
            .as_deref(),
        Some("adv_h_ayas_san")
    );
    // 2. When `costume_idx` is unknown, `actor_bundle` suffix matching runs BEFORE `costume_labels[0]`.
    assert_eq!(
        rt.host()
            .resolve_gen3_motion_bundle_stem(Some("ayase_san"), &labels, None)
            .as_deref(),
        Some("adv_h_ayas_san")
    );
    // 3. When `costume_idx` maps to a stem absent from `motion_lists`, fall through to suffix match.
    let bad_labels = vec!["missing_label".to_string(), "uniform".to_string()];
    assert_eq!(
        rt.host()
            .resolve_gen3_motion_bundle_stem(Some("ayase_clo_a"), &bad_labels, Some(0))
            .as_deref(),
        Some("adv_h_ayas_clo_a")
    );
    // 4. When `actor_bundle` suffix doesn't match, fall back to scanning `costume_labels[0..]`.
    assert_eq!(
        rt.host()
            .resolve_gen3_motion_bundle_stem(Some("ayase_unknown"), &labels, None)
            .as_deref(),
        Some("adv_h_ayas_uni_a")
    );

    // Drive OP 1022 (uniform) -> OP 1025 -> OP 1007 IDLE -> OP 1022 (santa costume switch on visible actor).
    let host = rt.host_mut();
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1022,
        actor: "ayase".into(),
        secondary: Some("0".into()),
        mode: None,
        floats: vec![],
        ints: vec![],
        labels: labels.clone(),
    });
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1025,
        actor: "ayase".into(),
        secondary: None,
        mode: None,
        floats: vec![0.0],
        ints: vec![],
        labels: vec![],
    });
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1007,
        actor: "ayase".into(),
        secondary: Some("AYA_IDLE".into()),
        mode: Some(0),
        floats: vec![],
        ints: vec![0],
        labels: vec!["AYA_IDLE".into()],
    });
    {
        let a = &host.state.gen3.actors["ayase"];
        assert_eq!(a.motion_bundle_name.as_deref(), Some("adv_h_ayas_uni_a"));
        assert_eq!(
            a.active_body_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_uni_a_body")
        );
    }

    // Switch visible actor costume to Santa (index 2) — motion_bundle and clips must refresh.
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1022,
        actor: "ayase".into(),
        secondary: Some("2".into()),
        mode: None,
        floats: vec![],
        ints: vec![],
        labels,
    });
    {
        let a = &host.state.gen3.actors["ayase"];
        assert_eq!(a.bundle_name.as_deref(), Some("ayase_san"));
        assert_eq!(a.motion_bundle_name.as_deref(), Some("adv_h_ayas_san"));
        assert_eq!(
            a.active_body_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_body")
        );
        assert_eq!(
            a.active_hair_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_hair")
        );
    }

    // Play BEHAVE -> advance past end -> transitions cleanly back to Santa IDLE clip.
    host.on_gen3_event(&Gen3Event::ActorCmd {
        opcode: 1007,
        actor: "ayase".into(),
        secondary: Some("AYA_REACT".into()),
        mode: Some(1),
        floats: vec![],
        ints: vec![1],
        labels: vec!["AYA_REACT".into()],
    });
    assert!(host.state.gen3.actors["ayase"].motion_is_behave);
    assert_eq!(
        host.state.gen3.actors["ayase"].active_body_clip.as_deref(),
        Some("./ADV/exp/AYA_G1_san_body")
    );
    host.state.gen3.advance_animations(0.6, 0.0);
    {
        let a = &host.state.gen3.actors["ayase"];
        assert!(!a.motion_is_behave);
        assert_eq!(
            a.active_body_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_body")
        );
        assert_eq!(
            a.active_hair_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_hair")
        );
    }

    // SaveSnapshot save & restore preserves resolved active and idle animation clips.
    let snap = rt.save_snapshot();
    rt.host_mut().state.gen3.actors.clear();
    rt.host_mut().state.gen3.idle_clips.clear();
    rt.restore_snapshot(snap).unwrap();
    {
        let a = &rt.state().gen3.actors["ayase"];
        assert_eq!(a.motion_bundle_name.as_deref(), Some("adv_h_ayas_san"));
        assert_eq!(
            a.active_body_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_body")
        );
        assert_eq!(
            a.active_hair_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_hair")
        );
        let cache = rt.state().gen3.idle_clips.get("ayase").unwrap();
        assert_eq!(
            cache.body_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_body")
        );
        assert_eq!(
            cache.hair_clip.as_deref(),
            Some("./ADV/exp/AYA_C2_san_hair")
        );
    }

    let _ = std::fs::remove_dir_all(&dir);
}
