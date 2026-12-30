use super::*;
use crate::save::SaveSnapshot;
use ogw_script::{DialogueLine, IrOp, ObjOperands, VmHost};

fn build_synthetic_obj_v1_blob(body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + body.len());
    out.extend_from_slice(b"OBJ\0");
    out.extend_from_slice(&((8 + body.len()) as u32).to_le_bytes());
    out.extend_from_slice(body);
    out
}

fn build_synthetic_yakusoku_voice_dat() -> Vec<u8> {
    // Minimal valid silent AHX frame (mono, 22050 Hz, 1152 samples)
    let mut ahx = vec![0u8; 0x24];
    ahx[0] = 0x80;
    ahx[1] = 0x00;
    ahx[2..4].copy_from_slice(&0x0020u16.to_be_bytes());
    ahx[4] = 0x11;
    ahx[7] = 1;
    ahx[8..12].copy_from_slice(&22050u32.to_be_bytes());
    ahx[12..16].copy_from_slice(&1152u32.to_be_bytes());
    ahx[18] = 6;
    ahx[19] = 0;
    ahx[0x1E..0x24].copy_from_slice(b"(c)CRI");
    ahx.extend_from_slice(&[0xFF, 0xF5, 0xE0, 0xC0]);
    ahx.extend_from_slice(&[0u8; 10]);
    ahx.extend_from_slice(&[0x80, 0x01, 0x00, 0x0C]);
    ahx.extend_from_slice(b"AHXE(c)CRI\0\0");

    let lip_samples: [i16; 4] = [0, 8000, 16000, 4000];
    let audio_offset = (8 + lip_samples.len() * 2) as u32;
    let file_size = audio_offset + ahx.len() as u32;
    let mut out = Vec::with_capacity(file_size as usize);
    out.extend_from_slice(&file_size.to_le_bytes());
    out.extend_from_slice(&audio_offset.to_le_bytes());
    for s in lip_samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out.extend_from_slice(&ahx);
    out
}

#[test]
fn drives_gen10_yakusoku_loose_assets_sos_btd_mp_v1_and_translations() {
    let unique = format!(
        "ogw_gen10_yakusoku_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));

    let usr = root.join("PSP_GAME/USRDIR");
    std::fs::create_dir_all(usr.join("data/script")).unwrap();
    std::fs::create_dir_all(usr.join("data/bg")).unwrap();
    std::fs::create_dir_all(usr.join("data/mp")).unwrap();
    std::fs::create_dir_all(usr.join("data/map")).unwrap();
    std::fs::create_dir_all(usr.join("data/mp_haruhi/haruhi0101")).unwrap();
    std::fs::create_dir_all(usr.join("sound/bgm")).unwrap();
    std::fs::create_dir_all(usr.join("sound/voice")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00124|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Loose GIMs (BG + CG + MP v1 face/hair) & grayscale TGA depth maps + ITOM .mpb
    let bg_gim = build_synthetic_gim(16, 16);
    let cg_gim = build_synthetic_gim(16, 16);
    std::fs::write(usr.join("data/bg/bg001.gim"), &bg_gim).unwrap();
    std::fs::write(usr.join("data/bg/cg001.gim"), &cg_gim).unwrap();
    let mpb = ogw_motionportrait::build_synthetic_itom();
    let tga = ogw_gfx::build_synthetic_grayscale_tga(16, 16, &vec![128u8; 256]);
    std::fs::write(usr.join("data/mp_haruhi/haruhi0101/haruhi0101.mpb"), &mpb).unwrap();
    std::fs::write(usr.join("data/mp_haruhi/haruhi0101/facez.tga"), &tga).unwrap();
    std::fs::write(usr.join("data/mp_haruhi/haruhi0101/hairz.tga"), &tga).unwrap();
    std::fs::write(usr.join("data/mp_haruhi/haruhi0101/face.gim"), &bg_gim).unwrap();
    std::fs::write(usr.join("data/mp_haruhi/haruhi0101/hair.gim"), &bg_gim).unwrap();

    // Loose ADX BGM + Yakusoku voice .dat (60 Hz lip-sync + AHX)
    let bgm_adx = ogw_audio::build_synthetic_adx(&[0i16; 64], 1, 22050, None, 0);
    std::fs::write(usr.join("sound/bgm/bgm01.adx"), &bgm_adx).unwrap();
    let voice_dat = build_synthetic_yakusoku_voice_dat();
    std::fs::write(usr.join("sound/voice/v_001.dat"), &voice_dat).unwrap();

    // S.O.S. BTD table (`data/mp/0000ess0.btd`) pointing choice 0 -> `s_har0101.dat`
    let mut btd = vec![0u8; 12 + 244 + 12];
    btd[0..4].copy_from_slice(b"BTD\0");
    btd[4..8].copy_from_slice(&1u32.to_le_bytes());
    let goff = 12;
    btd[goff..goff + 6].copy_from_slice(b"AskSOS");
    btd[goff + 50..goff + 54].copy_from_slice(&[3, 1, 0, 2]);
    btd[goff + 54..goff + 67].copy_from_slice(b"s_har0101.dat");
    btd[goff + 212..goff + 219].copy_from_slice(b"Culture");
    std::fs::write(usr.join("data/mp/0000ess0.btd"), &btd).unwrap();

    // School Festival map table (`data/map/map01.bin`)
    std::fs::write(
        usr.join("data/map/map01.bin"),
        b"\x01\x00\x0e\x00s_har0101.dat",
    )
    .unwrap();

    // Entry script `s_0000ess0.dat`:
    // 0x36 BG_SHOW "bg001" | 0x5e BGM_CMD sub=0 "bgm01" | 0x03 PLAY_VOICE "v_001"
    // 0x6a MP_MOOD_DELTA (+2,+1,0,0) | 0x6b MP_TENSION_SET (65) | 0x66 MP_EXPR (0)
    // 0x21 LOAD_MAP "map01" | 0x20 SOS_TALK mode=1 | 0x00 END
    let push_len_str = |buf: &mut Vec<u8>, s: &[u8]| {
        buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
        buf.extend_from_slice(s);
    };
    let mut s0 = Vec::new();
    s0.extend_from_slice(&[0x36, 0x02]); // BG_SHOW sub=2 + 5 trailing bytes
    push_len_str(&mut s0, b"bg001");
    s0.extend_from_slice(&[0u8; 5]);
    s0.extend_from_slice(&[0x5e, 0x00]); // BGM_CMD sub=0 + string + 4 bytes
    push_len_str(&mut s0, b"bgm01");
    s0.extend_from_slice(&[0u8; 4]);
    s0.push(0x03); // PLAY_VOICE
    push_len_str(&mut s0, b"v_001");
    s0.extend_from_slice(&[0x6a, 2, 0]); // MP_MOOD_DELTA (2 bytes)
    s0.extend_from_slice(&[0x6b, 65, 0, 0]); // MP_TENSION_SET (3 bytes)
    s0.extend_from_slice(&[0x66, 0, 0, 0, 0]); // MP_EXPR sub=0 (3 bytes)
    s0.push(0x21); // LOAD_MAP
    push_len_str(&mut s0, b"map01");
    s0.extend_from_slice(&[0x20, 0x01, 0x00]); // SOS_TALK mode=1 -> loads `0000ess0.btd`
    s0.push(0x00);
    std::fs::write(
        usr.join("data/script/s_0000ess0.dat"),
        build_synthetic_obj_v1_blob(&s0),
    )
    .unwrap();

    // Target script `s_har0101.dat`:
    // 0x3d TEXTBOX_SPEAKER sub=0 speaker=2 (Haruhi) | 0x01 PRINT_TEXT "テスト" | 0x7c ENDING_UNLOCK(1) | 0x00 END
    let mut s1 = Vec::new();
    s1.extend_from_slice(&[0x3d, 0x00, 0x02, 0x00, 0x00, 0x00]);
    s1.push(0x01);
    push_len_str(&mut s1, &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]); // Shift-JIS "テスト"
    s1.extend_from_slice(&[0x7c, 0x01, 0x00]);
    s1.push(0x00);
    std::fs::write(
        usr.join("data/script/s_har0101.dat"),
        build_synthetic_obj_v1_blob(&s1),
    )
    .unwrap();

    // Loose-file JSON translation override for `s_har0101`
    let tr_dir = ovr_dir.join("ULJS-00124/translations");
    std::fs::create_dir_all(&tr_dir).unwrap();
    let tr_json = r#"{
        "1": "SOS Brigade Test!"
    }"#;
    std::fs::write(tr_dir.join("s_har0101.json"), tr_json).unwrap();

    // Mount with override dir & verify auto-detection
    let vfs = MountedVfs::open(&root)
        .unwrap()
        .with_override_dir(ovr_dir.clone());
    assert_eq!(vfs.features().generation, EngineGeneration::Gen1_0);
    assert!(vfs.features().is_loose_filesystem);
    assert!(vfs.features().has_mpb_v1);
    assert_eq!(
        vfs.features().audio_middleware,
        ogw_vfs::AudioMiddleware::CriLooseAdxAhx
    );
    assert_eq!(
        vfs.features().portrait_backend,
        ogw_vfs::PortraitBackend::MotionPortraitV1
    );
    let known = crate::profile::lookup_known_game("ULJS-00124").unwrap();
    assert_eq!(known.expected_generation, EngineGeneration::Gen1_0);

    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    rt.set_verify_audio_headers(true);
    rt.update(0.05).unwrap();
    // Second frame ticks the loaded MotionPortrait v1 actor and evaluates its meshes
    rt.update(0.05).unwrap();

    // Stopped at S.O.S. `.btd` topic menu with live MotionPortrait v1 actor + map pins + BG + audio headers!
    assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
    assert_eq!(rt.state().stats.bg_resolved, 1);
    assert_eq!(rt.state().stats.bgm_headers_ok, 1);
    assert_eq!(rt.state().stats.voice_headers_ok, 1);
    assert_eq!(rt.state().stats.voicepack_entries_synced, 1);
    assert_eq!(rt.state().stats.mp_models_loaded, 1);
    assert!(rt.state().sos_state.active);
    assert_eq!(rt.state().sos_state.tension, 65);
    assert_eq!(rt.state().sos_state.mood[0], 2);
    assert_eq!(rt.state().map_pins.len(), 1);
    assert!(rt.state().motion_portrait.is_some());
    assert!(rt.state().stats.mp_meshes_evaluated > 0);

    // SaveManager snapshot round-trip + restore preserves `sos_state` & reloads Gen 1.0 MP v1 rig!
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert!(snap.sos_state.is_some());
    assert!(snap.motion_portrait.is_some());
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded, snap);

    // Choose S.O.S. topic `(0, 0)` -> adds mood weights `[3,1,0,2]` and jumps to `s_har0101.dat`
    rt.expand_mp_topic(0);
    let _ = rt.choose_mp_topic_option(0, 0).unwrap();
    assert_eq!(rt.state().sos_state.mood[0], 5); // 2 + 3
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(rt.state().stats.translation_overrides_applied, 1);
    let dlg_text = rt.state().dialogue.as_ref().unwrap().line.plain_text();
    assert!(
        dlg_text.contains("SOS Brigade Test!"),
        "expected translated dialogue, got: {dlg_text:?}"
    );

    // Advance to finish `s_har0101.dat` (triggers 0x7c ENDING_UNLOCK)
    rt.advance().unwrap();
    if *rt.block() == RuntimeBlock::Dialogue {
        rt.advance().unwrap();
    }
    assert!(rt.state().cleared_endings.contains("ULJS-00124:END_001"));

    // Verify FlowchartGraph & GalleryCatalog on Gen 1.0
    let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
    assert_eq!(flowchart.nodes.len(), 2);
    let gallery = rt.host_mut().build_gallery_catalog();
    assert_eq!(gallery.cg_groups.len(), 1);
    assert_eq!(gallery.bgm_tracks.len(), 1);

    // Verify restore_snapshot reloads Gen 1.0 MP v1 actor and loose BG path cleanly
    assert!(!loaded.scene_layer_paths.is_empty());
    rt.restore_snapshot(loaded).unwrap();
    assert_eq!(rt.state().sos_state.tension, 65);
    assert!(rt.state().motion_portrait.is_some());
    assert!(rt.state().stats.resolution_errors.is_empty());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ovr_dir);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn drives_gen20b_tsuisou_res_dat_funi_sos2_and_phase_jump_flowchart() {
    let unique = format!(
        "ogw_gen20b_tsuisou_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));

    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00371|0000000000000000|0001|G             |",
    )
    .unwrap();
    let bgm_awb = build_synthetic_afs2(&[(0, b"HCA\0")], 32);
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), &bgm_awb).unwrap();

    // Synthetic `.funi` 3D Union archive with FSKL + FMDL + FMOT + GIM + 0-byte external ref GIM
    let fskl = ogw_motionportrait::build_synthetic_fskl();
    let fmdl = ogw_motionportrait::build_synthetic_fmdl("tex0", "Face");
    let fmot = ogw_motionportrait::build_synthetic_fmot("Face", 4);
    let gim = build_synthetic_gim(16, 16);
    let funi_bytes = ogw_motionportrait::build_synthetic_funi(&[
        (
            ogw_motionportrait::FuniEntryKind::Fskl,
            "MG_HARU.fskl",
            &fskl,
        ),
        (ogw_motionportrait::FuniEntryKind::Fmdl, "body.fmdl", &fmdl),
        (ogw_motionportrait::FuniEntryKind::Fmot, "idle.fmot", &fmot),
        (ogw_motionportrait::FuniEntryKind::Gim, "tex0", &gim),
        // 0-byte external placeholder (must be skipped cleanly, just like retail `03.funi`)
        (
            ogw_motionportrait::FuniEntryKind::Gim,
            "shared_ext_ref",
            &[],
        ),
    ]);

    // Synthetic Gen 2.0b RES.DAT CSV tables (Shift-JIS, matching exact retail schemas)
    let (charas_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("ハルヒ,sg_name000\r\n");
    let (items_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("0,腕章,select0,get0,list0\r\n");
    let (mails_sjis, _, _) = encoding_rs::SHIFT_JIS
        .encode("朝比奈みくる,キョン,北高,1日目,10:30,みくるからの連絡,\"部室に来てください\"\r\n");
    let (pamphlet_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("1030,A01_07AA0,北高文化祭\r\n");
    let (stamps_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("0,1,120,80,32,7\r\n");

    // Debug script #0 (`A00_00AA0`): just returns
    let debug_obj = build_synthetic_obj("2011/03/28 00:00:00", &[(705, &[0; 4])]);

    // Story script #1 (`A01_07AA0`):
    // [0] OP 1100 bookmark #5
    // [1] OP 1300 sub=0 item #0 (団長腕章)
    // [2] OP 1400 day=1 hour=10 min=30 + "Union_MAP01"
    // [3] OP 1706 sub=0 actor="MG_HARU" (loads `.funi` 3D Union rig)
    // [4] OP 1600 sub=0 mail #0 (Mikuru Hint Mail -> DocumentPopup)
    // [5] OP 1700 S.O.S. II topic menu -> option 0 jumps to [6]
    // [6] OP 100 Dialogue ("追想テスト")
    // [7] OP 1800 chapter banner
    // [8] OP 2200 ending #3
    // [9] OP 705 RETURN
    let op1100 = 5i32.to_le_bytes().to_vec();
    let mut op1300 = Vec::new();
    op1300.extend_from_slice(&0u16.to_le_bytes()); // subcmd 0 = acquire item
    op1300.extend_from_slice(&0u16.to_le_bytes());
    op1300.extend_from_slice(&0i32.to_le_bytes()); // item_id 0

    let mut op1400 = Vec::new();
    op1400.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0 = day/clock
    let packed_time = (1u32 << 24) | (1030u32 << 8); // Day 1 10:30
    op1400.extend_from_slice(&packed_time.to_le_bytes());

    let mut op1706 = Vec::new();
    op1706.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0
    op1706.extend_from_slice(&utf16_prefixed("MG_HARU"));
    op1706.extend_from_slice(&0.0f32.to_le_bytes());
    op1706.extend_from_slice(&0.0f32.to_le_bytes());
    op1706.extend_from_slice(&0.0f32.to_le_bytes());

    let mut op1600 = Vec::new();
    op1600.extend_from_slice(&0u32.to_le_bytes()); // subcmd 0
    op1600.extend_from_slice(&0u32.to_le_bytes()); // mail_id 0

    let mut op1700 = Vec::new();
    op1700.extend_from_slice(&1u32.to_le_bytes()); // 1 group
    op1700.extend_from_slice(&utf16_prefixed("話題グループ")); // group title
    op1700.extend_from_slice(&0u32.to_le_bytes()); // group_id
    op1700.extend_from_slice(&1u32.to_le_bytes()); // 1 option
    op1700.extend_from_slice(&utf16_prefixed("元の話題")); // option label
    op1700.extend_from_slice(&6u32.to_le_bytes()); // target_insn = 6
    op1700.extend_from_slice(&10u32.to_le_bytes()); // topic_id

    let mut op100 = Vec::new();
    op100.extend_from_slice(&(-1i16).to_le_bytes()); // voice_id (Gen 2.0b uses 4-byte header)
    op100.extend_from_slice(&0i16.to_le_bytes()); // speaker_id 0 -> ハルヒ from Charactersname.csv
    op100.extend_from_slice(&utf16_prefixed("追想テスト"));

    let mut op1800 = Vec::new();
    op1800.extend_from_slice(&1u32.to_le_bytes()); // banner id
    op1800.extend_from_slice(&utf16_prefixed("Phase 1 Start"));
    let op2200 = 3i32.to_le_bytes().to_vec();

    let story_obj = build_synthetic_obj(
        "2011/03/28 00:00:00",
        &[
            (1100, &op1100),
            (1300, &op1300),
            (1400, &op1400),
            (1706, &op1706),
            (1600, &op1600),
            (1700, &op1700),
            (100, &op100),
            (1800, &op1800),
            (2200, &op2200),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let mut archive = vec![0u8; 65536];
    let mut cursor = 2048usize;
    let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
        let off = cursor;
        archive[off..off + bytes.len()].copy_from_slice(bytes);
        cursor = (off + bytes.len() + 2047) & !2047;
        (off, bytes.len(), crc32_mpeg2(bytes))
    };
    let (off_funi, len_funi, crc_funi) = put(&funi_bytes);
    let (off_ch, len_ch, crc_ch) = put(charas_sjis.as_ref());
    let (off_it, len_it, crc_it) = put(items_sjis.as_ref());
    let (off_ml, len_ml, crc_ml) = put(mails_sjis.as_ref());
    let (off_pm, len_pm, crc_pm) = put(pamphlet_sjis.as_ref());
    let (off_st, len_st, crc_st) = put(stamps_sjis.as_ref());
    let (off_s0, len_s0, crc_s0) = put(&debug_obj);
    let (off_s1, len_s1, crc_s1) = put(&story_obj);
    let (off_vp, len_vp, crc_vp) = put(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "res.dat 0 65536 0 0 3 \r\n\
         \tunion 2048 16384 0 0 1 \r\n\
         \t\tMG_HARU.funi {off_funi} {len_funi} {crc_funi} \r\n\
         \ttext 16384 16384 0 0 5 \r\n\
         \t\tCharactersname.csv {off_ch} {len_ch} {crc_ch} \r\n\
         \t\titemlist.dat 16384 4096 0 0 1 \r\n\
         \t\t\titemlist.csv {off_it} {len_it} {crc_it} \r\n\
         \t\thintmail.csv {off_ml} {len_ml} {crc_ml} \r\n\
         \t\tpamphlet.dat 16384 4096 0 0 1 \r\n\
         \t\t\tA1.csv {off_pm} {len_pm} {crc_pm} \r\n\
         \t\tstamp.dat 16384 4096 0 0 1 \r\n\
         \t\t\tstamp.csv {off_st} {len_st} {crc_st} \r\n\
         \tscript 32768 32768 0 0 2 \r\n\
         \t\tA00_00AA0 32768 8192 0 0 2 \r\n\
         \t\t\t000scriptA00_00AA0.obj.gz {off_s0} {len_s0} {crc_s0} \r\n\
         \t\t\t001voicepack.gz {off_vp} {len_vp} {crc_vp} \r\n\
         \t\tA01_07AA0 40960 16384 0 0 2 \r\n\
         \t\t\t000scriptA01_07AA0.obj.gz {off_s1} {len_s1} {crc_s1} \r\n\
         \t\t\t001voicepack.gz {off_vp} {len_vp} {crc_vp} \r\n"
    );
    let text_gpda =
        build_synthetic_gpda(&[("scriptname.txt  ", b"A00_00AA0.txt\r\nA01_07AA0.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&2u32.to_le_bytes());
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&10u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&6u32.to_le_bytes());
    let script_gpda =
        build_synthetic_gpda(&[("zz1.tmp ", &z1), ("zz2.tmp ", &z2), ("zz3.tmp ", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat ", sm_text.as_bytes()),
        ("text.dat    ", &text_gpda),
        ("script.dat  ", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    // Loose-file JSON translation override for `A01_07AA0` (both dialogue + Sos2TopicMenu!)
    let tr_dir = ovr_dir.join("ULJS-00371/translations");
    std::fs::create_dir_all(&tr_dir).unwrap();
    let tr_json = r#"{
        "5": ["Translated SOS II Topic"],
        "6": "Tsuisou Reminiscence!"
    }"#;
    std::fs::write(tr_dir.join("A01_07AA0.json"), tr_json).unwrap();

    // Mount & verify Gen 2.0b auto-detection + RES.DAT CSV tables
    let vfs = MountedVfs::open(&root)
        .unwrap()
        .with_override_dir(ovr_dir.clone());
    assert_eq!(vfs.features().generation, EngineGeneration::Gen2_0b);
    assert!(vfs.features().has_funi_union);
    assert_eq!(
        vfs.features().audio_middleware,
        ogw_vfs::AudioMiddleware::CriAwbHca
    );
    assert_eq!(
        vfs.features().portrait_backend,
        ogw_vfs::PortraitBackend::MotionPortraitUnion
    );
    let known = crate::profile::lookup_known_game("ULJS-00371").unwrap();
    assert_eq!(known.expected_generation, EngineGeneration::Gen2_0b);

    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    rt.set_verify_audio_headers(true);
    assert_eq!(rt.host().entry_script_id(), 1);
    assert_eq!(rt.host().tables().hint_mails.len(), 1);
    assert_eq!(rt.host().tables().pamphlet_phases.len(), 1);
    assert_eq!(rt.host().tables().stamps.len(), 1);

    // Step 1: executes OP 1100, 1300, 1400, 1706, and pauses on OP 1600 Mikuru Hint Mail popup!
    rt.update(0.05).unwrap();
    // Second frame ticks the loaded `.funi` 3D Union rig and evaluates its skinned meshes
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::DocumentPopup);
    assert!(rt
        .state()
        .sos2_state
        .bookmarks
        .contains(&"PHASE_BM_005".to_string()));
    assert_eq!(rt.state().inventory.len(), 1);
    assert_eq!(rt.state().inventory[0].name, "腕章");
    assert_eq!(rt.state().sos2_state.hour, 10);
    assert_eq!(rt.state().sos2_state.minute, 30);
    assert_eq!(rt.state().stats.mp_models_loaded, 1);
    assert!(rt.state().stats.mp_meshes_evaluated > 0);
    let mail = rt.state().document_popup.as_ref().unwrap();
    assert_eq!(mail.title.as_deref(), Some("みくるからの連絡"));

    // SaveManager snapshot round-trip + restore preserves `sos2_state` & reloads `.funi` 3D rig
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert!(snap.sos2_state.is_some());
    assert!(snap.motion_portrait.is_some());
    mgr.save_slot(0, &snap).unwrap();
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded, snap);

    // Advance past Mikuru Hint Mail -> stops at OP 1700 S.O.S. II Topic Menu (with translated label!)
    rt.advance().unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
    assert_eq!(rt.state().stats.translation_overrides_applied, 2);
    let menu = rt.state().mp_topic_menu.as_ref().unwrap();
    assert_eq!(menu.slots[0].options[0].label, "Translated SOS II Topic");

    // Choose topic `(0, 0)` -> jumps to [6] translated dialogue with Charactersname.csv speaker!
    rt.expand_mp_topic(0);
    let _ = rt.choose_mp_topic_option(0, 0).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    let dlg = rt.state().dialogue.as_ref().unwrap();
    assert_eq!(dlg.insn_index, 6);
    assert_eq!(dlg.speaker_name.as_deref(), Some("ハルヒ"));
    assert!(dlg.line.plain_text().contains("Tsuisou Reminiscence!"));

    // Advance past dialogue -> executes OP 1800 banner + OP 2200 ending unlock + OP 705 RETURN
    rt.advance().unwrap();
    if *rt.block() == RuntimeBlock::Dialogue {
        rt.advance().unwrap();
    }
    assert_eq!(*rt.block(), RuntimeBlock::Halted);
    assert!(rt
        .state()
        .cleared_endings
        .contains("ULJS-00371:SOS2_END_003"));

    // Verify Timeline / Phase-Jump FlowchartGraph skips `A00_00AA0` debug script
    let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
    assert_eq!(flowchart.nodes.len(), 1);
    assert_eq!(flowchart.nodes[0].script_stem, "A01_07AA0");

    // Verify restore_snapshot reloads `.funi` 3D Union rig cleanly
    rt.restore_snapshot(loaded).unwrap();
    assert_eq!(rt.state().sos2_state.hour, 10);
    assert!(rt.state().motion_portrait.is_some());
    assert!(rt.state().stats.resolution_errors.is_empty());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ovr_dir);
    let _ = std::fs::remove_dir_all(&save_dir);
}

fn push_u16_str(buf: &mut Vec<u8>, s: &str) {
    let units: Vec<u16> = s.encode_utf16().collect();
    buf.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        buf.extend_from_slice(&u.to_le_bytes());
    }
}

fn build_synthetic_haganai_flowmap_dat() -> Vec<u8> {
    let mut out = Vec::new();
    for w in [1u32, 1, 1] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    push_u16_str(&mut out, "header");
    for w in [1u32, 1] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    push_u16_str(&mut out, "header");
    out.extend_from_slice(&2u32.to_le_bytes()); // 2 nodes

    // Node 0: Start
    out.push(1); // kind
    out.push(24); // grid_y
    out.extend_from_slice(&1u16.to_be_bytes()); // grid_x
    out.push(0); // flag
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 CG id
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 keyword id
    out.extend_from_slice(&9u16.to_le_bytes());
    push_u16_str(&mut out, "プロローグ");
    push_u16_str(&mut out, "南の島で");
    push_u16_str(&mut out, "");
    push_u16_str(&mut out, "");
    push_u16_str(&mut out, "");
    push_u16_str(&mut out, "共通ルート");

    // Node 1: Ending
    out.push(4); // kind = ending
    out.push(13); // grid_y
    out.extend_from_slice(&2u16.to_be_bytes()); // grid_x
    out.push(0);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    push_u16_str(&mut out, "夜空ルートED");
    push_u16_str(&mut out, "エンディング");
    push_u16_str(&mut out, "選択肢A");
    push_u16_str(&mut out, "");
    push_u16_str(&mut out, "");
    push_u16_str(&mut out, "夜空ルート");

    // 1 edge: 0 -> 1
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out
}

#[test]
fn haganai_gen20c_full_subsystem_live2d_flowmap_gallery_translation_and_save_roundtrip() {
    let unique = format!(
        "ogw_haganai_full_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let ovr_dir = std::env::temp_dir().join(format!("{unique}_ovr"));
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    let sys_dir = root.join("PSP_GAME/SYSDIR");
    let usr_dir = root.join("PSP_GAME/USRDIR");
    let ins_dir = root.join("PSP_GAME/INSDIR");
    std::fs::create_dir_all(&sys_dir).unwrap();
    std::fs::create_dir_all(&usr_dir).unwrap();
    std::fs::create_dir_all(&ins_dir).unwrap();
    std::fs::create_dir_all(ovr_dir.join("ULJS-00459/translations")).unwrap();

    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00459|0000000000000000|0001|G",
    )
    .unwrap();
    std::fs::write(sys_dir.join("EBOOT.BIN"), b"\x7fELF").unwrap();

    // Minimal synthetic Live2D .moc v9 & .gim
    let moc_bytes = ogw_live2d::build_synthetic_moc(1280, 1380, ogw_live2d::BlendMode::Alpha);
    let gim_bytes = build_synthetic_gim(4, 4);

    // Script 0: `_0000Index` (developer jump menu — must be skipped!)
    let s0_raw = build_synthetic_obj("2012/01/12", &[(705, &[0u8; 4])]);

    // Script 1: `_0011ess0` (real entry!)
    //   [0] OP 1800 flowmap node 0
    //   [1] OP 1004 keyword 9 (ビーチバレー)
    //   [2] OP 1900 mode (1, 2)
    //   [3] OP 1901 tomo rank check -> L[997]
    //   [4] OP 227  bg preload (14, 15)
    //   [5] OP 226  dual bg effect (0, 3, 2, 14, 15)
    //   [6] OP 229  layer fx 229 (245, 400)
    //   [7] OP 1500 sub=2 load model 0 into slot 0
    //   [8] OP 1500 sub=3 visible slot 0 = 1
    //   [9] OP 1500 sub=7 slot 0 char_id = 1 (星奈)
    //  [10] OP 1500 sub=19 special_state slot 0 = 1
    //  [11] OP 1500 sub=22 layer_flag slot 0 = 2
    //  [12] OP 1500 sub=24 tint_u8 all slots (-1) -> (128, 192, 255, 0)
    //  [13] OP 100  dialogue with ≪RUBY≫ markup & speaker_id=1 (星奈)
    //  [14] OP 1005 map select "0", hide [0]
    //  [15] OP 705  return
    let l2d_load: Vec<u8> = [2i32, 1, 0, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let l2d_vis: Vec<u8> = [3i32, 0, 1, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let l2d_char: Vec<u8> = [7i32, 0, 1, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let l2d_spec: Vec<u8> = [19i32, 0, 1]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let l2d_lflag: Vec<u8> = [22i32, 0, 2, 0, 0, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();
    let l2d_tint_all: Vec<u8> = [24i32, -1, 128, 192, 255, 0]
        .into_iter()
        .flat_map(i32::to_le_bytes)
        .collect();

    let mut op100_msg = vec![0u8];
    op100_msg.extend_from_slice(&(-1i16).to_le_bytes());
    op100_msg.extend_from_slice(&1i16.to_le_bytes()); // 星奈
    push_u16_str(
        &mut op100_msg,
        "≪RUBY≫隣人部≪RT COLOR=#FFFFFF≫りんじんぶ≪/RUBY≫よ！",
    );

    let mut op1005 = Vec::new();
    push_u16_str(&mut op1005, "0");
    op1005.extend_from_slice(&1u32.to_le_bytes());
    op1005.extend_from_slice(&0u32.to_le_bytes()); // hide index 0

    let s1_raw = build_synthetic_obj(
        "2012/01/12",
        &[
            (1800, &[0u8; 8]),
            (1004, &[9, 0, 0, 0, 0, 0, 0, 0]),
            (1900, &[1, 0, 0, 0, 2, 0, 0, 0]),
            (1901, &[0u8; 8]),
            (
                227,
                &[14i32, 15]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            (
                226,
                &[0i32, 3, 2, 14, 15, 0]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            (
                229,
                &[245i32, 400, 0, 0, 0, 0]
                    .into_iter()
                    .flat_map(i32::to_le_bytes)
                    .collect::<Vec<_>>(),
            ),
            (1500, &l2d_load),
            (1500, &l2d_vis),
            (1500, &l2d_char),
            (1500, &l2d_spec),
            (1500, &l2d_lflag),
            (1500, &l2d_tint_all),
            (100, &op100_msg),
            (1005, &op1005),
            (705, &[0u8; 4]),
        ],
    );

    // Script 2: `_0021yoz0` (destination jumped to by MapSelect -> runs AAA conversation!)
    let mut aaa_opt0 = Vec::new();
    for w in [0u32, 0, 0, 0] {
        aaa_opt0.extend_from_slice(&w.to_le_bytes());
    }
    push_u16_str(&mut aaa_opt0, "夜空に話す");
    let mut aaa_dlg = Vec::new();
    aaa_dlg.extend_from_slice(&0u32.to_le_bytes()); // voice_id = 0
    aaa_dlg.extend_from_slice(&0i32.to_le_bytes()); // speaker_id = 0 (夜空)
    push_u16_str(&mut aaa_dlg, "ふっ、おせーぞ。");
    for w in [1u32, 80, 60, 0.7f32.to_bits(), 2500, 250, 0, 1] {
        aaa_dlg.extend_from_slice(&w.to_le_bytes());
    }
    let aaa_result: Vec<u8> = [0u32, 5, 0, 0, 1, 6]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let s2_raw = build_synthetic_obj(
        "2012/01/12",
        &[
            (1800, &[1u8, 0, 0, 0, 0, 0, 0, 0]),
            (1007, &[0, 0, 0, 0, 0, 0, 0, 0]),
            (1013, &aaa_opt0),
            (1012, &aaa_dlg),
            (1010, &aaa_result),
            (705, &[0u8; 4]),                   // @5 default timeout
            (1004, &[22, 0, 0, 0, 0, 0, 0, 0]), // @6 selected opt0 -> keyword 22!
            (705, &[0u8; 4]),                   // @7
        ],
    );

    let (map_csv_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
        "ON,SET_MAP,無人島,mujin_hiru,0,0,480,272\r\n\
         ON,SET_PLACE,無人島,波打ち際,355,210,_0000Index,1,yozo_03,52,80,2,2,0.8,0,1,2,2,1\r\n\
         ON,SET_PLACE,無人島,海,400,135,_0021yoz0,1,sena_02,55,80,2,1,0.8,0,2,0,0,2\r\n",
    );
    let settings_raw = b"SET_MAP, 3\r\nSET_PLACE, 3\r\n";
    let flowmap_bytes = build_synthetic_haganai_flowmap_dat();
    let (album_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
        "\"#line 1 \"\"temp2.txt\"\"\"\r\n\
         隣人部活動中,0,-1,,,,0,,,,,,\r\n\
         合宿だ！,-2,,,,,-1,,,,,,\r\n",
    );
    let vp_bytes = build_synthetic_gpda(&[]);

    let mut archive = vec![0u8; 131072];
    let mut cursor = 2048usize;
    let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
        let off = cursor;
        archive[off..off + bytes.len()].copy_from_slice(bytes);
        cursor = (off + bytes.len() + 2047) & !2047;
        (off, bytes.len(), crc32_mpeg2(bytes))
    };
    let (o_moc, l_moc, c_moc) = put(&moc_bytes);
    let (o_tex, l_tex, c_tex) = put(&gim_bytes);
    let (o_s0, l_s0, c_s0) = put(&s0_raw);
    let (o_s1, l_s1, c_s1) = put(&s1_raw);
    let (o_s2, l_s2, c_s2) = put(&s2_raw);
    let (o_vp, l_vp, c_vp) = put(&vp_bytes);
    let (o_mp, l_mp, c_mp) = put(map_csv_sjis.as_ref());
    let (o_ms, l_ms, c_ms) = put(settings_raw);
    let (o_fm, l_fm, c_fm) = put(&flowmap_bytes);
    let (o_al, l_al, c_al) = put(album_sjis.as_ref());
    std::fs::write(ins_dir.join("RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "resource.dat 0 131072 0 0 5 \r\n\
         \tlive2d.dat  2048 8192 0 0 2 \r\n\
         \t\tlive2d_model.dat  2048 4096 0 0 1 \r\n\
         \t\t\tCG022.moc {o_moc} {l_moc} {c_moc} \r\n\
         \t\tlive2d_texture.dat  4096 4096 0 0 1 \r\n\
         \t\t\tCG022_texture_00.gim {o_tex} {l_tex} {c_tex} \r\n\
         \tscript.dat  8192 32768 0 0 3 \r\n\
         \t\t_0000Index.dat  8192 8192 0 0 2 \r\n\
         \t\t\t_0000Index.obj.gz {o_s0} {l_s0} {c_s0} \r\n\
         \t\t\t_0000Index.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
         \t\t_0011ess0.dat  16384 8192 0 0 2 \r\n\
         \t\t\t_0011ess0.obj.gz {o_s1} {l_s1} {c_s1} \r\n\
         \t\t\t_0011ess0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
         \t\t_0021yoz0.dat  24576 8192 0 0 2 \r\n\
         \t\t\t_0021yoz0.obj.gz {o_s2} {l_s2} {c_s2} \r\n\
         \t\t\t_0021yoz0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
         \timage_map.dat  40960 8192 0 0 1 \r\n\
         \t\tcsv.dat  40960 8192 0 0 2 \r\n\
         \t\t\tmap00.csv {o_mp} {l_mp} {c_mp} \r\n\
         \t\t\tsettings.txt {o_ms} {l_ms} {c_ms} \r\n\
         \tmain_resource.dat  49152 8192 0 0 1 \r\n\
         \t\tmain_resource_data.dat  49152 8192 0 0 1 \r\n\
         \t\t\tflowmap.dat  49152 8192 0 0 1 \r\n\
         \t\t\t\tmap.dat {o_fm} {l_fm} {c_fm} \r\n\
         \tomake.dat  57344 8192 0 0 1 \r\n\
         \t\tomake_cg.dat  57344 8192 0 0 1 \r\n\
         \t\t\tdata.dat  57344 8192 0 0 1 \r\n\
         \t\t\t\tAlbumList.txt {o_al} {l_al} {c_al} \r\n"
    );

    // first.dat with trailing spaces, vl_flg.txt.gz, AND leftover Oreimo loadscriptimage.csv.gz
    let (vl_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(
        "#define VL_KEYWORD_BEACHVOLLEY ?L9 //ビーチバレー\r\n\
         #define VL_KEYWORD_BUINNOKIZUNA ?L22 //部員の絆\r\n",
    );
    let text_gpda = build_synthetic_gpda(&[
        (
            "scriptname.txt.gz",
            b"_0000Index.txt\r\n_0011ess0.txt\r\n_0021yoz0.txt\r\n",
        ),
        ("selist.txt.gz", b"se001.hca\r\n"),
        ("loadscriptimage.csv.gz", b"AASTARTPOINT.txt,0,0,0,1\r\n"),
        ("vl_flg.txt.gz", vl_sjis.as_ref()),
    ]);
    let zz1_bytes: Vec<u8> = [3u32, 0, 0, 0]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let zz2_bytes = 0u32.to_le_bytes().to_vec();
    let zz3_bytes = 0u32.to_le_bytes().to_vec();
    let script_meta = build_synthetic_gpda(&[
        ("zz1.tmp", &zz1_bytes),
        ("zz2.tmp", &zz2_bytes),
        ("zz3.tmp", &zz3_bytes),
    ]);
    let first_bytes = build_synthetic_gpda(&[
        ("text.dat ", &text_gpda),
        ("script.dat ", &script_meta),
        ("seekmap.dat ", sm_text.as_bytes()),
    ]);
    std::fs::write(usr_dir.join("first.dat"), &first_bytes).unwrap();
    std::fs::write(usr_dir.join("bgm.awb"), build_synthetic_afs2(&[], 32)).unwrap();
    std::fs::write(usr_dir.join("se.awb"), build_synthetic_afs2(&[], 32)).unwrap();
    std::fs::write(usr_dir.join("voice.awb"), build_synthetic_afs2(&[], 32)).unwrap();
    std::fs::write(usr_dir.join("comment.awb"), build_synthetic_afs2(&[], 32)).unwrap();

    // Loose-file JSON translation overrides for `_0021yoz0` (OP 1012 + OP 1013!)
    std::fs::write(
        ovr_dir.join("ULJS-00459/translations/_0021yoz0.json"),
        r#"{
            "2": "Talk to Yozora",
            "3": "Heh, you're late."
        }"#,
    )
    .unwrap();

    let vfs = MountedVfs::open(&root)
        .unwrap()
        .with_override_dir(ovr_dir.clone());
    assert_eq!(vfs.features().generation, EngineGeneration::Gen2_0c);
    assert_eq!(
        crate::profile::lookup_known_game("ULJS-00459")
            .unwrap()
            .expected_generation,
        EngineGeneration::Gen2_0c
    );

    let mut rt = SceneRuntime::open(vfs, None).unwrap();
    // Skips _0000Index (0) and boots _0011ess0 (1)!
    assert_eq!(rt.host().entry_script_id(), 1);
    // Leftover Oreimo 1 loadscriptimage.csv.gz ignored on Gen 2.0c!
    assert!(rt.host().tables().load_script_image.is_none());
    assert_eq!(
        rt.host().tables().vl_flags.as_ref().unwrap().entries.len(),
        2
    );
    assert_eq!(rt.host().tables().map_csvs.len(), 1);

    // Execute _0011ess0 up to dialogue [13]
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    let dlg = rt.state().dialogue.as_ref().unwrap();
    assert_eq!(dlg.speaker_name.as_deref(), Some("星奈"));
    assert_eq!(dlg.line.plain_text(), "隣人部(りんじんぶ)よ！");
    assert_eq!(rt.state().haganai.current_flowmap_node, Some(0));
    assert_eq!(rt.state().haganai.unlocked_keywords.len(), 1);
    assert_eq!(
        rt.state().haganai.unlocked_keywords[0].display_name,
        "ビーチバレー"
    );
    assert_eq!(
        rt.state().keyword_toast.as_ref().unwrap().display_name,
        "ビーチバレー"
    );
    assert_eq!(rt.state().haganai.active_mode_id, Some(2));
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Local, 997), 4);
    assert_eq!(rt.state().haganai.preloaded_bgs, [14, 15]);
    assert_eq!(rt.state().haganai.last_dual_bg_ids, [14, 15]);
    assert_eq!(rt.state().haganai.last_layer_fx_229, Some((245, 400)));

    // Verify Live2D subcmds 15/19/22/24 + effective_tint()
    let actor = rt.state().live2d_portraits.get(&0).unwrap();
    assert_eq!(actor.character_id, 1);
    assert!(actor.special_state());
    assert_eq!(actor.layer_flag(), 2);
    let eff = actor.effective_tint();
    assert!((eff[0] - 128.0 / 255.0).abs() < 0.02);
    assert!((eff[1] - 192.0 / 255.0).abs() < 0.02);
    assert!((eff[2] - 1.0).abs() < 0.02);

    // SaveManager JSON + 160x90 PNG thumbnail round-trip
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert!(snap.haganai_state.is_some());
    let thumb_rgba = vec![200u8; 4 * 4 * 4];
    mgr.save_slot_with_thumbnail(0, &snap, Some((4, 4, &thumb_rgba)))
        .unwrap();
    let slots = mgr.list_slots(2);
    assert!(slots[0].thumbnail_path.is_some());
    let loaded = mgr.load_slot(0).unwrap();
    assert_eq!(loaded, snap);

    // Advance past dialogue -> OP 1005 MapSelect (index 0 hidden, only 海 -> _0021yoz0 visible!)
    rt.advance().unwrap();
    if *rt.block() == RuntimeBlock::Dialogue {
        rt.advance().unwrap();
    }
    assert_eq!(*rt.block(), RuntimeBlock::MapSelect);
    let ms = rt.state().map_select.as_ref().unwrap();
    assert_eq!(ms.places.len(), 1);
    assert_eq!(ms.places[0].place_name, "海");
    assert_eq!(ms.places[0].script_stem, "_0021yoz0");

    // Select destination -> jumps to _0021yoz0, runs AAA bubble + AAA choice with translations!
    rt.select_map_place(0).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::AaaChoice);
    assert_eq!(rt.state().haganai.aaa_bubbles.len(), 1);
    assert_eq!(rt.state().haganai.aaa_bubbles[0].text, "Heh, you're late.");
    assert_eq!(
        rt.state().aaa_choice.as_ref().unwrap().options[0].text,
        "Talk to Yozora"
    );
    assert!(rt.state().stats.translation_overrides_applied >= 2);

    // Resolve AAA choice option 0 -> unlocks keyword 22 (部員の絆) and halts!
    rt.resolve_aaa_choice(0).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Halted);
    assert_eq!(rt.state().haganai.unlocked_keywords.len(), 2);
    assert_eq!(
        rt.state().haganai.unlocked_keywords[1].display_name,
        "部員の絆"
    );

    // Verify FlowchartGraph extracts Haganai flowmap.dat + OP 1800 script bindings
    let flowchart = crate::flowchart::FlowchartGraph::extract_from_host(rt.host_mut());
    assert_eq!(flowchart.generation, EngineGeneration::Gen2_0c);
    assert_eq!(flowchart.nodes.len(), 2);
    assert_eq!(flowchart.edges.len(), 1);
    assert_eq!(flowchart.nodes[0].script_stem, "_0011ess0");
    assert_eq!(flowchart.nodes[1].script_stem, "_0021yoz0");
    assert_eq!(
        flowchart.nodes[1].kind,
        crate::flowchart::FlowchartNodeKind::Ending
    );

    // Verify GalleryCatalog parses negated-ID AlbumList.txt cleanly
    let gallery = rt.host_mut().build_gallery_catalog();
    assert_eq!(gallery.cg_groups.len(), 2);
    assert_eq!(gallery.cg_groups[0].event_image_ids, vec![0, 1]);
    assert_eq!(gallery.cg_groups[1].event_image_ids, vec![2]);
    assert_eq!(gallery.cg_groups[1].commentary_ids, vec![1]);

    // Verify restore_snapshot brings back pre-MapSelect state cleanly
    rt.restore_snapshot(loaded).unwrap();
    assert_eq!(rt.state().haganai.unlocked_keywords.len(), 1);
    assert!(rt.state().live2d_portraits.get(&0).unwrap().special_state());
    assert_eq!(rt.state().live2d_portraits.get(&0).unwrap().layer_flag(), 2);

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&ovr_dir);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn toradora_effect_and_bg_extra_layers_render_behind_portraits() {
    let unique = format!(
        "ogw_toradora_layer_order_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00186|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Distinct solid colors so final composite pixels identify layer order precisely.
    let solid_gim = |rgba: [u8; 4]| -> Vec<u8> {
        let mut g = build_synthetic_gim(16, 16);
        let n = 16 * 16 * 4;
        let start = g.len() - n;
        for px in g[start..].as_chunks_mut::<4>().0 {
            px.copy_from_slice(&rgba);
        }
        g
    };
    let bg_gim = solid_gim([10, 20, 200, 255]); // blue background
    let effect_gim = solid_gim([230, 30, 30, 255]); // red OP 214 lamp/effect overlay
    let portrait_gim = solid_gim([30, 220, 30, 255]); // green character portrait

    let pack_i32 =
        |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let bg_cmd = pack_i32(&[0, 0, 255, 0, 0, 100]);
    let effect_cmd = pack_i32(&[0, 0, 255, 0, 0, 100]);
    let mut chara_pos = Vec::new();
    chara_pos.extend_from_slice(&0u16.to_le_bytes());
    chara_pos.extend_from_slice(&240i16.to_le_bytes());
    chara_pos.extend_from_slice(&10i16.to_le_bytes());
    let mut chara_show = Vec::new();
    chara_show.extend_from_slice(&0u16.to_le_bytes());
    chara_show.extend_from_slice(&0u32.to_le_bytes());
    chara_show.extend_from_slice(&255u32.to_le_bytes());
    chara_show.extend_from_slice(&0u32.to_le_bytes());
    chara_show.extend_from_slice(&1u32.to_le_bytes());
    let mut msg = Vec::new();
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&(-1i16).to_le_bytes());
    msg.extend_from_slice(&utf16_prefixed("竜児「テスト」"));

    // 0 BG_SET, 1 EFFECT_IMG_SET, 2 CHARA_POS, 3 CHARA_SHOW, 4 MSG, 5 end
    let obj_bytes = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (204, &bg_cmd),
            (214, &effect_cmd),
            (501, &chara_pos),
            (500, &chara_show),
            (100, &msg),
            (705, &[0; 4]),
        ],
    );
    let vp_bytes = build_synthetic_gpda(&[("", b"1000,1111")]);

    let mut archive = vec![0u8; 65536];
    archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[8192..8192 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    archive[12288..12288 + bg_gim.len()].copy_from_slice(&bg_gim);
    archive[16384..16384 + effect_gim.len()].copy_from_slice(&effect_gim);
    archive[20480..20480 + portrait_gim.len()].copy_from_slice(&portrait_gim);
    std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.afs"), b"AFS\0").unwrap();

    let sm_text = format!(
        "resource.dat 0 65536 0 0 1 \r\n\
         \tact.dat 24576 4096 0 0 1 \r\n\
         \t\tMP_TAIGA03.fmdl 24576 4 0 0 1 \r\n\
         \timage_bg.dat 12288 4096 0 0 1 \r\n\
         \t\tBG00A.gim 12288 {} {} \r\n\
         \timage_event.dat 16384 4096 0 0 1 \r\n\
         \t\tBG017E.gim 16384 {} {} \r\n\
         \timage_charactor.dat 20480 4096 0 0 1 \r\n\
         \t\tTA_A1.gim 20480 {} {} \r\n\
         \tscript.dat 2048 96256 0 0 1 \r\n\
         \t\t_TEST.dat 2048 96256 0 0 2 \r\n\
         \t\t\t_TEST.dat 2048 96256 0 0 2 \r\n\
         \t\t\t\t_TEST.obj.gz 2048 {} {} \r\n\
         \t\t\t\t_TEST.dat.gz 8192 {} {} \r\n",
        bg_gim.len(),
        crc32_mpeg2(&bg_gim),
        effect_gim.len(),
        crc32_mpeg2(&effect_gim),
        portrait_gim.len(),
        crc32_mpeg2(&portrait_gim),
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes),
    );
    let text_gpda = build_synthetic_gpda(&[
        ("scriptlist.txt.gz", b"_TEST\r\n"),
        ("scriptname.txt.gz", b"_TEST.txt\r\n"),
    ]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&6u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&4u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat", sm_text.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen1_1);
    let mut rt = SceneRuntime::open(vfs, Some("_TEST")).unwrap();
    rt.update(0.1).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert!(rt.state().layers.contains_key(&LayerSlot::Background));
    assert!(rt.state().layers.contains_key(&LayerSlot::EffectOverlay));
    assert!(rt.state().portraits.contains_key(&0));

    let thumb = rt.capture_thumbnail_rgba();
    let pixel = |x: usize, y: usize| -> [u8; 4] {
        let i = (y * 160 + x) * 4;
        [thumb[i], thumb[i + 1], thumb[i + 2], thumb[i + 3]]
    };
    // Inside the portrait footprint (virtual x=240,y=18 -> thumbnail 80,6), the green
    // character must cover the red OP 214 overlay; before the fix this pixel was red.
    let covered = pixel(80, 6);
    assert!(
        covered[1] > 180 && covered[0] < 80 && covered[2] < 80,
        "expected portrait above EffectOverlay, got RGBA {covered:?}"
    );
    // Outside the portrait, the red overlay is visibly composited over the blue BG.
    let overlay = pixel(10, 10);
    assert!(
        overlay[0] > 180 && overlay[1] < 80 && overlay[2] < 80,
        "expected red EffectOverlay outside portrait, got RGBA {overlay:?}"
    );

    // Layer-order helpers: Gen 1.1 moves OP 214/215 behind portraits; Gen 2.x keeps
    // OP 214 as a foreground overlay.
    assert!(layer_renders_behind_portraits(
        EngineGeneration::Gen1_1,
        LayerSlot::EffectOverlay
    ));
    assert!(layer_renders_behind_portraits(
        EngineGeneration::Gen1_1,
        LayerSlot::Auxiliary(215)
    ));
    assert!(background_layer_slots(EngineGeneration::Gen1_1).contains(&LayerSlot::EffectOverlay));
    assert!(!foreground_layer_slots(EngineGeneration::Gen1_1).contains(&LayerSlot::EffectOverlay));
    assert!(!layer_renders_behind_portraits(
        EngineGeneration::Gen2_0,
        LayerSlot::EffectOverlay
    ));
    assert!(foreground_layer_slots(EngineGeneration::Gen2_0).contains(&LayerSlot::EffectOverlay));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn handles_gen22_gen20_and_gen11b_opcodes_without_unhandled_warnings() {
    // Test via direct SceneHost dispatch + VmHost callbacks using synthetic VFS stubs.
    let unique = format!(
        "ogw_m13_w2_opcodes_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let make_host = |subdir: &str, umd_id: &str, res_rel: &str, extra_files: &[(&str, &[u8])]| {
        let dir = root.join(subdir);
        std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            dir.join("UMD_DATA.BIN"),
            format!("{umd_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        let obj0 = build_synthetic_obj("2013/01/01", &[(705, &[0; 4])]);
        let obj1 = build_synthetic_obj("2013/01/01", &[(705, &[0; 4])]);
        let empty_vp = build_synthetic_gpda(&[]);
        let sprite_gpda = build_synthetic_gpda(&[("", b"0,0,280,512,\r\n")]);
        let mut archive = vec![0u8; 32768];
        archive[2048..2048 + obj0.len()].copy_from_slice(&obj0);
        archive[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
        archive[10240..10240 + obj1.len()].copy_from_slice(&obj1);
        archive[14336..14336 + empty_vp.len()].copy_from_slice(&empty_vp);
        archive[18432..18432 + sprite_gpda.len()].copy_from_slice(&sprite_gpda);
        let res_path = dir.join(res_rel);
        if let Some(parent) = res_path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        std::fs::write(&res_path, &archive).unwrap();

        let sm = format!(
            "resource.dat 0 32768 0 0 1 \r\n\
             \tactpedia.dat 0 0 0 0 1 \r\n\
             \timage_charactor.dat 18432 4096 0 0 1 \r\n\
             \t\tAN_A1.gim 18432 {} 0 \r\n\
             \tscript.dat 2048 16384 0 0 1 \r\n\
             \t\tS0.dat 2048 8192 0 0 2 \r\n\
             \t\t\tS0.dat 2048 8192 0 0 2 \r\n\
             \t\t\t\tS0.obj.gz 2048 {} 0 \r\n\
             \t\t\t\tS0.dat.gz 6144 {} 0 \r\n\
             \t\tS1.dat 10240 8192 0 0 2 \r\n\
             \t\t\tS1.dat 10240 8192 0 0 2 \r\n\
             \t\t\t\tS1.obj.gz 10240 {} 0 \r\n\
             \t\t\t\tS1.dat.gz 14336 {} 0 \r\n",
            sprite_gpda.len(),
            obj0.len(),
            empty_vp.len(),
            obj1.len(),
            empty_vp.len()
        );
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt.gz", b"S0.txt\r\nS1.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&2u32.to_le_bytes());
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&1u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let z3 = 0u32.to_le_bytes().to_vec();
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap.dat", sm.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(dir.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
        for (rel, bytes) in extra_files {
            let p = dir.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(p, bytes).unwrap();
        }
        let vfs = MountedVfs::open(&dir).unwrap();
        SceneRuntime::open(vfs, Some("S0")).unwrap()
    };

    // 1. Gen 2.2 (Henneko): OP 900, OP 1007, OP 1008, channel 1 -> se.awb
    let mut env22 = Vec::new();
    env22.extend_from_slice(&1u16.to_le_bytes());
    env22.extend_from_slice(&[1u8, 0u8]);
    for s in ["ULJM06305", "Henneko", "Save", "Detail"] {
        env22.extend_from_slice(&utf16_prefixed(s));
    }
    env22.extend_from_slice(&5u32.to_le_bytes());
    for s in [
        "ULJM06305",
        "ULJM06305",
        "ULJM06305",
        "Henneko",
        "Save",
        "Detail",
    ] {
        env22.extend_from_slice(&utf16_prefixed(s));
    }
    env22.extend_from_slice(&7u32.to_le_bytes());
    let mut rt22 = make_host(
        "gen22",
        "ULJM-06305",
        "PSP_GAME/INSDIR/RES.DAT",
        &[
            ("PSP_GAME/USRDIR/envpsp.dat", &env22),
            ("PSP_GAME/USRDIR/Font.gf", b"FONT"),
            ("PSP_GAME/USRDIR/se.awb", b"AFS2"),
            ("PSP_GAME/USRDIR/bgm.awb", b"AFS2"),
            ("PSP_GAME/USRDIR/music.awb", b"AFS2"),
        ],
    );
    assert_eq!(rt22.host.generation, EngineGeneration::Gen2_2);
    assert_eq!(
        rt22.host.assets.bgm_bank_path(1),
        Some("PSP_GAME/USRDIR/se.awb")
    );
    assert_eq!(
        rt22.host.assets.bgm_bank_path(0),
        Some("PSP_GAME/USRDIR/bgm.awb")
    );
    assert!(rt22
        .host
        .dispatch_game_command(900, "FLOW_LINK", &ObjOperands::FixedI32(vec![1, 2])));
    assert!(rt22
        .host
        .state
        .visited_flowchart_nodes
        .contains("HENNEKO_FLOW_1_2"));
    assert!(rt22.host.dispatch_game_command(
        1007,
        "LIVE2D_INTERACTIVE",
        &ObjOperands::FixedI32(vec![1, 1, 2, 0, 0, 0])
    ));
    assert!(rt22.host.state.henneko.live2d_interactive_active);
    assert!(rt22.host.dispatch_game_command(
        1007,
        "LIVE2D_INTERACTIVE",
        &ObjOperands::FixedI32(vec![0, -1, -1, -1, -1, 0])
    ));
    assert!(!rt22.host.state.henneko.live2d_interactive_active);
    assert!(rt22.host.dispatch_game_command(
        1008,
        "LIVE2D_BRANCH",
        &ObjOperands::FixedI32(vec![2, 49, 68, 0, 0, 0])
    ));
    assert!(rt22.host.state.henneko.live2d_interactive_active);
    assert!(rt22.host.dispatch_game_command(
        516,
        "CHARA_MODE_516",
        &ObjOperands::FixedI16(vec![1, 0, 1, 0, 2, 0])
    ));
    assert_eq!(
        rt22.host.state.henneko.active_accessories,
        vec!["slot1_acc2".to_string()]
    );
    assert!(rt22.host.dispatch_game_command(
        516,
        "CHARA_MODE_516",
        &ObjOperands::FixedI16(vec![1, 0, 0, 0, 2, 0])
    ));
    assert!(rt22.host.state.henneko.active_accessories.is_empty());
    assert!(rt22.host.dispatch_game_command(
        1010,
        "AAA_RESULT_SCORE",
        &ObjOperands::FixedI32(vec![10, 0])
    ));
    assert!(rt22
        .host
        .state
        .visited_flowchart_nodes
        .contains("HENNEKO_CHECKPOINT_10"));

    // 2. Gen 2.0 (Oreimo): OP 1002, OP 1000, OP 1003 (distinct from Gen 2.2 OP 1003 map select)
    let mut rt20 = make_host(
        "gen20",
        "ULJS-00358",
        "PSP_GAME/INSDIR/RES.DAT",
        &[("PSP_GAME/USRDIR/bgm.awb", b"CPK ")],
    );
    assert!(rt20.host.dispatch_game_command(
        1002,
        "SYS_SAVE_ALLOW",
        &ObjOperands::FixedI32(vec![0, 1, 0, 0, 0, 0])
    ));
    assert_eq!(rt20.host.state.sys_save_flags, [0, 1, 0]);
    assert!(rt20.host.dispatch_game_command(
        1000,
        "SYS_TRANSITION",
        &ObjOperands::MixedWords {
            words: vec![66, 116, 512, 108, 4.0f32.to_bits()],
        }
    ));
    assert!((rt20.host.state.sys_transition_speed - 4.0).abs() < 1e-5);
    assert!(rt20.host.dispatch_game_command(
        1003,
        "SYS_MODE",
        &ObjOperands::MixedWords {
            words: vec![8.0f32.to_bits()],
        }
    ));
    assert!((rt20.host.state.sys_transition_speed - 8.0).abs() < 1e-5);

    // 3. Gen 1.1b (Ookami Kakushi): OP 222, OP 224, OP 708
    let mut rt11b = make_host(
        "gen11b",
        "ULJM-05413",
        "PSP_GAME/USRDIR/resource.dat",
        &[
            ("PSP_GAME/USRDIR/bgm.afs", b"AFS\0"),
            ("PSP_GAME/USRDIR/1flist.dir", b"bgm.afs\r\n"),
        ],
    );
    assert_eq!(rt11b.host.generation, EngineGeneration::Gen1_1b);
    assert!(rt11b.host.on_layer_group(true, 26));
    assert!(rt11b.host.on_layer_group(true, 58));
    assert_eq!(rt11b.host.state.ookami.layer_group_stack, vec![26, 58]);
    assert!(rt11b.host.on_layer_group(false, 26));
    assert_eq!(rt11b.host.state.ookami.layer_group_stack, vec![58]);
    assert!(rt11b.host.dispatch_game_command(
        708,
        "ALT_SCENE_MARK",
        &ObjOperands::FixedI32(vec![0, 0])
    ));
    assert!(rt11b.host.state.ookami.alt_scene);
    rt11b.host.on_ir_step(0, 0, &IrOp::ScriptHeader { tag: 1 });
    assert!(!rt11b.host.state.ookami.alt_scene);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn voicepack_ordinals_deduplicate_repeated_voice_ids() {
    let root = std::env::temp_dir().join(format!(
        "ogw_vp_dedup_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let usr_dir = root.join("PSP_GAME/USRDIR");
    let ins_dir = root.join("PSP_GAME/INSDIR");
    std::fs::create_dir_all(&usr_dir).unwrap();
    std::fs::create_dir_all(&ins_dir).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50569|0000000000000000|0001|G             |",
    )
    .unwrap();

    let make_dlg = |voice_id: i16, txt: &str| -> Vec<u8> {
        let mut p = Vec::new();
        p.push(0); // Gen 2.1 leading byte? Wait: Gen 2.1 OP 100 uses standard layout when wait flag absent; use Gen 2.0 ULJS-00358 layout.
        p.extend_from_slice(&voice_id.to_le_bytes());
        p.extend_from_slice(&(-1i16).to_le_bytes());
        let units: Vec<u16> = txt.encode_utf16().collect();
        p.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            p.extend_from_slice(&u.to_le_bytes());
        }
        p
    };
    let pack_obj = |insns: &[(u16, Vec<u8>)]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x30u32.to_le_bytes());
        let mut ts = [0u16; 20];
        for (i, u) in "2012/01/01".encode_utf16().enumerate() {
            ts[i] = u;
        }
        for u in ts {
            out.extend_from_slice(&u.to_le_bytes());
        }
        for (op, pay) in insns {
            let raw = 6 + pay.len();
            let rsz = raw.div_ceil(16) * 16;
            out.extend_from_slice(&(rsz as u32).to_le_bytes());
            out.extend_from_slice(&op.to_le_bytes());
            out.extend_from_slice(pay);
            out.resize(out.len() + (rsz - raw), 0);
        }
        out
    };
    let obj = pack_obj(&[
        (100, make_dlg(42, "A")),
        (100, make_dlg(99, "B")),
        (100, make_dlg(42, "A-again")),
        (705, vec![0; 4]),
    ]);
    let vp = build_synthetic_gpda(&[
        ("V_42.wav.vol", b"500,111100"),
        ("V_99.wav.vol", b"600,001111"),
    ]);
    let mut res = vec![0u8; 16384];
    res[2048..2048 + obj.len()].copy_from_slice(&obj);
    res[6144..6144 + vp.len()].copy_from_slice(&vp);
    std::fs::write(ins_dir.join("RES.DAT"), &res).unwrap();

    let sm = format!(
        "resource.dat 0 16384 0 0 1 \r\n\
         \tscript.dat 2048 8192 0 0 1 \r\n\
         \t\t_TEST.dat 2048 8192 0 0 2 \r\n\
         \t\t\t_TEST.dat 2048 8192 0 0 2 \r\n\
         \t\t\t\t_TEST.obj.gz 2048 {} 0 \r\n\
         \t\t\t\t001voicepack.gz 6144 {} 0 \r\n",
        obj.len(),
        vp.len()
    );
    let text_gpda = build_synthetic_gpda(&[("scriptname.txt.gz", b"_TEST.txt\r\n")]);
    let z1 = [1u32, 1]
        .into_iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let z2 = 0u32.to_le_bytes().to_vec();
    let z3 = 0u32.to_le_bytes().to_vec();
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first = build_synthetic_gpda(&[
        ("seekmap.dat", sm.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(usr_dir.join("first.dat"), &first).unwrap();
    std::fs::write(usr_dir.join("bgm.awb"), build_synthetic_afs2(&[], 32)).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut host = SceneHost::open(vfs).unwrap();
    let ir = host.load_script(0).unwrap();
    assert_eq!(ir.instructions.len(), 4);
    assert_eq!(
        host.lookup_voicepack_entry(0, 0).and_then(|e| e.name),
        Some("V_42.wav.vol".into())
    );
    assert_eq!(
        host.lookup_voicepack_entry(0, 1).and_then(|e| e.name),
        Some("V_99.wav.vol".into())
    );
    assert_eq!(
        host.lookup_voicepack_entry(0, 2).and_then(|e| e.name),
        Some("V_42.wav.vol".into())
    );

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn gen11_bgm_ch1_routes_to_se_and_op1001_sets_l125_and_gen21_op1900_and_gen10_ops() {
    let root = std::env::temp_dir().join(format!(
        "ogw_tail_ops_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    ));
    let make_rt = |sub: &str, umd_id: &str, res_path: &str, files: &[(&str, &[u8])]| {
        let dir = root.join(sub);
        std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            dir.join("UMD_DATA.BIN"),
            format!("{umd_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        if let Some(parent) = dir.join(res_path).parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        for (rel, bytes) in files {
            let p = dir.join(rel);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent).unwrap();
            }
            std::fs::write(p, bytes).unwrap();
        }
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt.gz", b"TEST.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&1u32.to_le_bytes());
        let script_gpda = build_synthetic_gpda(&[
            ("zz1.tmp", &z1),
            ("zz2.tmp", &0u32.to_le_bytes()),
            ("zz3.tmp", &0u32.to_le_bytes()),
        ]);
        let obj = {
            let mut out = Vec::new();
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&0x30u32.to_le_bytes());
            out.resize(0x30, 0);
            out.extend_from_slice(&16u32.to_le_bytes());
            out.extend_from_slice(&705u16.to_le_bytes());
            out.resize(0x40, 0);
            out
        };
        let mut res = vec![0u8; 4096];
        res[2048..2048 + obj.len()].copy_from_slice(&obj);
        std::fs::write(dir.join(res_path), &res).unwrap();
        let sm = format!(
            "resource.dat 0 4096 0 0 1 \r\n\
             \tact.dat 2048 2048 0 0 1 \r\n\
             \t\tMP_TEST.fmdl 2048 4 0 0 1 \r\n\
             \tscript.dat 2048 2048 0 0 1 \r\n\
             \t\tTEST.dat 2048 2048 0 0 1 \r\n\
             \t\t\tTEST.dat 2048 2048 0 0 1 \r\n\
             \t\t\t\tTEST.obj.gz 2048 {} 0 \r\n",
            obj.len()
        );
        let first = build_synthetic_gpda(&[
            ("seekmap.dat", sm.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(dir.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();
        let vfs = MountedVfs::open(&dir).unwrap();
        SceneRuntime::open(vfs, Some("TEST")).unwrap()
    };

    // Gen 1.1 (Toradora): BGM ch=1 routes to AudioCue::PlaySe; OP 1001 queues L[125] = -3.
    let mut rt11 = make_rt(
        "gen11",
        "ULJS-00186",
        "PSP_GAME/USRDIR/resource.dat",
        &[
            ("PSP_GAME/USRDIR/bgm.afs", b"AFS\0"),
            ("PSP_GAME/USRDIR/bgm2.afs", b"AFS\0"),
            ("PSP_GAME/USRDIR/se.afs", b"AFS\0"),
            ("PSP_GAME/USRDIR/voice.afs", b"AFS\0"),
        ],
    );
    assert_eq!(rt11.host.generation, EngineGeneration::Gen1_1);
    rt11.host.verify_audio_headers = false;
    rt11.host.state.audio_cues.clear();
    rt11.host.on_play_bgm(1, 153, 100);
    assert!(matches!(
        rt11.host.state.audio_cues.as_slice(),
        [AudioCue::PlaySe { se_id: 153, .. }]
    ));
    assert!(rt11.host.dispatch_game_command(
        1001,
        "SYS_CLOCK_END",
        &ObjOperands::FixedI32(vec![0, 0])
    ));
    assert!(rt11.host.take_pending_gen11_clock_end());
    assert_eq!(rt11.host.next_gen11_clock_result(0, 0), -1);

    // Gen 2.1 (Oreimo Tsuzuku): OP 1900 queues dst_local_var = 0.
    let mut rt21 = make_rt(
        "gen21",
        "NPJH-50569",
        "PSP_GAME/INSDIR/RES.DAT",
        &[("PSP_GAME/USRDIR/bgm.awb", b"AFS2")],
    );
    rt21.host.generation = EngineGeneration::Gen2_1;
    assert!(rt21.host.dispatch_game_command(
        1900,
        "OREIMO2_EXT",
        &ObjOperands::FixedI32(vec![1, 14])
    ));
    assert_eq!(rt21.host.take_pending_local_writes(), vec![(14, 0)]);

    // Gen 1.0 (Haruhi no Yakusoku): OP 82, 83, 111, 113, 114, 116, 127 all handled cleanly.
    rt11.host.generation = EngineGeneration::Gen1_0;
    for (op, operands) in [
        (
            82u16,
            ObjOperands::NamedStringArgs {
                tag: String::new(),
                args: vec![0, -16, 32, 4],
            },
        ),
        (
            83,
            ObjOperands::NamedStringArgs {
                tag: String::new(),
                args: vec![0, 0, 60, 0],
            },
        ),
        (111, ObjOperands::FixedI32(vec![0, 3])),
        (113, ObjOperands::FixedI32(vec![])),
        (114, ObjOperands::FixedI32(vec![0])),
        (116, ObjOperands::FixedI32(vec![0])),
        (127, ObjOperands::FixedI32(vec![])),
    ] {
        assert!(
            rt11.host.handle_gen10_game_command(op, &operands),
            "expected Gen 1.0 OP {op} to be handled"
        );
    }

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn silence_only_dialogue_detector_distinguishes_ellipsis_from_speech() {
    assert!(is_silence_only_dialogue(&DialogueLine::parse("「……」")));
    assert!(is_silence_only_dialogue(&DialogueLine::parse("「…………」")));
    assert!(is_silence_only_dialogue(&DialogueLine::parse("……！？")));
    assert!(!is_silence_only_dialogue(&DialogueLine::parse(
        "「えっ……」"
    )));
    assert!(!is_silence_only_dialogue(&DialogueLine::parse("Hello...")));
    assert!(!is_silence_only_dialogue(&DialogueLine::parse("   ")));
}

#[test]
fn drives_toradora_town_map_hub_trigger_save_return_preview_and_exit() {
    let unique = format!(
        "ogw_toradora_town_map_hub_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let save_dir = std::env::temp_dir().join(format!("{unique}_saves"));
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00186|0000000000000000|0001|G             |",
    )
    .unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.afs"), b"AFS\0").unwrap();

    let pack_i32 =
        |vals: &[i32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };
    let pack_u32 =
        |vals: &[u32]| -> Vec<u8> { vals.iter().flat_map(|v| v.to_le_bytes()).collect() };

    let op202_black = pack_i32(&[0, 255, 255, 0, 0]);
    let op1_guard_l255_eq_1 = pack_u32(&[1, 0, 255, 0, 2, 1]);
    let op702_to_4 = pack_u32(&[4]);
    let op702_to_6 = pack_u32(&[6]);
    let op1101_disable_entry = utf16_prefixed("遷移時発生");
    let mut op1102_spawn = utf16_prefixed("住宅街1");
    op1102_spawn.extend_from_slice(&375i32.to_le_bytes());
    op1102_spawn.extend_from_slice(&101i32.to_le_bytes());
    let op1100_commit = pack_i32(&[0]);

    let hub_obj = build_synthetic_obj(
        "2009/03/23 00:00:00",
        &[
            (202, &op202_black),           // 0
            (1, &op1_guard_l255_eq_1),     // 1
            (702, &op702_to_4),            // 2
            (702, &op702_to_6),            // 3
            (1101, &op1101_disable_entry), // 4
            (1102, &op1102_spawn),         // 5
            (1100, &op1100_commit),        // 6 -> enters town-map hub!
            (705, &[0; 4]),                // 7 (must NOT be executed when hub yields)
        ],
    );

    let set_l255_1 = pack_u32(&[0, 255, 0, 1]);
    let jmp_hub = pack_u32(&[0]);
    let koh_obj = build_synthetic_obj("2009/03/23 00:00:00", &[(0, &set_l255_1), (703, &jmp_hub)]);

    let mut ktm_msg = Vec::new();
    ktm_msg.extend_from_slice(&(-1i16).to_le_bytes());
    ktm_msg.extend_from_slice(&(-1i16).to_le_bytes());
    ktm_msg.extend_from_slice(&utf16_prefixed("北村ルート"));
    let ktm_obj = build_synthetic_obj("2009/03/23 00:00:00", &[(100, &ktm_msg), (705, &[0; 4])]);
    let vp_bytes = build_synthetic_gpda(&[]);

    let csv_text = "\
ON,ZONE,住宅街1,GEO30G,\"ZONE30_AB,ZONE30_AF\",\"ZONE0,ZONE0\",\"ZONE0,ZONE0\",\"100,100\",\"0,0\",,,,,\r\n\
ON,ZONE,住宅街2,GEO40G,\"ZONE40_AB,ZONE0\",\"ZONE0,ZONE0\",\"ZONE0,ZONE0\",\"200,100\",\"0,0\",,,,,\r\n\
ON,EVENT,遷移時発生,\"住宅街1,300,22,480\",1,1,0,,,,,,\r\n\
ON,EFFECT,SCENE,トリガー,,,,,,,,,\r\n\
ON,EVENT,春田,\"住宅街1,180,140,48\",0,1,0,,,,,,\r\n\
ON,EFFECT,EXIT,\"0011ktm0,0,0,0\",,,,,,,,,\r\n\
ON,EVENT,能登,\"住宅街1,180,140,48\",0,1,0,,,,,,\r\n\
ON,EVENT,北村,\"住宅街2,240,120,48\",0,1,0,,,,,,\r\n\
ON,EFFECT,EXIT,\"0011ktm0,0,0,0\",,,,,,,,,\r\n\
ON,EVENT,学校へ,\"住宅街1,80,80,48\",0,1,1,,,,,,\r\n\
ON,EFFECT,JUMP,\"住宅街2,100,100,0\",,,,,,,,,\r\n\
ON,SCENE,トリガー,住宅街1,\"竜児,0011koh0_R\",\"大河,0011koh0_T\",,,,,,,\r\n\
ON,EFFECT,EXIT,\"0011koh0,0,0,0\",,,,,,,,,\r\n\
ON,INIT,0,\"竜児,住宅街1,300,22,0\",\"大河\",,,,,,,,\r\n";
    let (csv_sjis, _, _) = encoding_rs::SHIFT_JIS.encode(csv_text);

    let map30_ab = build_synthetic_gim(16, 16);
    let map30_af = build_synthetic_gim(16, 16);
    let map40_ab = build_synthetic_gim(16, 16);

    let mut archive = vec![0u8; 65536];
    let mut cursor = 2048usize;
    let mut put = |bytes: &[u8]| -> (usize, usize, u32) {
        let off = cursor;
        archive[off..off + bytes.len()].copy_from_slice(bytes);
        cursor = (off + bytes.len() + 2047) & !2047;
        (off, bytes.len(), crc32_mpeg2(bytes))
    };
    let (o_hub, l_hub, c_hub) = put(&hub_obj);
    let (o_koh, l_koh, c_koh) = put(&koh_obj);
    let (o_ktm, l_ktm, c_ktm) = put(&ktm_obj);
    let (o_vp, l_vp, c_vp) = put(&vp_bytes);
    let (o_csv, l_csv, c_csv) = put(csv_sjis.as_ref());
    let (o_30b, l_30b, c_30b) = put(&map30_ab);
    let (o_30f, l_30f, c_30f) = put(&map30_af);
    let (o_40b, l_40b, c_40b) = put(&map40_ab);
    std::fs::write(root.join("PSP_GAME/USRDIR/resource.dat"), &archive).unwrap();

    let sm_text = format!(
        "resource.dat 0 65536 0 0 2 \r\n\
         \tact.dat 2048 4096 0 0 1 \r\n\
         \t\tMP_TAIGA03.fmdl 2048 4 0 0 1 \r\n\
         \tscript.dat 2048 63488 0 0 3 \r\n\
         \t\t_0011AAA0.dat 2048 32768 0 0 1 \r\n\
         \t\t\t_0011AAA0.dat 2048 32768 0 0 6 \r\n\
         \t\t\t\t_0011AAA0.obj.gz {o_hub} {l_hub} {c_hub} \r\n\
         \t\t\t\t_0011AAA0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
         \t\t\t\t_0011AAA0.csv {o_csv} {l_csv} {c_csv} \r\n\
         \t\t\t\tmap30_ab.gim {o_30b} {l_30b} {c_30b} \r\n\
         \t\t\t\tmap30_af.gim {o_30f} {l_30f} {c_30f} \r\n\
         \t\t\t\tmap40_ab.gim {o_40b} {l_40b} {c_40b} \r\n\
         \t\t_0011KOH0.dat 34816 8192 0 0 1 \r\n\
         \t\t\t_0011KOH0.dat 34816 8192 0 0 2 \r\n\
         \t\t\t\t_0011KOH0.obj.gz {o_koh} {l_koh} {c_koh} \r\n\
         \t\t\t\t_0011KOH0.dat.gz {o_vp} {l_vp} {c_vp} \r\n\
         \t\t_0011KTM0.dat 43008 8192 0 0 1 \r\n\
         \t\t\t_0011KTM0.dat 43008 8192 0 0 2 \r\n\
         \t\t\t\t_0011KTM0.obj.gz {o_ktm} {l_ktm} {c_ktm} \r\n\
         \t\t\t\t_0011KTM0.dat.gz {o_vp} {l_vp} {c_vp} \r\n"
    );
    let text_gpda = build_synthetic_gpda(&[
        (
            "scriptlist.txt.gz",
            b"_0011AAA0\r\n_0011KOH0\r\n_0011KTM0\r\n",
        ),
        (
            "scriptname.txt.gz",
            b"_0011AAA0.txt\r\n_0011KOH0.txt\r\n_0011KTM0.txt\r\n",
        ),
    ]);
    let z1: Vec<u8> = [3u32, 8, 2, 2]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect();
    let script_gpda = build_synthetic_gpda(&[
        ("zz1.tmp", &z1),
        ("zz2.tmp", &0u32.to_le_bytes()),
        ("zz3.tmp", &0u32.to_le_bytes()),
    ]);
    let first_dat = build_synthetic_gpda(&[
        ("seekmap.dat", sm_text.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen1_1);
    let mut rt = SceneRuntime::open(vfs, Some("_0011AAA0")).unwrap();
    rt.update(0.05).unwrap();

    // 1. Entry after black SCREEN_FADE clears fade, mounts map30_ab + map30_af, enters TriggerScene (NOT halted).
    assert_eq!(*rt.block(), RuntimeBlock::MapSelect);
    assert_eq!(rt.vm().state().pc, 7);
    assert_eq!(rt.state().screen_overlay.alpha, 0.0);
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::Background)
            .and_then(|l| l.asset_path.as_deref()),
        Some("script_local/_0011aaa0/map30_ab")
    );
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::CutIn)
            .and_then(|l| l.asset_path.as_deref()),
        Some("script_local/_0011aaa0/map30_af")
    );
    let ms = rt.state().map_select.as_ref().unwrap();
    let hub = ms.toradora_hub.as_ref().unwrap();
    assert_eq!(hub.trigger_scene_title.as_deref(), Some("遷移時発生"));
    assert_eq!(hub.trigger_scene_actors, "竜児・大河");
    assert_eq!(rt.state().location_name.as_deref(), Some("住宅街1"));

    // 2. SaveSnapshot JSON round-trip + restore_snapshot inside the hub preserves TriggerScene and layers.
    let mgr = SaveManager::new(&save_dir);
    let snap = rt.save_snapshot();
    assert!(snap.toradora_map_state.is_some());
    mgr.save_slot(0, &snap).unwrap();
    let reloaded = mgr.load_slot(0).unwrap();
    assert_eq!(reloaded, snap);
    rt.restore_snapshot(reloaded).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::MapSelect);
    assert_eq!(rt.state().screen_overlay.alpha, 0.0);
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::Background)
            .and_then(|l| l.asset_path.as_deref()),
        Some("script_local/_0011aaa0/map30_ab")
    );
    assert_eq!(
        rt.state()
            .map_select
            .as_ref()
            .and_then(|m| m.toradora_hub.as_ref())
            .and_then(|h| h.trigger_scene_title.as_deref()),
        Some("遷移時発生")
    );

    // 3. Completing entry scene -> _0011KOH0 sets L[255]=1 -> JMP_SCRIPT _0011AAA0 ->
    //    OP 1101 suppresses 遷移時発生, OP 1102 overrides spawn -> Exploration mode with folded companion.
    rt.advance().unwrap();
    assert_eq!(rt.vm().get_var(ogw_script::VarScope::Local, 255), 1);
    assert_eq!(*rt.block(), RuntimeBlock::MapSelect);
    let ms = rt.state().map_select.as_ref().unwrap();
    let hub = ms.toradora_hub.as_ref().unwrap();
    assert!(hub.trigger_scene_title.is_none());
    assert_eq!(ms.places.len(), 3);
    assert_eq!(ms.places[0].place_name, "春田・能登");
    assert_eq!(ms.places[1].place_name, "北村");
    assert_eq!(ms.places[1].map_name, "住宅街2");
    assert_eq!(ms.places[2].place_name, "学校へ");
    assert!(ms.places[2].is_jump);

    // 4. Moving selection to 北村 in 住宅街2 swaps Background to map40_ab and removes CutIn (ZONE0).
    rt.move_choice_selection(1);
    assert_eq!(rt.state().map_select.as_ref().map(|m| m.selected), Some(1));
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::Background)
            .and_then(|l| l.asset_path.as_deref()),
        Some("script_local/_0011aaa0/map40_ab")
    );
    assert!(!rt.state().layers.contains_key(&LayerSlot::CutIn));
    assert_eq!(rt.state().location_name.as_deref(), Some("住宅街2"));

    // 5. Selecting 北村 exits cleanly to _0011KTM0.
    rt.select_map_place(1).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(
        rt.state().dialogue.as_ref().unwrap().line.plain_text(),
        "北村ルート"
    );
    assert!(rt.state().toradora_map.is_none());
    assert!(rt.state().map_select.is_none());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&save_dir);
}

#[test]
fn gen10_start_script_id_resets_state_seeds_caller_bg_and_handles_chara_hide_and_mp_char() {
    use crate::scene::host_games::{
        active_bg_before_index, infer_yakusoku_mp_char_strict, script_needs_inherited_bg,
    };
    use ogw_script::{IrInstruction, ObjV1Script};

    assert_eq!(infer_yakusoku_mp_char_strict("s_har0403"), Some("haruhi"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_0014mik0"), Some("mikuru"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_b166nag0"), Some("nagato"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_yuk0101"), Some("nagato"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_0014koi0"), Some("koizumi"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_0034tur0"), Some("turuya"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_tsu0101"), Some("turuya"));
    assert_eq!(
        infer_yakusoku_mp_char_strict("s_0026shm0"),
        Some("shamisen")
    );
    assert_eq!(infer_yakusoku_mp_char_strict("s_sha0101"), Some("shamisen"));
    assert_eq!(infer_yakusoku_mp_char_strict("s_0000ess0"), None);

    let unique = format!(
        "ogw_gen10_fixes_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    let usr = root.join("PSP_GAME/USRDIR");
    std::fs::create_dir_all(usr.join("data/script")).unwrap();
    std::fs::create_dir_all(usr.join("data/bg")).unwrap();
    std::fs::create_dir_all(usr.join("data/mp")).unwrap();
    std::fs::create_dir_all(usr.join("data/mp_haruhi/haruhi0101")).unwrap();
    std::fs::create_dir_all(usr.join("data/mp_nagato/nagato0101")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00124|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Padded 512x512 top-aligned BG GIM (top 320 rows opaque, bottom 192 rows alpha=0).
    let mut padded_gim = build_synthetic_gim(512, 512);
    let pix_off = padded_gim.len() - 512 * 512 * 4;
    padded_gim[pix_off + 320 * 512 * 4..].fill(0);
    // Write small valid GIMs for bg008_1, bg020_1, bg027_1; test padded crop on bg020_1.
    let small_gim = build_synthetic_gim(16, 16);
    std::fs::write(usr.join("data/bg/bg008_1.gim"), &small_gim).unwrap();
    std::fs::write(usr.join("data/bg/bg020_1.gim"), &padded_gim).unwrap();
    std::fs::write(usr.join("data/bg/bg027_1.gim"), &small_gim).unwrap();

    // Two MotionPortrait v1 rigs (Haruhi + Nagato).
    let mpb = ogw_motionportrait::build_synthetic_itom();
    let tga = ogw_gfx::build_synthetic_grayscale_tga(16, 16, &vec![128u8; 256]);
    for (ch, var) in [("haruhi", "haruhi0101"), ("nagato", "nagato0101")] {
        let dir = usr.join(format!("data/mp_{ch}/{var}"));
        std::fs::write(dir.join(format!("{var}.mpb")), &mpb).unwrap();
        std::fs::write(dir.join("facez.tga"), &tga).unwrap();
        std::fs::write(dir.join("hairz.tga"), &tga).unwrap();
        std::fs::write(dir.join("face.gim"), &small_gim).unwrap();
        std::fs::write(dir.join("hair.gim"), &small_gim).unwrap();
    }

    let push_len_str = |buf: &mut Vec<u8>, s: &[u8]| {
        buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
        buf.extend_from_slice(s);
    };

    // BTD `0000ess0.btd` pointing to `s_har0403.dat`.
    let mut btd = vec![0u8; 12 + 244 + 12];
    btd[0..4].copy_from_slice(b"BTD\0");
    btd[4..8].copy_from_slice(&1u32.to_le_bytes());
    let goff = 12;
    btd[goff..goff + 5].copy_from_slice(b"Topic");
    btd[goff + 54..goff + 67].copy_from_slice(b"s_har0403.dat");
    btd[goff + 212..goff + 215].copy_from_slice(b"Cat");
    std::fs::write(usr.join("data/mp/0000ess0.btd"), &btd).unwrap();

    // `s_0000ess0.dat`: BG_SHOW "bg008_1.gim", SOS_TALK id=0 (MUST launch `0000ess0.btd`!).
    let mut s_ess0 = Vec::new();
    s_ess0.extend_from_slice(&[0x36, 0x02]);
    push_len_str(&mut s_ess0, b"bg008_1.gim");
    s_ess0.extend_from_slice(&[0u8; 5]);
    s_ess0.extend_from_slice(&[0x20, 0x00, 0x00]); // id=0 -> `0000ess0.btd`
    s_ess0.push(0x00);
    std::fs::write(
        usr.join("data/script/s_0000ess0.dat"),
        build_synthetic_obj_v1_blob(&s_ess0),
    )
    .unwrap();

    // `s_har0403.dat`: MP_EXPR (no BG_SHOW!) -> dialogue -> RETURN_SOS -> END.
    let mut s_har = Vec::new();
    s_har.extend_from_slice(&[0x66, 0x00, 0x00, 0x00, 0x00]);
    s_har.push(0x01);
    push_len_str(&mut s_har, &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]);
    s_har.push(0x17);
    s_har.push(0x00);
    std::fs::write(
        usr.join("data/script/s_har0403.dat"),
        build_synthetic_obj_v1_blob(&s_har),
    )
    .unwrap();

    // `s_0042har0.dat`: BG_SHOW bg020_1.gim -> CHOICE:
    //   opt0 -> BG_HIDE bg020_1.gim -> END_SCENE (dead branch!)
    //   opt1 -> JMP_SCRIPT s_0042har3.dat (reachable with bg020_1.gim still active!)
    let mut s_h0 = Vec::new();
    s_h0.extend_from_slice(&[0x36, 0x02]);
    push_len_str(&mut s_h0, b"bg020_1.gim");
    s_h0.extend_from_slice(&[0u8; 5]);
    s_h0.push(0x1c); // CHOICE_BEGIN
                     // opt0: 3 bytes flags + len-str + rel i16 jump past choice block (into dead branch right after 0x1d)
    s_h0.extend_from_slice(&[0x11, 0, 0, 0]);
    push_len_str(&mut s_h0, b"A");
    // opt1 size = 1 + 3 + 2 + 1 + 2 = 9, CHOICE_END = 2 -> rel = 9 + 2 = 11
    s_h0.extend_from_slice(&11i16.to_le_bytes());
    s_h0.extend_from_slice(&[0x11, 0, 0, 0]);
    push_len_str(&mut s_h0, b"B");
    // Jump over CHOICE_END (2) + opt0 dead branch (`0x37 0x02 <len=11> "bg020_1.gim" 0x16` = 16 bytes)
    s_h0.extend_from_slice(&18i16.to_le_bytes());
    s_h0.extend_from_slice(&[0x1d, 0x01]); // CHOICE_END
                                           // dead opt0 branch:
    s_h0.extend_from_slice(&[0x37, 0x02]);
    push_len_str(&mut s_h0, b"bg020_1.gim");
    s_h0.push(0x16); // END_SCENE
                     // opt1 branch:
    s_h0.push(0x18);
    push_len_str(&mut s_h0, b"s_0042har3.dat");
    s_h0.push(0x00);
    std::fs::write(
        usr.join("data/script/s_0042har0.dat"),
        build_synthetic_obj_v1_blob(&s_h0),
    )
    .unwrap();

    // `s_0042har3.dat`: CHARA_SHOW Haruhi -> dialogue -> CHARA_HIDE [1, 2, 30, 0] -> BG_SHOW bg027_1.gim -> END.
    let mut s_h3 = Vec::new();
    s_h3.extend_from_slice(&[0x32, 0x00, 0x02, 0x00, 0xF0, 0x00, 0x00, 0x00, 0x00, 0x00]);
    s_h3.push(0x01);
    push_len_str(&mut s_h3, &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]);
    s_h3.extend_from_slice(&[0x33, 0x01, 0x02, 0x00, 0x1E, 0x00, 0x00, 0x00]);
    s_h3.extend_from_slice(&[0x36, 0x02]);
    push_len_str(&mut s_h3, b"bg027_1.gim");
    s_h3.extend_from_slice(&[0u8; 5]);
    s_h3.push(0x00);
    std::fs::write(
        usr.join("data/script/s_0042har3.dat"),
        build_synthetic_obj_v1_blob(&s_h3),
    )
    .unwrap();

    // `s_clear_parent.dat`: BG_SHOW bg008_1.gim -> matching BG_HIDE bg008_1.gim -> JMP_SCRIPT s_black_child.dat.
    let mut s_cp = Vec::new();
    s_cp.extend_from_slice(&[0x36, 0x02]);
    push_len_str(&mut s_cp, b"bg008_1.gim");
    s_cp.extend_from_slice(&[0u8; 5]);
    s_cp.extend_from_slice(&[0x37, 0x02]);
    push_len_str(&mut s_cp, b"bg008_1.gim");
    s_cp.push(0x18);
    push_len_str(&mut s_cp, b"s_black_child.dat");
    s_cp.push(0x00);
    let parsed_cp = ObjV1Script::parse(&build_synthetic_obj_v1_blob(&s_cp)).unwrap();
    assert!(active_bg_before_index(&parsed_cp, 2).is_none());
    assert_eq!(
        active_bg_before_index(&parsed_cp, 1).as_deref(),
        Some("bg008_1.gim")
    );
    std::fs::write(
        usr.join("data/script/s_clear_parent.dat"),
        build_synthetic_obj_v1_blob(&s_cp),
    )
    .unwrap();

    let mut s_bc = Vec::new();
    s_bc.push(0x01);
    push_len_str(&mut s_bc, &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67]);
    s_bc.push(0x00);
    std::fs::write(
        usr.join("data/script/s_black_child.dat"),
        build_synthetic_obj_v1_blob(&s_bc),
    )
    .unwrap();

    // Unit check for `script_needs_inherited_bg` across JMP -> CALL dialogue vs BG_SHOW first.
    let ir_with_bg = IrScript {
        script_id: Some(0),
        name: Some("s_bg".into()),
        generation: EngineGeneration::Gen1_0,
        compile_timestamp: String::new(),
        instructions: vec![
            IrInstruction {
                source_index: 0,
                opcode: 0x13,
                op: IrOp::Jump { target_insn: 2 },
            },
            IrInstruction {
                source_index: 1,
                opcode: 0x01,
                op: IrOp::ShowDialogue {
                    voice_id: -1,
                    speaker_id: -1,
                    speaker_expr: None,
                    line: DialogueLine::parse("x"),
                    auto_wait_ms: None,
                    is_notice: false,
                },
            },
            IrInstruction {
                source_index: 2,
                opcode: 0x36,
                op: IrOp::GameCommand {
                    opcode: 0x36,
                    mnemonic: "BG_SHOW".into(),
                    operands: ObjOperands::NamedStringArgs {
                        tag: "bg008_1.gim".into(),
                        args: vec![2],
                    },
                },
            },
            IrInstruction {
                source_index: 3,
                opcode: 0x14,
                op: IrOp::CallLocal { target_insn: 1 },
            },
        ],
    };
    assert!(!script_needs_inherited_bg(&ir_with_bg));

    let ir_choice_before_bg = IrScript {
        script_id: Some(0),
        name: Some("s_choice".into()),
        generation: EngineGeneration::Gen1_0,
        compile_timestamp: String::new(),
        instructions: vec![
            IrInstruction {
                source_index: 0,
                opcode: 0x1c,
                op: IrOp::Choice {
                    options: vec![
                        ogw_script::ChoiceOption {
                            target_insn: 1,
                            text: "A".into(),
                            condition: None,
                        },
                        ogw_script::ChoiceOption {
                            target_insn: 2,
                            text: "B".into(),
                            condition: None,
                        },
                    ],
                    cancel_option: None,
                    is_debug_menu: false,
                },
            },
            IrInstruction {
                source_index: 1,
                opcode: 0x36,
                op: IrOp::GameCommand {
                    opcode: 0x36,
                    mnemonic: "BG_SHOW".into(),
                    operands: ObjOperands::NamedStringArgs {
                        tag: "bg008_1.gim".into(),
                        args: vec![2],
                    },
                },
            },
            IrInstruction {
                source_index: 2,
                opcode: 0x01,
                op: IrOp::ShowDialogue {
                    voice_id: -1,
                    speaker_id: -1,
                    speaker_expr: None,
                    line: DialogueLine::parse("x"),
                    auto_wait_ms: None,
                    is_notice: false,
                },
            },
        ],
    };
    assert!(script_needs_inherited_bg(&ir_choice_before_bg));

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, None).unwrap();

    // 1. Entry script `s_0000ess0`: `0x20` with id=0 opens `0000ess0.btd` topic menu!
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::MpTopicMenu);
    assert!(rt.state().sos_state.active);
    assert_eq!(rt.state().sos_state.active_btd.as_deref(), Some("0000ess0"));

    // 2. Seed stale leaked state, then jump directly to BTD topic script `s_har0403`.
    rt.host_mut().state.sos_state.active_character = Some("nagato".into());
    rt.host_mut().state.sos_state.mood = [4, 3, 2, 1];
    rt.host_mut().state.sos_state.tension = 88;
    rt.host_mut().state.sos2_state.active = true;
    rt.host_mut().state.sos2_state.active_scene_union = Some("stale_union".into());
    rt.host_mut().state.chapter_title = Some("Stale Chapter".into());
    rt.host_mut().state.location_name = Some("Stale Location".into());
    rt.host_mut().state.active_bgm_label = [Some("bgm_old.adx".into()), None];

    let har0403_id = rt.host().find_script("s_har0403").unwrap().script_id;
    rt.start_script_id(har0403_id).unwrap();
    assert!(!rt.state().sos_state.active);
    assert_eq!(rt.state().sos_state.active_character, None);
    assert_eq!(rt.state().sos_state.active_btd, None);
    assert_eq!(rt.state().sos_state.mood, [0, 0, 0, 0]);
    assert_eq!(rt.state().sos_state.tension, 0);
    assert!(!rt.state().sos2_state.active);
    assert_eq!(rt.state().sos2_state.active_scene_union, None);
    assert_eq!(rt.state().chapter_title, None);
    assert_eq!(rt.state().location_name, None);
    assert_eq!(rt.state().active_bgm_label, [None, None]);
    let cues = rt.drain_audio_cues();
    assert!(cues.iter().any(|c| matches!(c, AudioCue::StopVoice)));
    assert!(cues.iter().any(|c| matches!(
        c,
        AudioCue::StopBgm {
            channel: 0,
            fade_ms: 0
        }
    )));
    assert!(cues.iter().any(|c| matches!(
        c,
        AudioCue::StopBgm {
            channel: 1,
            fade_ms: 0
        }
    )));
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::Background)
            .and_then(|l| l.asset_path.as_deref()),
        Some("data/bg/bg008_1.gim")
    );
    rt.update(0.05).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert_eq!(
        rt.state()
            .motion_portrait
            .as_ref()
            .map(|mp| mp.bundle_name.as_str()),
        Some("MPV1_haruhi0101")
    );

    // 3. Jump directly to continuation `s_0042har3`: seeds `bg020_1.gim` cropped to 512x320,
    //    and `0x33 [1, 2, 30, 0]` hides Haruhi's MotionPortrait before `bg027_1.gim`.
    let har3_id = rt.host().find_script("s_0042har3").unwrap().script_id;
    rt.start_script_id(har3_id).unwrap();
    let bg_layer = rt.state().layers.get(&LayerSlot::Background).unwrap();
    assert_eq!(bg_layer.asset_path.as_deref(), Some("data/bg/bg020_1.gim"));
    let bg_img = bg_layer.textures.as_ref().unwrap().first().unwrap();
    assert_eq!((bg_img.width, bg_img.height), (512, 320));
    rt.update(0.2).unwrap();
    assert_eq!(*rt.block(), RuntimeBlock::Dialogue);
    assert!(
        rt.state()
            .motion_portrait
            .as_ref()
            .unwrap()
            .instance
            .visible
    );
    rt.advance().unwrap();
    if *rt.block() == RuntimeBlock::Dialogue {
        rt.advance().unwrap();
    }
    rt.update(0.05).unwrap();
    assert!(
        !rt.state()
            .motion_portrait
            .as_ref()
            .unwrap()
            .instance
            .visible,
        "0x33 CHARA_HIDE [1, 2, 30, 0] must hide Haruhi's MotionPortrait"
    );
    assert_eq!(
        rt.state()
            .layers
            .get(&LayerSlot::Background)
            .and_then(|l| l.asset_path.as_deref()),
        Some("data/bg/bg027_1.gim")
    );

    // 4. Child script whose parent explicitly hid the matching BG stays without a BG.
    let black_id = rt.host().find_script("s_black_child").unwrap().script_id;
    rt.start_script_id(black_id).unwrap();
    assert!(!rt.state().layers.contains_key(&LayerSlot::Background));

    let _ = std::fs::remove_dir_all(&root);
}
