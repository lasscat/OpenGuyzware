use ogw_script::build_synthetic_obj;
use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2, EngineGeneration, MountedVfs};

use super::*;

fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[test]
fn opens_synthetic_umd_and_runs_headless_smoke_test() {
    let unique = format!(
        "ogw_engine_script_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50568|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Build synthetic envpsp.dat (Gen 2.1)
    let mut env = Vec::new();
    env.extend_from_slice(&1u16.to_le_bytes());
    env.extend_from_slice(&[1u8, 0u8]);
    for s in ["ULJS00358", "Prev", "Save", "Detail"] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&5u32.to_le_bytes());
    for s in [
        "NPJH50568",
        "NPJH50569",
        "NPJH50568",
        "Test Disc 1",
        "Save",
        "Detail",
    ] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    env.extend_from_slice(&7u32.to_le_bytes());
    for s in ["Msg1", "Msg2", "Msg3"] {
        env.extend_from_slice(&utf16_prefixed(s));
    }
    std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

    // Build synthetic AASTARTPOINT.obj (2 insns: MSG + RETURN) and 001voicepack
    let mut msg = vec![0u8];
    msg.extend_from_slice(&0i16.to_le_bytes());
    msg.extend_from_slice(&(-1i16).to_le_bytes());
    msg.extend_from_slice(&utf16_prefixed("テスト《漢字：かんじ》"));
    let obj_bytes = build_synthetic_obj("2012/01/01 00:00:00", &[(100, &msg), (705, &[0; 4])]);
    let vp_bytes = build_synthetic_gpda(&[("TEST_0000.wav.vol", b"500,0110")]);

    // Place in INSDIR/RES.DAT at offsets 2048 and 4096
    let mut archive = vec![0u8; 8192];
    archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
    archive[4096..4096 + vp_bytes.len()].copy_from_slice(&vp_bytes);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

    let sm_text = format!(
        "res.dat 0 8192 0 0 1 \r\n\
         \tscript 2048 6144 0 0 1 \r\n\
         \t\tAASTARTPOINT 2048 6144 0 0 1 \r\n\
         \t\t\t000 2048 6144 0 0 2 \r\n\
         \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
         \t\t\t\t001voicepack.gz 4096 {} {} \r\n",
        obj_bytes.len(),
        crc32_mpeg2(&obj_bytes),
        vp_bytes.len(),
        crc32_mpeg2(&vp_bytes)
    );
    let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);

    let text_gpda = build_synthetic_gpda(&[
        ("scriptname.txt", b"AASTARTPOINT.txt\r\n"),
        ("selist.txt", b"SE000.hca\r\n"),
        ("loadscriptimage.csv", b"AASTARTPOINT.txt,0,0,0,1\r\n"),
    ]);

    let mut z1 = Vec::new();
    z1.extend_from_slice(&1u32.to_le_bytes());
    z1.extend_from_slice(&2u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let mut z3 = Vec::new();
    z3.extend_from_slice(&1u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    z3.extend_from_slice(&0u32.to_le_bytes());
    let script_gpda = build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);

    let first_dat = build_synthetic_gpda(&[
        ("seekmap", &sm_gpda),
        ("text", &text_gpda),
        ("script", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

    // Mount and verify end-to-end
    // Note: synthetic UMD has no .awb file, so generation auto-detects as Unknown;
    // add a dummy empty .awb so EngineGeneration::Gen2_1 is auto-detected.
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

    let mut vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::Gen2_1);

    let mut host = VfsScriptHost::open(&mut vfs).unwrap();
    assert_eq!(
        host.tables().envpsp.as_ref().unwrap().active_disc_id(),
        "NPJH50568"
    );
    assert_eq!(host.resolved_scripts().len(), 1);

    let vp = host.parse_voicepack(0).unwrap().unwrap();
    assert_eq!(vp.len(), 1);
    assert_eq!(vp.entries[0].duration_ms, 500);

    let report = host.run_headless_smoke_test(16).unwrap();
    assert!(report.save_state_roundtrip_ok);
    assert_eq!(report.dialogues_seen, 1);
    assert_eq!(report.read_messages_recorded, 1);
    assert_eq!(report.final_yield, "Halted");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn ookami_and_toaru_speaker_tables_cover_verified_ids() {
    assert_eq!(ookami_speaker_name(0), Some("アン"));
    assert_eq!(ookami_speaker_name(4), Some("博士"));
    assert_eq!(ookami_speaker_name(43), Some("眠"));
    assert_eq!(ookami_speaker_name(68), Some("臓"));
    assert_eq!(ookami_speaker_name(69), None);
    assert_eq!(ookami_speaker_name(-1), None);

    assert_eq!(crate::scene::toaru_speaker_name(1), Some("上条当麻"));
    assert_eq!(crate::scene::toaru_speaker_name(2), Some("インデックス"));
    assert_eq!(crate::scene::toaru_speaker_name(7), Some("御坂美琴"));
    assert_eq!(crate::scene::toaru_speaker_name(24), Some("婚后光子"));
    assert_eq!(crate::scene::toaru_speaker_name(23), None);
}

#[test]
fn opens_synthetic_cpk_ano_and_runs_smoke_and_fingerprint() {
    use ogw_vfs::build_synthetic_cpk;
    let unique = format!(
        "ogw_cpk_ano_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJM-06115|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Build synthetic ANO00_00_00_00_CMD.DAT: speaker "めんま" + show msg 0 + end (0x00E2)
    let mut cmd = Vec::new();
    cmd.extend_from_slice(&[0x00, 0xF8]);
    let (spk_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("めんま");
    cmd.extend_from_slice(&spk_sjis);
    cmd.push(0);
    if cmd.len() % 2 != 0 {
        cmd.push(0);
    }
    cmd.extend_from_slice(&[0x00, 0xFA, 0x00, 0x00]); // msg 0
    cmd.extend_from_slice(&[0x00, 0xE2, 0x00, 0x00]); // terminator

    // Build 144-byte ANO00_00_00_00_MES.DAT (3 x 48 bytes CP932)
    let mut mes = vec![0u8; 144];
    let (line_sjis, _, _) = encoding_rs::SHIFT_JIS.encode("じんたん、あそぼ");
    mes[..line_sjis.len()].copy_from_slice(&line_sjis);

    let script_cpk = build_synthetic_cpk(
        1,
        2048,
        &[
            ("", "ANO00_00_00_00_CMD.DAT", 0, cmd.len() as u64, &cmd),
            ("", "ANO00_00_00_00_MES.DAT", 1, mes.len() as u64, &mes),
        ],
    );
    let psp_tex = ogw_gfx::build_synthetic_psp_tex(
        ogw_gfx::PspTexFormat::Rgba4444,
        16,
        8,
        1,
        &[],
        &vec![0xFFu8; 16 * 8 * 2],
    );
    let graph_cpk = build_synthetic_cpk(
        1,
        2048,
        &[("", "EVE001.PSP", 0, psp_tex.len() as u64, &psp_tex)],
    );
    let se_cpk = build_synthetic_cpk(1, 2048, &[]);
    std::fs::write(root.join("PSP_GAME/USRDIR/SCRIPT.cpk"), &script_cpk).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/GRAPH.CPK"), &graph_cpk).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/SE.CPK"), &se_cpk).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/BGM.AWB"), b"AFS2").unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/VOICE.AWB"), b"AFS2").unwrap();

    let mut vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::CpkAno);

    let fp = crate::fingerprint::generate_fingerprint(vfs.umd_mut()).unwrap();
    assert_eq!(fp.cpk_count, 3);
    assert!(fp.first_dat.is_none());
    assert!(fp.seekmap.is_none());
    assert!(fp.zz_tables.is_none());
    assert_eq!(
        fp.known_catalog_title.as_deref(),
        Some("Ano Hi Mita Hana no Namae o Bokutachi wa Mada Shiranai.")
    );

    let mut host = VfsScriptHost::open(&mut vfs).unwrap();
    assert_eq!(host.entry_script_id(), 0);
    let report = host.run_headless_smoke_test(16).unwrap();
    assert!(report.save_state_roundtrip_ok);
    assert_eq!(report.dialogues_seen, 1);

    let mut resolver = crate::assets::SceneAssetResolver::index(&vfs);
    let tex = resolver
        .resolve_ano_psp_tex(&mut vfs, "EVE001.PSP")
        .unwrap();
    assert!(tex.is_some());
    let catalog = crate::gallery::GalleryCatalog::build(&mut vfs, &resolver);
    assert_eq!(catalog.cg_groups.len(), 1);
    assert_eq!(catalog.cg_groups[0].title, "EVE001");

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn opens_synthetic_cpk_ssb_and_runs_smoke_and_fingerprint() {
    use ogw_vfs::build_synthetic_cpk;
    let unique = format!(
        "ogw_cpk_ssb_test_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    );
    let root = std::env::temp_dir().join(unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"NPJH-50700|0000000000000000|0001|G             |",
    )
    .unwrap();

    // Build minimal `.ssb` header + RET (entry_word = 4)
    let mut ssb = Vec::new();
    for w in [0x0Du32, 0, 4, 0, 0x0Fu32] {
        ssb.extend_from_slice(&w.to_le_bytes());
    }
    let data_cpk = build_synthetic_cpk(
        1,
        2048,
        &[
            ("", "D1_0700_PAN.ssb", 0, ssb.len() as u64, &ssb),
            ("", "D1_0700_KMJ.ssb", 1, ssb.len() as u64, &ssb),
        ],
    );
    let strm_cpk = build_synthetic_cpk(1, 2048, &[]);
    std::fs::write(root.join("PSP_GAME/USRDIR/DATA.cpk"), &data_cpk).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/STRM.cpk"), &strm_cpk).unwrap();

    let mut vfs = MountedVfs::open(&root).unwrap();
    assert_eq!(vfs.features().generation, EngineGeneration::CpkSsb);

    let fp = crate::fingerprint::generate_fingerprint(vfs.umd_mut()).unwrap();
    assert_eq!(fp.cpk_count, 2);
    assert!(fp.first_dat.is_none());
    assert!(fp.seekmap.is_none());
    assert!(fp.zz_tables.is_none());
    assert_eq!(
        fp.known_catalog_title.as_deref(),
        Some("Toaru Majutsu to Kagaku no Ensemble")
    );

    let mut host = VfsScriptHost::open(&mut vfs).unwrap();
    // Should skip debug script D1_0700_PAN and pick D1_0700_KMJ!
    let entry = host.entry_script_id();
    assert_eq!(host.resolved_scripts()[entry].stem, "D1_0700_KMJ");
    let report = host.run_headless_smoke_test(16).unwrap();
    assert!(report.save_state_roundtrip_ok);

    let _ = std::fs::remove_dir_all(&root);
}
