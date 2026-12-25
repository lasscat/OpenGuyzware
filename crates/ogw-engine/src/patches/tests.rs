use std::path::PathBuf;

use ogw_vfs::{
    build_synthetic_gpda, build_synthetic_vcdiff, build_synthetic_zip, crc32_mpeg2, MountedVfs,
    MultiDiscMount,
};

use super::*;
use crate::library::GameLibrary;

fn make_temp_dir(label: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ogw_patches_test_{label}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn build_iso_dir_record(lba: u32, size: u32, is_dir: bool, name: &[u8]) -> Vec<u8> {
    let mut rec_len = 33 + name.len();
    if rec_len % 2 == 1 {
        rec_len += 1;
    }
    let mut rec = vec![0u8; rec_len];
    rec[0] = rec_len as u8;
    rec[2..6].copy_from_slice(&lba.to_le_bytes());
    rec[6..10].copy_from_slice(&lba.to_be_bytes());
    rec[10..14].copy_from_slice(&size.to_le_bytes());
    rec[14..18].copy_from_slice(&size.to_be_bytes());
    rec[25] = if is_dir { 0x02 } else { 0x00 };
    rec[32] = name.len() as u8;
    rec[33..33 + name.len()].copy_from_slice(name);
    rec
}

fn utf16_prefixed(s: &str) -> Vec<u8> {
    let units: Vec<u16> = s.encode_utf16().collect();
    let mut out = Vec::with_capacity(4 + units.len() * 2);
    out.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

fn build_synthetic_obj(dialogue: &str) -> Vec<u8> {
    let mut msg = vec![0u8];
    msg.extend_from_slice(&(-1i16).to_le_bytes());
    msg.extend_from_slice(&(-1i16).to_le_bytes());
    msg.extend_from_slice(&utf16_prefixed(dialogue));

    let mut obj = Vec::new();
    obj.extend_from_slice(&2u32.to_le_bytes());
    obj.extend_from_slice(&48u32.to_le_bytes());
    obj.resize(48, 0);
    for (op, pay) in [(100u16, msg.as_slice()), (705u16, &[0u8; 4][..])] {
        let raw_len = 6 + pay.len();
        let aligned = raw_len.div_ceil(16) * 16;
        obj.extend_from_slice(&(aligned as u32).to_le_bytes());
        obj.extend_from_slice(&op.to_le_bytes());
        obj.extend_from_slice(pay);
        obj.resize(obj.len() + (aligned - raw_len), 0);
    }
    obj
}

/// Builds a minimal valid PSP ISO9660 `.iso` image containing `UMD_DATA.BIN`,
/// `PSP_GAME/USRDIR/first.dat`, `PSP_GAME/USRDIR/resource.dat`, and untouched `PSP_GAME/USRDIR/bgm.afs`.
fn build_synthetic_psp_iso(disc_id: &str, dialogue: &str, bgm_blob: &[u8]) -> Vec<u8> {
    let obj = build_synthetic_obj(dialogue);
    let mut res = vec![0u8; 8192];
    res[2048..2048 + obj.len()].copy_from_slice(&obj);
    let crc = crc32_mpeg2(&obj);

    let sm = format!(
        "resource.dat 0 8192 0 0 1 \r\n\
         \tscript.dat 2048 6144 0 0 1 \r\n\
         \t\tSCENE01.obj.gz 2048 {} {crc} \r\n",
        obj.len()
    );
    let first_dat = build_synthetic_gpda(&[("seekmap.dat", sm.as_bytes())]);
    let umd_data = format!("{disc_id}|0000000000000000|0001|G             |").into_bytes();

    // Sector layout:
    // 16: PVD, 17: root dir, 18: PSP_GAME dir, 19: USRDIR dir
    // 20: UMD_DATA.BIN
    // 21..: first.dat, resource.dat, bgm.afs
    let mut cur_lba = 20u32;
    let umd_lba = cur_lba;
    cur_lba += (umd_data.len() as u32).div_ceil(2048).max(1);
    let first_lba = cur_lba;
    cur_lba += (first_dat.len() as u32).div_ceil(2048).max(1);
    let res_lba = cur_lba;
    cur_lba += (res.len() as u32).div_ceil(2048).max(1);
    let bgm_lba = cur_lba;
    cur_lba += (bgm_blob.len() as u32).div_ceil(2048).max(1);

    let mut iso = vec![0u8; (cur_lba as usize) * 2048];
    // PVD at sector 16
    let pvd = &mut iso[16 * 2048..17 * 2048];
    pvd[0] = 1;
    pvd[1..6].copy_from_slice(b"CD001");
    pvd[40..47].copy_from_slice(b"OGWDISC");
    let root_rec = build_iso_dir_record(17, 2048, true, &[0x00]);
    pvd[156..156 + root_rec.len()].copy_from_slice(&root_rec);

    // Root dir at sector 17
    let mut root_dir = Vec::new();
    root_dir.extend_from_slice(&build_iso_dir_record(17, 2048, true, &[0x00]));
    root_dir.extend_from_slice(&build_iso_dir_record(17, 2048, true, &[0x01]));
    root_dir.extend_from_slice(&build_iso_dir_record(
        umd_lba,
        umd_data.len() as u32,
        false,
        b"UMD_DATA.BIN;1",
    ));
    root_dir.extend_from_slice(&build_iso_dir_record(18, 2048, true, b"PSP_GAME"));
    iso[17 * 2048..17 * 2048 + root_dir.len()].copy_from_slice(&root_dir);

    // PSP_GAME dir at sector 18
    let mut psp_dir = Vec::new();
    psp_dir.extend_from_slice(&build_iso_dir_record(18, 2048, true, &[0x00]));
    psp_dir.extend_from_slice(&build_iso_dir_record(17, 2048, true, &[0x01]));
    psp_dir.extend_from_slice(&build_iso_dir_record(19, 2048, true, b"USRDIR"));
    iso[18 * 2048..18 * 2048 + psp_dir.len()].copy_from_slice(&psp_dir);

    // USRDIR dir at sector 19
    let mut usr_dir = Vec::new();
    usr_dir.extend_from_slice(&build_iso_dir_record(19, 2048, true, &[0x00]));
    usr_dir.extend_from_slice(&build_iso_dir_record(18, 2048, true, &[0x01]));
    usr_dir.extend_from_slice(&build_iso_dir_record(
        first_lba,
        first_dat.len() as u32,
        false,
        b"first.dat;1",
    ));
    usr_dir.extend_from_slice(&build_iso_dir_record(
        res_lba,
        res.len() as u32,
        false,
        b"resource.dat;1",
    ));
    usr_dir.extend_from_slice(&build_iso_dir_record(
        bgm_lba,
        bgm_blob.len() as u32,
        false,
        b"bgm.afs;1",
    ));
    iso[19 * 2048..19 * 2048 + usr_dir.len()].copy_from_slice(&usr_dir);

    iso[umd_lba as usize * 2048..umd_lba as usize * 2048 + umd_data.len()]
        .copy_from_slice(&umd_data);
    iso[first_lba as usize * 2048..first_lba as usize * 2048 + first_dat.len()]
        .copy_from_slice(&first_dat);
    iso[res_lba as usize * 2048..res_lba as usize * 2048 + res.len()].copy_from_slice(&res);
    iso[bgm_lba as usize * 2048..bgm_lba as usize * 2048 + bgm_blob.len()]
        .copy_from_slice(bgm_blob);
    iso
}

#[test]
fn end_to_end_zip_xdelta_iso_patch_auto_matches_extracts_diff_preserves_credits_and_skips_exe() {
    let base = make_temp_dir("zip_xdelta_e2e");
    let patches_root = base.join("patches");

    let bgm_blob = vec![0x77u8; 32 * 1024]; // untouched audio blob (should NOT be copied to overlay!)
    let jp_iso = build_synthetic_psp_iso("ULJS-00186", "大河「おはよう！」", &bgm_blob);
    let en_iso = build_synthetic_psp_iso("ULJS-00186", "Taiga「Good morning!」", &bgm_blob);
    let other_iso = build_synthetic_psp_iso("ULJS-00358", "桐乃「ふんっ」", &bgm_blob);

    let toradora_iso_path = base.join("Toradora_JP.iso");
    let oreimo_iso_path = base.join("Oreimo_JP.iso");
    std::fs::write(&toradora_iso_path, &jp_iso).unwrap();
    std::fs::write(&oreimo_iso_path, &other_iso).unwrap();

    // Build a realistic community patch ZIP (like Toradora v1.10):
    // contains `.patch` (VCDIFF/xdelta3), `README.txt` with credits & rules, AND unsafe `xdelta3.exe` + `patch_win.bat`!
    let vcdiff = build_synthetic_vcdiff(&jp_iso, &en_iso, Some("Toradora EN v1.10"), true);
    let readme = b"Toradora! Portable! English Translation v1.10\nTranslated by: Community Team\nRules: Do not redistribute patched ISOs.\n";
    let zip_bytes = build_synthetic_zip(&[
        ("Toradora_v1.10/Toradora110.patch", &vcdiff, true),
        ("Toradora_v1.10/README.txt", readme, true),
        ("Toradora_v1.10/xdelta3.exe", b"MZ_IGNORED_EXE", false),
        (
            "Toradora_v1.10/patch_win.bat",
            b"@echo off\r\nexit\r\n",
            false,
        ),
    ]);
    let zip_path = base.join("Toradora_English_v1.10.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    // Add BOTH Oreimo and Toradora to library (with Oreimo selected!)
    let mut lib = GameLibrary::default();
    lib.add_disc(&oreimo_iso_path, None).unwrap();
    lib.add_disc(&toradora_iso_path, None).unwrap();

    // Inspect dropped ZIP
    let inspected = inspect_community_patch(&zip_path).unwrap();
    assert_eq!(inspected.container_kind, PatchContainerKind::ZipArchive);
    assert_eq!(inspected.payload_kind, PatchPayloadKind::BinaryDelta);
    assert_eq!(inspected.binary_patches.len(), 1);
    assert_eq!(inspected.skipped_helper_files.len(), 2); // xdelta3.exe + patch_win.bat safely skipped!
    assert_eq!(inspected.attribution.language, "English");
    assert_eq!(inspected.attribution.language_code, "EN");
    assert_eq!(inspected.attribution.version.as_deref(), Some("v1.10"));
    assert_eq!(
        inspected.attribution.authors.as_deref(),
        Some("Community Team")
    );

    // Even with Oreimo selected, exact binary probe matches Toradora! Portable! (ULJS-00186)!
    let matched = match_patch_to_library(&inspected, &lib, Some("ULJS-00358"));
    let series_id = match matched {
        PatchMatchResult::Matched {
            series_id,
            confidence,
            ..
        } => {
            assert_eq!(confidence, MatchConfidence::VerifiedBinary);
            series_id
        }
        other => panic!("expected VerifiedBinary match, got {other:?}"),
    };
    assert_eq!(series_id, "ULJS-00186");

    // Install non-destructively
    let game = lib.find_game(&series_id).unwrap().clone();
    let outcome =
        install_community_patch_for_game(&inspected, &game, &patches_root, |_| {}).unwrap();
    assert_eq!(outcome.skipped_helpers, 2);
    assert!(outcome.patch.enabled);
    assert_eq!(
        outcome.patch.target_disc_ids,
        vec!["ULJS-00186".to_string()]
    );
    assert!(outcome.patch.files_patched_count >= 2); // first.dat + resource.dat

    // Untouched bgm.afs was NOT duplicated into the overlay!
    let ov_bgm = outcome
        .patch
        .overlay_dir
        .join("umd_overlay/ULJS-00186/PSP_GAME/USRDIR/bgm.afs");
    assert!(
        !ov_bgm.exists(),
        "untouched audio should stream from base ISO"
    );

    // Credits/README were preserved verbatim!
    let docs = load_patch_credit_docs(&outcome.patch);
    assert!(docs
        .iter()
        .any(|d| d.content.contains("Do not redistribute patched ISOs")));

    // Register in library and verify effective_override_dirs + toggle Japanese <-> English!
    lib.upsert_language_patch(&series_id, outcome.patch.clone())
        .unwrap();
    let patched_game = lib.find_game(&series_id).unwrap();
    assert_eq!(patched_game.active_language_badge().as_deref(), Some("EN"));

    // Mount with patch active -> reads English script AND untouched bgm.afs!
    let mut mount_en = MultiDiscMount::open_single(
        &toradora_iso_path,
        &patched_game.effective_override_dirs(),
        true,
    )
    .unwrap();
    let obj_en = mount_en
        .active_vfs_mut()
        .read_virtual_decompressed("script/SCENE01.obj.gz")
        .unwrap();
    let parsed_en =
        ogw_script::ObjScript::parse(&obj_en, ogw_vfs::EngineGeneration::Gen2_0).unwrap();
    let ir_en = ogw_script::IrScript::lower(&parsed_en, Some(0), Some("SCENE01".into()));
    let en_line = format!("{:?}", ir_en.instructions);
    assert!(en_line.contains("Good morning!"), "got: {en_line}");
    assert_eq!(
        mount_en
            .active_vfs_mut()
            .umd_mut()
            .read_file("PSP_GAME/USRDIR/bgm.afs")
            .unwrap()
            .len(),
        bgm_blob.len()
    );

    // Toggle patch OFF -> clean original Japanese ISO is 100% untouched!
    lib.set_language_patch_enabled(&series_id, &outcome.patch.id, false)
        .unwrap();
    let jp_game = lib.find_game(&series_id).unwrap();
    assert_eq!(jp_game.active_language_badge(), None);
    let mut vfs_jp =
        MountedVfs::open_with_overrides(&toradora_iso_path, &jp_game.effective_override_dirs())
            .unwrap();
    let obj_jp = vfs_jp
        .read_virtual_decompressed("script/SCENE01.obj.gz")
        .unwrap();
    let parsed_jp =
        ogw_script::ObjScript::parse(&obj_jp, ogw_vfs::EngineGeneration::Gen2_0).unwrap();
    let ir_jp = ogw_script::IrScript::lower(&parsed_jp, Some(0), Some("SCENE01".into()));
    assert!(format!("{:?}", ir_jp.instructions).contains("おはよう"));

    // Original ISO bytes on disk are bit-for-bit identical!
    assert_eq!(std::fs::read(&toradora_iso_path).unwrap(), jp_iso);

    // Uninstall removes managed folder cleanly
    let managed = outcome.patch.managed_root_dir().unwrap().to_path_buf();
    assert!(managed.is_dir());
    lib.remove_language_patch(&series_id, &outcome.patch.id, true)
        .unwrap();
    assert!(!managed.exists());

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn installs_rinjinbu_style_data_repacker_zip_without_running_bat_or_mkisofs() {
    let base = make_temp_dir("rinjinbu_data_pack");
    let patches_root = base.join("patches");
    let bgm_blob = vec![0x33u8; 4096];
    let jp_iso = build_synthetic_psp_iso("ULJS-00358", "桐乃「オリジナル」", &bgm_blob);
    let iso_path = base.join("Oreimo_JP.iso");
    std::fs::write(&iso_path, &jp_iso).unwrap();

    // Build replacement `first.dat` + `resource.dat` placed under `data/` alongside `patch.bat` & `mkisofs.exe`!
    let obj_en = build_synthetic_obj("Kirino「Translated via data/ pack!」");
    let mut res_en = vec![0u8; 8192];
    res_en[2048..2048 + obj_en.len()].copy_from_slice(&obj_en);
    let crc = crc32_mpeg2(&obj_en);
    let sm = format!(
        "resource.dat 0 8192 0 0 1 \r\n\
         \tscript.dat 2048 6144 0 0 1 \r\n\
         \t\tSCENE01.obj.gz 2048 {} {crc} \r\n",
        obj_en.len()
    );
    let first_en = build_synthetic_gpda(&[("seekmap.dat", sm.as_bytes())]);

    let zip_bytes = build_synthetic_zip(&[
        ("Oreimo_Patch/data/first.dat", &first_en, true),
        ("Oreimo_Patch/data/resource.dat", &res_en, true),
        ("Oreimo_Patch/patch.bat", b"mkisofs.exe ...", false),
        ("Oreimo_Patch/mkisofs.exe", b"MZ_FAKE", false),
        (
            "Oreimo_Patch/readme.txt",
            b"Oreimo Portable English Patch v2.0\nGroup: Rinjinbu Translations\nFor ULJS-00358\n",
            true,
        ),
    ]);
    let zip_path = base.join("Oreimo_Rinjinbu_Patch.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    let mut lib = GameLibrary::default();
    lib.add_disc(&iso_path, None).unwrap();

    let inspected = inspect_community_patch(&zip_path).unwrap();
    assert_eq!(inspected.payload_kind, PatchPayloadKind::UmdFileOverlay);
    assert_eq!(inspected.umd_files.len(), 2);
    assert_eq!(inspected.skipped_helper_files.len(), 2);
    assert_eq!(
        inspected.attribution.authors.as_deref(),
        Some("Rinjinbu Translations")
    );

    let matched = match_patch_to_library(&inspected, &lib, None);
    assert!(matches!(
        matched,
        PatchMatchResult::Matched {
            ref series_id,
            confidence: MatchConfidence::ExplicitDiscId,
            ..
        } if series_id == "ULJS-00358"
    ));

    let game = lib.find_game("ULJS-00358").unwrap().clone();
    let outcome =
        install_community_patch_for_game(&inspected, &game, &patches_root, |_| {}).unwrap();
    assert_eq!(outcome.patch.files_patched_count, 2);

    let mut vfs = MountedVfs::open_with_overrides(
        &iso_path,
        std::slice::from_ref(&outcome.patch.overlay_dir),
    )
    .unwrap();
    let raw = vfs
        .read_virtual_decompressed("script/SCENE01.obj.gz")
        .unwrap();
    let parsed = ogw_script::ObjScript::parse(&raw, ogw_vfs::EngineGeneration::Gen2_0).unwrap();
    let ir = ogw_script::IrScript::lower(&parsed, Some(0), Some("SCENE01".into()));
    assert!(format!("{:?}", ir.instructions).contains("Translated via data/ pack!"));

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn installs_json_translation_zip_and_detects_missing_game_cleanly() {
    let base = make_temp_dir("json_zip");
    let zip_bytes = build_synthetic_zip(&[
        (
            "ULJS-00186/translations/SCENE01.json",
            r#"{"schema_version":1,"disc_id":"ULJS-00186","script_id":0,"script_stem":"SCENE01","entries":{"0":{"kind":"dialogue","translation":"Taiga「JSON Patch Works!」"}}}"#.as_bytes(),
            true,
        ),
        (
            "README.txt",
            b"Toradora Spanish Translation v1.2\nLanguage: Spanish (Espanol)\n",
            false,
        ),
    ]);
    let zip_path = base.join("toradora_es_json.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();

    let inspected = inspect_community_patch(&zip_path).unwrap();
    assert_eq!(
        inspected.payload_kind,
        PatchPayloadKind::JsonTranslationPack
    );
    assert_eq!(inspected.attribution.language, "Español");
    assert_eq!(inspected.attribution.language_code, "ES");
    assert_eq!(inspected.detected_series_ids, vec!["ULJS-00186"]);

    // Empty library reports helpful missing-game guidance naming Toradora! Portable!
    let empty_lib = GameLibrary::default();
    match match_patch_to_library(&inspected, &empty_lib, None) {
        PatchMatchResult::NoMatchingGameInLibrary { message, .. } => {
            assert!(message.contains("Toradora! Portable!"));
        }
        other => panic!("expected NoMatchingGameInLibrary, got {other:?}"),
    }

    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn patches_multidisc_title_independently_and_hotswaps_english_on_both_discs() {
    let base = make_temp_dir("multidisc_patch");
    let patches_root = base.join("patches");
    let bgm_blob = vec![0x55u8; 4096];

    let d1_jp = build_synthetic_psp_iso("NPJH-50568", "桐乃「ディスク１」", &bgm_blob);
    let d1_en = build_synthetic_psp_iso("NPJH-50568", "Kirino「Disc 1 English!」", &bgm_blob);
    let d2_jp = build_synthetic_psp_iso("NPJH-50569", "黒猫「ディスク２」", &bgm_blob);
    let d2_en = build_synthetic_psp_iso("NPJH-50569", "Kuroneko「Disc 2 English!」", &bgm_blob);

    let d1_iso = base.join("oreimo2_d1.iso");
    let d2_iso = base.join("oreimo2_d2.iso");
    std::fs::write(&d1_iso, &d1_jp).unwrap();
    std::fs::write(&d2_iso, &d2_jp).unwrap();

    // Separate Disc 1 & Disc 2 xdelta3 patches
    let p1 = base.join("oreimo2_disc1_en.xdelta");
    let p2 = base.join("oreimo2_disc2_en.xdelta");
    std::fs::write(&p1, build_synthetic_vcdiff(&d1_jp, &d1_en, None, true)).unwrap();
    std::fs::write(&p2, build_synthetic_vcdiff(&d2_jp, &d2_en, None, true)).unwrap();

    let mut lib = GameLibrary::default();
    lib.add_disc(&d1_iso, None).unwrap();
    lib.attach_disc_to_game("NPJH-50568", &d2_iso, None)
        .unwrap();
    assert_eq!(lib.find_game("NPJH-50568").unwrap().discs.len(), 2);

    // Install Disc 1 patch, then Disc 2 patch
    for patch_file in [&p1, &p2] {
        let insp = inspect_community_patch(patch_file).unwrap();
        let game = lib.find_game("NPJH-50568").unwrap().clone();
        let out = install_community_patch_for_game(&insp, &game, &patches_root, |_| {}).unwrap();
        lib.upsert_language_patch("NPJH-50568", out.patch).unwrap();
    }

    // Both Disc 1 and Disc 2 patches remain enabled simultaneously because their disc IDs are disjoint!
    let game = lib.find_game("NPJH-50568").unwrap();
    assert_eq!(game.active_language_patches().len(), 2);

    let mut mount = MultiDiscMount::open_discs(
        &game.ordered_disc_paths(),
        &game.effective_override_dirs(),
        true,
    )
    .unwrap();
    let d1_raw = mount
        .active_vfs_mut()
        .read_virtual_decompressed("script/SCENE01.obj.gz")
        .unwrap();
    let d1_obj = ogw_script::ObjScript::parse(&d1_raw, ogw_vfs::EngineGeneration::Gen2_0).unwrap();
    let d1_ir = ogw_script::IrScript::lower(&d1_obj, Some(0), Some("SCENE01".into()));
    assert!(format!("{:?}", d1_ir.instructions).contains("Disc 1 English!"));

    // Hot-swap to Disc 2 -> also English!
    mount.switch_next_disc().unwrap();
    let d2_raw = mount
        .active_vfs_mut()
        .read_virtual_decompressed("script/SCENE01.obj.gz")
        .unwrap();
    let d2_obj = ogw_script::ObjScript::parse(&d2_raw, ogw_vfs::EngineGeneration::Gen2_0).unwrap();
    let d2_ir = ogw_script::IrScript::lower(&d2_obj, Some(0), Some("SCENE01".into()));
    assert!(format!("{:?}", d2_ir.instructions).contains("Disc 2 English!"));

    let _ = std::fs::remove_dir_all(&base);
}
