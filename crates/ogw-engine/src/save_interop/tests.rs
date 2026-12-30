use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use ogw_script::{LayerSlot, VmState};
use ogw_vfs::{ParamSfo, SfoValue, ZipArchive, ZipCompression, ZipWriter};

use super::emulator_dirs::{parse_ppsspp_encrypt_save_ini, parse_vita3k_config_paths};
use super::*;
use crate::save::{SaveManager, SaveSnapshot, SystemSave};
use crate::settings::UserSettings;

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

const VALID_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRfake-png-payload";

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let seq = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "ogw_save_interop_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

fn make_snapshot(disc_id: &str, script: &str, line: &str, saved_at_unix: u64) -> SaveSnapshot {
    SaveSnapshot {
        schema_version: 1,
        disc_id: disc_id.to_string(),
        script_name: script.to_string(),
        chapter_title: Some("Chapter 1".into()),
        last_speaker: Some("Speaker".into()),
        last_dialogue: line.to_string(),
        dialogue_preview: format!("Speaker: {line}"),
        play_time_secs: 120,
        saved_at_unix,
        vm_state: VmState::default(),
        scene_layers: BTreeMap::from([(LayerSlot::Background, 1)]),
        scene_layer_paths: BTreeMap::new(),
        scene_layer_states: BTreeMap::new(),
        active_bgm_paths: [None, None],
        active_bgm_volumes: [0.8, 0.8],
        window_open: Some(true),
        window_alpha: Some(1.0),
        gen3_state: None,
        portraits: Vec::new(),
        live2d_portraits: Vec::new(),
        motion_portrait: None,
        portrait_tint: [1.0, 1.0, 1.0],
        backlog: Vec::new(),
        location_name: None,
        location_bg_id: None,
        calendar_date: None,
        map_pins: Vec::new(),
        inventory: Vec::new(),
        document_popup: None,
        sos_state: None,
        sos2_state: None,
        haganai_state: None,
        ookami_state: None,
        henneko_state: None,
        anohana_state: None,
        toaru_state: None,
        toradora_map_state: None,
    }
}

fn write_param_sfo(path: &Path, entries: &[(&str, SfoValue)]) {
    let mut map = BTreeMap::new();
    for (k, v) in entries {
        map.insert((*k).to_string(), v.clone());
    }
    let sfo = ParamSfo {
        version: 0x0000_0101,
        entries: map,
    };
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, sfo.to_bytes()).unwrap();
}

fn create_synthetic_psp_save(
    root: &Path,
    folder: &str,
    savedata_title: &str,
    params: Option<Vec<u8>>,
    payload: &[u8],
) -> PathBuf {
    let dir = root.join(folder);
    std::fs::create_dir_all(&dir).unwrap();
    let mut entries = vec![
        ("CATEGORY", SfoValue::String("MS".into())),
        ("SAVEDATA_DIRECTORY", SfoValue::String(folder.into())),
        ("SAVEDATA_TITLE", SfoValue::String(savedata_title.into())),
        (
            "SAVEDATA_DETAIL",
            SfoValue::String("Synthetic detail".into()),
        ),
        ("TITLE", SfoValue::String("Test Game".into())),
    ];
    if let Some(p) = params {
        entries.push(("SAVEDATA_PARAMS", SfoValue::Bytes(p)));
    }
    write_param_sfo(&dir.join("PARAM.SFO"), &entries);
    std::fs::write(dir.join("ICON0.PNG"), VALID_PNG).unwrap();
    std::fs::write(dir.join("DATA.BIN"), payload).unwrap();
    dir
}

struct MockFullAdapter {
    series_id: String,
}

impl NativeSaveAdapter for MockFullAdapter {
    fn series_id(&self) -> &str {
        &self.series_id
    }

    fn fidelity(&self) -> ConversionFidelity {
        ConversionFidelity::Full
    }

    fn description(&self) -> &str {
        "Mock full-fidelity converter for unit tests"
    }

    fn import_native(&self, entry: &NativeSaveEntry) -> Result<NativeAdapterImport, String> {
        let mut sys = SystemSave::new(&self.series_id);
        sys.global_vars.insert(7, 99);
        sys.unlocked_cgs
            .insert(format!("{}:EV_NATIVE", entry.disc_id));
        sys.read_messages_by_disc
            .insert(entry.disc_id.clone(), BTreeSet::from([10, 11, 12]));
        sys.updated_at_unix = 2_000_000_000;

        let snap = make_snapshot(&entry.disc_id, "NATIVE_01", "Converted line", 1_900_000_000);
        Ok(NativeAdapterImport {
            system_save: Some(sys),
            slots: vec![(3, snap, entry.icon_png.clone())],
            notes: vec!["Converted 1 mock slot".into()],
        })
    }
}

#[test]
fn bundle_export_inspect_tamper_reject_and_merge_replace_import() {
    let tmp = TempDir::new("bundle");
    let src_dir = tmp.path().join("src_saves");
    let dst_dir = tmp.path().join("dst_saves");
    let bundle_path = tmp.path().join("backup.ogwsave.zip");

    let src_mgr = SaveManager::new(&src_dir);
    std::fs::create_dir_all(&src_dir).unwrap();

    let mut src_sys = SystemSave::new("ULJS-00186");
    src_sys.global_vars.insert(1, 100);
    src_sys.global_vars.insert(2, 200);
    src_sys.unlocked_cgs.insert("ULJS-00186:CG_SRC".into());
    src_sys.unlocked_bgms.insert("ULJS-00186:BGM_01".into());
    src_sys.cleared_endings.insert("END_A".into());
    src_sys
        .read_messages_by_disc
        .insert("ULJS-00186".into(), BTreeSet::from([1, 2, 3]));
    src_sys.visited_choices_by_disc.insert(
        "ULJS-00186".into(),
        BTreeMap::from([(5, BTreeSet::from([0, 1]))]),
    );
    src_sys
        .visited_flowchart_nodes_by_disc
        .insert("ULJS-00186".into(), BTreeSet::from(["N1".into()]));
    src_sys.updated_at_unix = 1_800_000_000;
    src_mgr.save_system_save(&src_sys).unwrap();

    let snap0 = make_snapshot("ULJS-00186", "S00", "From bundle 0", 1_800_000_010);
    let snap2 = make_snapshot("ULJS-00186", "S02", "From bundle 2", 1_800_000_020);
    src_mgr.save_slot(0, &snap0).unwrap();
    src_mgr.save_slot(2, &snap2).unwrap();
    std::fs::write(src_mgr.slot_thumbnail_path(0), VALID_PNG).unwrap();
    src_mgr
        .quick_save(&make_snapshot(
            "ULJS-00186",
            "QS",
            "Quick bundle",
            1_800_000_030,
        ))
        .unwrap();
    src_mgr
        .save_settings(&UserSettings {
            bgm_volume: 0.42,
            ..Default::default()
        })
        .unwrap();

    let native_file_dir = src_dir
        .join("native_imports")
        .join("psp")
        .join("ULJS00186DATA00");
    std::fs::create_dir_all(&native_file_dir).unwrap();
    std::fs::write(native_file_dir.join("DATA.BIN"), b"raw-vault-bytes").unwrap();

    let export_res = export_save_bundle(
        "ULJS-00185",
        &src_mgr,
        &bundle_path,
        &SaveBundleExportOptions {
            include_settings: true,
            include_native_vault: true,
        },
    )
    .unwrap();
    assert_eq!(export_res.series_id, "ULJS-00186");
    assert_eq!(export_res.slot_count, 2);
    assert!(export_res.has_quicksave);
    assert!(export_res.has_system_save);
    assert_eq!(export_res.native_file_count, 1);
    assert!(is_save_bundle_path(&bundle_path));

    // Also verify content-based detection on a renamed `.zip`.
    let renamed = tmp.path().join("portable_copy.zip");
    std::fs::copy(&bundle_path, &renamed).unwrap();
    assert!(is_save_bundle_path(&renamed));

    let manifest = inspect_save_bundle(&bundle_path).unwrap();
    assert_eq!(manifest.format_version, SAVE_BUNDLE_FORMAT_VERSION);
    assert_eq!(manifest.series_id, "ULJS-00186");
    assert_eq!(manifest.disc_ids, vec!["ULJS-00186"]);
    assert!(manifest.includes_settings);
    assert!(manifest.includes_native_vault);

    // Tamper with slot_00.json inside a copied bundle -> SHA-256 rejection.
    let tampered_path = tmp.path().join("tampered.ogwsave.zip");
    let mut orig_arc = ZipArchive::open_file(&bundle_path).unwrap();
    let mut writer = ZipWriter::new();
    for entry in orig_arc.entries().to_vec() {
        let mut data = orig_arc
            .read_entry_capped(&entry, 16 * 1024 * 1024)
            .unwrap();
        if entry.name == "slot_00.json" {
            data.push(b' ');
        }
        writer
            .add_file(&entry.name, &data, ZipCompression::Deflated)
            .unwrap();
    }
    writer.write_to_path(&tampered_path).unwrap();
    let tamper_err = inspect_save_bundle(&tampered_path).unwrap_err();
    assert!(
        tamper_err.contains("size mismatch") || tamper_err.contains("SHA-256 mismatch"),
        "unexpected tamper error: {tamper_err}"
    );

    // Seed destination with existing slot 0, slot 1, and older SystemSave.
    let dst_mgr = SaveManager::new(&dst_dir);
    let mut dst_sys = SystemSave::new("ULJS-00186");
    dst_sys.global_vars.insert(1, 5);
    dst_sys.global_vars.insert(3, 300);
    dst_sys.unlocked_cgs.insert("ULJS-00186:CG_DST".into());
    dst_sys.cleared_endings.insert("END_B".into());
    dst_sys
        .read_messages_by_disc
        .insert("ULJS-00186".into(), BTreeSet::from([3, 4]));
    dst_sys.visited_choices_by_disc.insert(
        "ULJS-00186".into(),
        BTreeMap::from([(5, BTreeSet::from([2]))]),
    );
    dst_sys.updated_at_unix = 1_700_000_000;
    dst_mgr.save_system_save(&dst_sys).unwrap();
    dst_mgr
        .save_slot(
            0,
            &make_snapshot("ULJS-00186", "OLD0", "Old slot 0", 1_700_000_010),
        )
        .unwrap();
    dst_mgr
        .save_slot(
            1,
            &make_snapshot("ULJS-00186", "KEEP1", "Keep slot 1", 1_700_000_020),
        )
        .unwrap();

    // Dry run must leave destination untouched and create no backups.
    let dry_res = import_save_bundle(
        &bundle_path,
        &dst_mgr,
        &SaveBundleImportOptions {
            target_series_id: None,
            mode: SaveImportMode::Merge,
            import_settings: true,
            import_native_vault: true,
            dry_run: true,
        },
    )
    .unwrap();
    assert!(dry_res.dry_run);
    assert!(dry_res.backup_dir.is_none());
    assert_eq!(dry_res.imported_slots, vec![0, 2]);
    assert!(dry_res.imported_quicksave);
    assert!(dry_res.merged_system_save);
    assert!(dry_res.imported_settings);
    assert_eq!(dry_res.imported_native_files, 1);
    assert!(!dst_dir.join("backups").exists());
    assert!(!dst_mgr.slot_path(2).exists());

    // Merge import: union-merges SystemSave, preserves slot 1, replaces slot 0 (with warning), writes backup.
    let merge_res = import_save_bundle(
        &bundle_path,
        &dst_mgr,
        &SaveBundleImportOptions {
            target_series_id: None,
            mode: SaveImportMode::Merge,
            import_settings: true,
            import_native_vault: true,
            dry_run: false,
        },
    )
    .unwrap();
    let backup_dir = merge_res
        .backup_dir
        .expect("merge import should create backup");
    assert!(backup_dir.join("slot_00.json").is_file());
    assert!(backup_dir.join("slot_01.json").is_file());
    assert!(backup_dir.join("system.json").is_file());
    assert!(!backup_dir.join("backups").exists());

    let merged_sys = dst_mgr.load_system_save().unwrap().unwrap();
    assert_eq!(merged_sys.global_vars.get(&1), Some(&100)); // incoming newer wins
    assert_eq!(merged_sys.global_vars.get(&2), Some(&200));
    assert_eq!(merged_sys.global_vars.get(&3), Some(&300));
    assert_eq!(merged_sys.unlocked_cgs.len(), 2);
    assert_eq!(merged_sys.cleared_endings.len(), 2);
    assert_eq!(
        merged_sys.read_messages_for_disc("ULJS-00186"),
        BTreeSet::from([1, 2, 3, 4])
    );
    assert_eq!(
        merged_sys.visited_choices_for_disc("ULJS-00186").get(&5),
        Some(&BTreeSet::from([0, 1, 2]))
    );
    assert!(dst_mgr.slot_path(0).is_file());
    assert!(dst_mgr.slot_path(1).is_file()); // untouched slot preserved
    assert!(dst_mgr.slot_path(2).is_file());
    assert!(dst_mgr.slot_thumbnail_path(0).is_file());
    assert_eq!(dst_mgr.load_slot(0).unwrap().script_name, "S00");
    assert!(
        merge_res.warnings.iter().any(|w| w.contains("slot 00")),
        "expected overwrite warning, got {:?}",
        merge_res.warnings
    );
    assert_eq!(
        std::fs::read(
            dst_dir
                .join("native_imports")
                .join("psp")
                .join("ULJS00186DATA00")
                .join("DATA.BIN")
        )
        .unwrap(),
        b"raw-vault-bytes"
    );
    assert!((dst_mgr.load_settings().unwrap().unwrap().bgm_volume - 0.42).abs() < 1e-5);

    // Replace import clears slot 1 and replaces system.json outright, while backing up prior backups-free state.
    let replace_res = import_save_bundle(
        &bundle_path,
        &dst_mgr,
        &SaveBundleImportOptions {
            target_series_id: None,
            mode: SaveImportMode::Replace,
            import_settings: false,
            import_native_vault: false,
            dry_run: false,
        },
    )
    .unwrap();
    let replace_backup = replace_res.backup_dir.unwrap();
    assert!(replace_backup.join("slot_01.json").is_file());
    assert!(!replace_backup.join("backups").exists());
    assert!(!dst_mgr.slot_path(1).exists());
    assert!(dst_mgr.slot_path(0).is_file());
    assert!(dst_mgr.slot_path(2).is_file());
    let replaced_sys = dst_mgr.load_system_save().unwrap().unwrap();
    assert!(!replaced_sys.unlocked_cgs.contains("ULJS-00186:CG_DST"));
    assert_eq!(replaced_sys.global_vars.get(&3), None);

    // Verify summary & local listing.
    let summary = summarize_series_saves("ULJS-00186", &dst_mgr);
    assert_eq!(summary.slot_count, 2);
    assert!(summary.has_quicksave);
    assert!(summary.has_system_save);
    assert!(summary.has_settings);
    assert_eq!(summary.read_message_count, 3);
    assert_eq!(summary.unlocked_cg_count, 1);
    assert_eq!(summary.unlocked_bgm_count, 1);
    assert_eq!(summary.cleared_ending_count, 1);

    let list = list_local_series_saves(Some(tmp.path()));
    assert!(list.iter().any(|s| s.series_id == "dst_saves"));
}

#[test]
fn merge_system_saves_preserves_existing_globals_when_existing_is_newer() {
    let mut existing = SystemSave::new("ULJS-00358");
    existing.updated_at_unix = 2_000_000_000;
    existing.global_vars.insert(1, 11);
    existing.global_vars.insert(2, 22);
    existing.last_disc_id = Some("ULJS-00358".into());

    let mut incoming = SystemSave::new("ULJS-00358");
    incoming.updated_at_unix = 1_500_000_000;
    incoming.global_vars.insert(1, 999);
    incoming.global_vars.insert(3, 33);
    incoming.last_disc_id = Some("NPJH-50568".into());

    let merged = merge_system_saves(&existing, &incoming, "ULJS-00358");
    assert_eq!(merged.global_vars.get(&1), Some(&11));
    assert_eq!(merged.global_vars.get(&2), Some(&22));
    assert_eq!(merged.global_vars.get(&3), Some(&33));
    assert_eq!(merged.last_disc_id.as_deref(), Some("ULJS-00358"));
}

#[test]
fn inspects_psp_ps3_and_vita_native_saves_and_encryption_states() {
    let tmp = TempDir::new("native_inspect");

    // 1. Decrypted PSP save (no SAVEDATA_PARAMS).
    let psp_dec = create_synthetic_psp_save(
        tmp.path(),
        "ULJS00186DATA00",
        "Slot 01",
        None,
        b"plain-save-data",
    );
    let entry = inspect_native_save_dir(&psp_dec).unwrap();
    assert_eq!(entry.platform, NativeSavePlatform::Psp);
    assert_eq!(entry.disc_id, "ULJS-00186");
    assert_eq!(entry.series_id, "ULJS-00186");
    assert_eq!(entry.encryption, NativeEncryptionStatus::Decrypted);
    assert!(!entry.is_media_install);
    assert!(!entry.is_system_save);
    assert_eq!(entry.icon_png.as_deref(), Some(VALID_PNG));
    assert_eq!(entry.payload_files.len(), 1);
    assert_eq!(entry.payload_files[0].relative_path, "DATA.BIN");
    assert_eq!(
        entry.adapter_fidelity,
        ConversionFidelity::MetadataAndRawArchive
    );

    // 2. PSP Kirk-encrypted via SAVEDATA_PARAMS flag byte.
    let mut enc_params = vec![0u8; 128];
    enc_params[0] = 0x01;
    let psp_enc = create_synthetic_psp_save(
        tmp.path(),
        "ULJS00186DATA01",
        "Slot 02",
        Some(enc_params),
        b"encrypted-bytes",
    );
    let enc_entry = inspect_native_save_dir(&psp_enc).unwrap();
    assert_eq!(
        enc_entry.encryption,
        NativeEncryptionStatus::PspKirkEncrypted
    );
    assert!(enc_entry.encryption.remediation_hint().is_some());

    // 3. PSP Kirk-encrypted via PPSSPP EncryptSave hint.
    let hinted = inspect_native_save_dir_with_encrypt_hint(&psp_dec, Some(true)).unwrap();
    assert_eq!(hinted.encryption, NativeEncryptionStatus::PspKirkEncrypted);

    // 4. PSP media-install vs system save.
    let psp_install = create_synthetic_psp_save(
        tmp.path(),
        "ULJS00186DAT",
        "Install Data",
        None,
        b"install-blob",
    );
    let install_entry = inspect_native_save_dir(&psp_install).unwrap();
    assert!(install_entry.is_media_install);
    assert!(!install_entry.is_system_save);

    let psp_sys =
        create_synthetic_psp_save(tmp.path(), "ULJS00186SYS", "System Data", None, b"sys-blob");
    let sys_entry = inspect_native_save_dir(&psp_sys).unwrap();
    assert!(!sys_entry.is_media_install);
    assert!(sys_entry.is_system_save);

    // 5. PS3 save with PARAM.PFD -> Ps3PfdProtected.
    let ps3_dir = tmp.path().join("BLJS10238-SAVE01");
    std::fs::create_dir_all(&ps3_dir).unwrap();
    write_param_sfo(
        &ps3_dir.join("PARAM.SFO"),
        &[
            ("CATEGORY", SfoValue::String("SD".into())),
            ("TITLE_ID", SfoValue::String("BLJS10238".into())),
            ("SUB_TITLE", SfoValue::String("Save 1".into())),
            ("DETAIL", SfoValue::String("Prologue".into())),
        ],
    );
    std::fs::write(ps3_dir.join("PARAM.PFD"), b"pfd").unwrap();
    std::fs::write(ps3_dir.join("DATA.DAT"), b"ps3-payload").unwrap();
    let ps3_entry = inspect_native_save_dir(&ps3_dir).unwrap();
    assert_eq!(ps3_entry.platform, NativeSavePlatform::Ps3);
    assert_eq!(ps3_entry.disc_id, "BLJS-10238");
    assert_eq!(ps3_entry.series_id, "BLJS-10238");
    assert_eq!(
        ps3_entry.encryption,
        NativeEncryptionStatus::Ps3PfdProtected
    );
    assert_eq!(ps3_entry.payload_files.len(), 1);
    assert_eq!(ps3_entry.payload_files[0].relative_path, "DATA.DAT");

    // 6. PS Vita save with sce_sys/param.sfo + sce_sys/icon0.png + sce_pfs -> VitaPfsEncrypted.
    let vita_dir = tmp.path().join("PCSG00123");
    std::fs::create_dir_all(vita_dir.join("sce_sys")).unwrap();
    std::fs::create_dir_all(vita_dir.join("sce_pfs")).unwrap();
    write_param_sfo(
        &vita_dir.join("sce_sys").join("param.sfo"),
        &[
            ("TITLE_ID", SfoValue::String("PCSG00123".into())),
            ("TITLE", SfoValue::String("Vita VN".into())),
        ],
    );
    std::fs::write(vita_dir.join("sce_sys").join("icon0.png"), VALID_PNG).unwrap();
    std::fs::write(vita_dir.join("save0.dat"), b"vita-payload").unwrap();
    let vita_entry = inspect_native_save_dir(&vita_dir).unwrap();
    assert_eq!(vita_entry.platform, NativeSavePlatform::Vita);
    assert_eq!(vita_entry.disc_id, "PCSG-00123");
    assert_eq!(
        vita_entry.encryption,
        NativeEncryptionStatus::VitaPfsEncrypted
    );
    assert_eq!(vita_entry.icon_png.as_deref(), Some(VALID_PNG));
    assert_eq!(vita_entry.payload_files.len(), 1);
    assert_eq!(vita_entry.payload_files[0].relative_path, "save0.dat");

    // Verify scan_emulator_saves filters media installs by default and deduplicates.
    let scanned = scan_emulator_saves(
        Some("ULJS-00185"),
        &[tmp.path().to_path_buf(), tmp.path().to_path_buf()],
        false,
    );
    assert_eq!(scanned.len(), 3);
    assert!(scanned.iter().all(|e| !e.is_media_install));

    let scanned_all = scan_emulator_saves(Some("ULJS-00186"), &[tmp.path().to_path_buf()], true);
    assert_eq!(scanned_all.len(), 4);
}

#[test]
fn parses_ppsspp_ini_and_vita3k_config_paths() {
    let ini_true = "
# EncryptSave = False
[General]
; EncryptSave = False
EncryptSave = True # inline comment
";
    assert_eq!(parse_ppsspp_encrypt_save_ini(ini_true), Some(true));

    let ini_false = "
[General]
encryptsave = false
";
    assert_eq!(parse_ppsspp_encrypt_save_ini(ini_false), Some(false));
    assert_eq!(
        parse_ppsspp_encrypt_save_ini("[General]\nFoo = Bar\n"),
        None
    );

    let vita_yaml = r#"
# pref-path: /ignored/comment
vita_fs_path: "/opt/vita3k/fs"
pref-path: '/home/user/.local/share/Vita3K'
pref_path: C:\Vita3K\data # trailing comment
"#;
    let parsed = parse_vita3k_config_paths(vita_yaml);
    assert_eq!(
        parsed,
        vec![
            PathBuf::from("/opt/vita3k/fs"),
            PathBuf::from("/home/user/.local/share/Vita3K"),
            PathBuf::from(r"C:\Vita3K\data"),
        ]
    );
}

#[test]
fn native_vault_import_push_roundtrip_and_mock_full_adapter() {
    let tmp = TempDir::new("vault_push");
    let emu_root = tmp.path().join("emu_psp");
    let savedata_root = emu_root.join("PSP").join("SAVEDATA");
    let system_dir = emu_root.join("PSP").join("SYSTEM");
    std::fs::create_dir_all(&savedata_root).unwrap();
    std::fs::create_dir_all(&system_dir).unwrap();
    std::fs::write(
        system_dir.join("ppsspp.ini"),
        "[General]\nEncryptSave = False\n",
    )
    .unwrap();

    let native_dir = create_synthetic_psp_save(
        &savedata_root,
        "ULJS00186DATA00",
        "Imported Save",
        None,
        b"payload-v1",
    );
    let install_dir = create_synthetic_psp_save(
        &savedata_root,
        "ULJS00186DAT",
        "Media Install",
        None,
        b"install",
    );

    let save_mgr = SaveManager::new(tmp.path().join("ogw_saves"));

    // Media install folders must be rejected.
    assert!(
        import_native_save_dir(&install_dir, &save_mgr, &NativeImportOptions::default()).is_err()
    );

    // Dry run with mock full-fidelity adapter must write nothing.
    let mut registry = NativeSaveAdapterRegistry::new();
    registry.register(Box::new(MockFullAdapter {
        series_id: "ULJS-00186".into(),
    }));
    let dry = import_native_save_dir_with_registry(
        &native_dir,
        &save_mgr,
        &NativeImportOptions {
            target_series_id: None,
            mode: SaveImportMode::Merge,
            dry_run: true,
        },
        &registry,
    )
    .unwrap();
    assert!(dry.dry_run);
    assert!(dry.vaulted_dir.is_none());
    assert!(dry.merged_system_save);
    assert_eq!(dry.converted_slots, vec![3]);
    assert!(!save_mgr.save_dir().exists());

    // Seed existing SystemSave to verify union-merge + pre-import backup.
    let mut existing_sys = SystemSave::new("ULJS-00186");
    existing_sys.unlocked_cgs.insert("ULJS-00186:EV_OLD".into());
    existing_sys.updated_at_unix = 1_600_000_000;
    save_mgr.save_system_save(&existing_sys).unwrap();

    let imported = import_native_save_dir_with_registry(
        &native_dir,
        &save_mgr,
        &NativeImportOptions::default(),
        &registry,
    )
    .unwrap();
    assert!(imported.merged_system_save);
    assert_eq!(imported.converted_slots, vec![3]);
    assert!(imported.backup_dir.is_some());
    assert_eq!(imported.entry.adapter_fidelity, ConversionFidelity::Full);
    let vaulted_dir = imported.vaulted_dir.unwrap();
    assert!(vaulted_dir.join("DATA.BIN").is_file());

    let merged_sys = save_mgr.load_system_save().unwrap().unwrap();
    assert_eq!(merged_sys.global_vars.get(&7), Some(&99));
    assert!(merged_sys.unlocked_cgs.contains("ULJS-00186:EV_OLD"));
    assert!(merged_sys.unlocked_cgs.contains("ULJS-00186:EV_NATIVE"));
    assert_eq!(
        merged_sys.read_messages_for_disc("ULJS-00186"),
        BTreeSet::from([10, 11, 12])
    );
    assert_eq!(save_mgr.load_slot(3).unwrap().script_name, "NATIVE_01");
    assert_eq!(
        std::fs::read(save_mgr.slot_thumbnail_path(3)).unwrap(),
        VALID_PNG
    );

    let vaulted_list = list_vaulted_native_saves(&save_mgr);
    assert_eq!(vaulted_list.len(), 1);
    assert_eq!(vaulted_list[0].platform, NativeSavePlatform::Psp);
    assert_eq!(vaulted_list[0].folder_name, "ULJS00186DATA00");

    // Mutate emulator copy, dry-run push, then real push with pre-push backup verification.
    std::fs::write(native_dir.join("DATA.BIN"), b"emulator-copy-old").unwrap();

    let dry_push = push_native_save_to_emulator(
        &save_mgr,
        NativeSavePlatform::Psp,
        Some(&emu_root),
        Some("ULJS00186DATA00"),
        true,
    )
    .unwrap();
    assert!(dry_push.dry_run);
    assert!(dry_push.backup_dirs.is_empty());
    assert_eq!(
        std::fs::read(native_dir.join("DATA.BIN")).unwrap(),
        b"emulator-copy-old"
    );

    let push_res = push_native_save_to_emulator(
        &save_mgr,
        NativeSavePlatform::Psp,
        Some(&emu_root),
        Some("ULJS00186DATA00"),
        false,
    )
    .unwrap();
    assert_eq!(push_res.destination_root, savedata_root);
    assert_eq!(push_res.pushed_folders, vec![native_dir.clone()]);
    assert_eq!(push_res.backup_dirs.len(), 1);
    assert_eq!(
        std::fs::read(push_res.backup_dirs[0].join("DATA.BIN")).unwrap(),
        b"emulator-copy-old"
    );
    assert_eq!(
        std::fs::read(native_dir.join("DATA.BIN")).unwrap(),
        b"payload-v1"
    );
}
