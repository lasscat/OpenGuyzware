use std::time::{SystemTime, UNIX_EPOCH};

use ogw_vfs::MountedVfs;

use crate::{DiagnosticCategory, NullAudioBackend, RuntimeBlock, SaveSnapshot, SceneRuntime};

use super::crawler::{crawl_script_with_branches, parse_offscreen_sprite_slot, AuditTarget};
use super::rules::FindingAccumulator;
use super::*;

fn sample_finding(
    disc_id: &str,
    severity: AuditSeverity,
    category: DiagnosticCategory,
    code: &str,
    message: &str,
) -> BugFinding {
    let mut acc = FindingAccumulator::new(disc_id, Some("Test Game"), "Gen2_0");
    acc.record_synthetic(
        severity,
        category,
        code,
        message,
        FindingLocation {
            script_id: 1,
            script_stem: "TEST_001".into(),
            pc: 42,
            choice_path: vec![0, 1],
        },
        vec!["1:40 OP 1002".into(), "1:42 OP 1002".into()],
    );
    acc.into_findings(&AuditConfig {
        min_severity: AuditSeverity::Info,
        ..Default::default()
    })
    .pop()
    .unwrap()
}

#[test]
fn groups_systemic_asset_and_opcode_findings_deterministically() {
    let mut acc = FindingAccumulator::new("ULJS-00358", Some("Oreimo"), "Gen2_0");
    for (pc, voice_id) in [(10, 42), (20, 43), (30, 99)] {
        acc.record_synthetic(
            AuditSeverity::Error,
            DiagnosticCategory::Audio,
            "missing_asset",
            &format!("Voice {voice_id} missing in /Users/alice/roms/game.iso"),
            FindingLocation {
                script_id: 1,
                script_stem: "AKYO_0000A".into(),
                pc,
                choice_path: vec![],
            },
            vec![],
        );
    }
    acc.record_synthetic(
        AuditSeverity::Warn,
        DiagnosticCategory::Vm,
        "unhandled_op",
        "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
        FindingLocation {
            script_id: 0,
            script_stem: "AASTARTPOINT".into(),
            pc: 2,
            choice_path: vec![],
        },
        vec![],
    );
    acc.record_synthetic(
        AuditSeverity::Warn,
        DiagnosticCategory::Vm,
        "unhandled_op",
        "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
        FindingLocation {
            script_id: 2,
            script_stem: "AKYO_0010A".into(),
            pc: 15,
            choice_path: vec![],
        },
        vec![],
    );

    let findings = acc.into_findings(&AuditConfig::default());
    assert_eq!(findings.len(), 2);
    // Error comes before Warn.
    assert_eq!(findings[0].code, "missing_asset");
    assert_eq!(findings[0].occurrences, 3);
    assert!(!findings[0].summary.contains("/Users/alice"));
    assert!(findings[0].summary.contains("<local-path>"));
    assert_eq!(findings[1].code, "unhandled_op");
    assert_eq!(findings[1].occurrences, 2);
    assert_eq!(
        findings[1].affected_scripts,
        vec!["AASTARTPOINT", "AKYO_0010A"]
    );

    // Key is deterministic across runs.
    let key_again = compute_bug_key(
        "ULJS-00358",
        DiagnosticCategory::Vm,
        "unhandled_op",
        &findings[1].normalized_signature,
    );
    assert_eq!(findings[1].bug_key, key_again);
}

#[test]
fn issue_body_embeds_extractable_bug_key_and_redacts_paths() {
    let finding = sample_finding(
        "ULJS-00459",
        AuditSeverity::Error,
        DiagnosticCategory::Asset,
        "missing_asset",
        "Failed to open /Volumes/SSD0/secret/game.iso texture #12",
    );
    let body = format_finding_issue_body(&finding);
    assert_eq!(
        extract_bug_key_from_issue_body(&body),
        Some(finding.bug_key.as_str())
    );
    assert!(!body.contains("/Volumes/SSD0"));
    assert!(body.contains("<local-path>"));
    assert!(body.contains("ogw-cli -- diagnose <path-to-iso> --script TEST_001"));
}

#[test]
fn plan_issue_sync_deduplicates_filters_and_caps() {
    let f_err = sample_finding(
        "ULJS-00358",
        AuditSeverity::Error,
        DiagnosticCategory::Vm,
        "stuck_loop",
        "Scene stuck",
    );
    let f_op = sample_finding(
        "ULJS-00358",
        AuditSeverity::Warn,
        DiagnosticCategory::Vm,
        "unhandled_op",
        "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
    );
    let f_blank = sample_finding(
        "ULJS-00358",
        AuditSeverity::Warn,
        DiagnosticCategory::Render,
        "blank_dialogue",
        "Dialogue without a visible background or CG",
    );
    let f_extra = sample_finding(
        "ULJS-00459",
        AuditSeverity::Error,
        DiagnosticCategory::Audio,
        "missing_asset",
        "BGM 9 missing",
    );

    let existing = vec![ExistingIssue {
        number: 12,
        title: f_op.title.clone(),
        state: "OPEN".into(),
        bug_key: Some(f_op.bug_key.clone()),
    }];

    let opts = IssueSyncOptions {
        max_issues: 1,
        ..Default::default()
    };
    let plan = plan_issue_sync(
        &[
            f_err.clone(),
            f_op.clone(),
            f_blank.clone(),
            f_extra.clone(),
        ],
        &existing,
        &opts,
    );
    assert_eq!(plan.len(), 4);
    assert!(matches!(plan[0].decision, IssueSyncDecision::Create { .. }));
    assert_eq!(
        plan[1].decision,
        IssueSyncDecision::SkipDuplicate {
            issue_number: 12,
            state: "OPEN".into()
        }
    );
    assert!(matches!(
        plan[2].decision,
        IssueSyncDecision::SkipFiltered { .. }
    ));
    assert_eq!(plan[3].decision, IssueSyncDecision::SkipCapped);
}

#[test]
fn discover_game_sources_scans_isos_and_notes_archives() {
    let root = std::env::temp_dir().join(format!(
        "ogw-audit-discover-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("game_a.iso"), b"iso").unwrap();
    std::fs::write(root.join("game_b.7z"), b"7z").unwrap();
    let umd_dir = root.join("extracted_game");
    std::fs::create_dir_all(umd_dir.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(umd_dir.join("PSP_GAME/PARAM.SFO"), b"sfo").unwrap();

    let found = discover_game_sources(&root).unwrap();
    assert_eq!(found.sources.len(), 2);
    assert_eq!(found.skipped_archives, vec!["game_b.7z"]);

    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn sanitize_redacts_windows_and_unix_paths() {
    let s = sanitize_for_issue(
        r#"Error reading C:\Users\bob\roms\game.iso and /Users/bob/Desktop/test.iso"#,
    );
    assert!(!s.contains("bob"));
    assert_eq!(s, "Error reading <local-path> and <local-path>");
}

#[test]
fn issue_body_embeds_screenshot_when_url_supplied() {
    let mut finding = sample_finding(
        "ULJS-00358",
        AuditSeverity::Warn,
        DiagnosticCategory::Portrait,
        "offscreen_portrait",
        "Live2D #1 offscreen_portrait at (900, 10) scale (1, 1)",
    );
    finding.screenshot_path = Some("screenshots/ULJS-00358_deadbeef.png".into());
    let url = "https://github.com/lasscat/OpenGuyzware/releases/download/audit-screenshots/ULJS-00358_deadbeef.png";
    let body = format_finding_issue_body_with_image(&finding, Some(url));
    assert!(body.contains("### Screenshot"));
    assert!(body.contains(&format!(
        "![Audit screenshot (ULJS-00358 — offscreen_portrait)]({url})"
    )));
    assert_eq!(
        extract_bug_key_from_issue_body(&body),
        Some(finding.bug_key.as_str())
    );
}

#[test]
fn finding_supports_screenshot_excludes_non_scene_findings() {
    let scene_loc = FindingLocation {
        script_id: 1,
        script_stem: "AKYO_0000A".into(),
        pc: 12,
        choice_path: vec![],
    };
    let flowchart_loc = FindingLocation {
        script_id: 0,
        script_stem: "<flowchart>".into(),
        pc: 0,
        choice_path: vec![],
    };
    assert!(finding_supports_screenshot(
        DiagnosticCategory::Portrait,
        "offscreen_portrait",
        &scene_loc
    ));
    assert!(!finding_supports_screenshot(
        DiagnosticCategory::Subsystem,
        "flowchart_empty",
        &flowchart_loc
    ));
    assert!(!finding_supports_screenshot(
        DiagnosticCategory::Vm,
        "script_load_error",
        &scene_loc
    ));
    assert_eq!(
        screenshot_filename("ULJS-00358/D1", "0123456789abcdef"),
        "ULJS-00358_D1_0123456789abcdef.png"
    );
}

#[test]
fn groups_named_missing_assets_into_one_systemic_finding() {
    let mut acc = FindingAccumulator::new("ULJS-00371", Some("Tsuisou"), "Gen2_0b");
    for mot in ["微笑", "笑い", "通常", "驚き"] {
        acc.record_synthetic(
            AuditSeverity::Warn,
            DiagnosticCategory::Portrait,
            "missing_asset",
            &format!(".funi motion {mot} not found"),
            FindingLocation {
                script_id: 1,
                script_stem: "A01_0010".into(),
                pc: 10,
                choice_path: vec![],
            },
            vec![],
        );
    }
    let findings = acc.into_findings(&AuditConfig::default());
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].occurrences, 4);
    assert_eq!(
        findings[0].normalized_signature,
        ".funi motion <NAME> not found"
    );
    assert_eq!(findings[0].sample_messages.len(), 4);
}

#[test]
fn debug_menu_self_loop_steps_through_options_while_gameplay_flags_stuck_loop() {
    let unique = format!(
        "ogw_audit_debug_menu_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00358|0000000000000000|0001|G             |",
    )
    .unwrap();
    let make_choice = |target0: u32, target1: u32| -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&2u32.to_le_bytes());
        for (t, label) in [(target0, "A"), (target1, "B")] {
            p.extend_from_slice(&t.to_le_bytes());
            let units: Vec<u16> = label.encode_utf16().collect();
            p.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                p.extend_from_slice(&u.to_le_bytes());
            }
            p.extend_from_slice(&0u32.to_le_bytes()); // no cond
        }
        p.extend_from_slice(&0u32.to_le_bytes()); // no cancel
        p
    };
    let pack_obj = |insns: &[(u16, &[u8])]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x30u32.to_le_bytes());
        let mut ts = [0u16; 20];
        for (i, u) in "2011/01/01".encode_utf16().enumerate() {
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
    let build_gpda = |entries: &[(&str, &[u8])]| -> Vec<u8> {
        let mut names = Vec::new();
        let mut offs = Vec::new();
        for (name, _) in entries {
            offs.push(names.len());
            names.extend_from_slice(&(name.len() as u32).to_le_bytes());
            names.extend_from_slice(name.as_bytes());
        }
        let tbl_sz = 16 + entries.len() * 16;
        let name_base = tbl_sz;
        let mut data_off = (name_base + names.len()).div_ceil(2048) * 2048;
        let mut data_offs = Vec::new();
        for (_, b) in entries {
            data_offs.push(data_off);
            data_off += b.len().div_ceil(2048) * 2048;
        }
        let mut out = vec![0u8; data_off.max(2048)];
        let out_len = out.len() as u32;
        out[..4].copy_from_slice(b"GPDA");
        out[4..8].copy_from_slice(&out_len.to_le_bytes());
        out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        for (i, (name, b)) in entries.iter().enumerate() {
            let e = 16 + i * 16;
            out[e..e + 4].copy_from_slice(&(data_offs[i] as u32).to_le_bytes());
            out[e + 8..e + 12].copy_from_slice(&(b.len() as u32).to_le_bytes());
            out[e + 12..e + 16].copy_from_slice(&((name_base + offs[i]) as u32).to_le_bytes());
            out[data_offs[i]..data_offs[i] + b.len()].copy_from_slice(b);
            let _ = name;
        }
        out[name_base..name_base + names.len()].copy_from_slice(&names);
        out
    };
    let obj_debug = pack_obj(&[(105, &make_choice(0, 1)), (705, &[0; 4])]);
    let obj_play = pack_obj(&[(103, &make_choice(0, 1)), (705, &[0; 4])]);
    let empty_vp = build_gpda(&[]);
    let mut res = vec![0u8; 32768];
    res[2048..2048 + obj_debug.len()].copy_from_slice(&obj_debug);
    res[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
    res[10240..10240 + obj_play.len()].copy_from_slice(&obj_play);
    res[14336..14336 + empty_vp.len()].copy_from_slice(&empty_vp);
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &res).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"CPK ").unwrap();
    let sm = format!(
        "resource.dat 0 32768 0 0 1 \r\n\
         \tscript.dat 2048 16384 0 0 1 \r\n\
         \t\tDBG.dat 2048 8192 0 0 2 \r\n\
         \t\t\tDBG.dat 2048 8192 0 0 2 \r\n\
         \t\t\t\tDBG.obj.gz 2048 {} 0 \r\n\
         \t\t\t\tDBG.dat.gz 6144 {} 0 \r\n\
         \t\tPLAY.dat 10240 8192 0 0 2 \r\n\
         \t\t\tPLAY.dat 10240 8192 0 0 2 \r\n\
         \t\t\t\tPLAY.obj.gz 10240 {} 0 \r\n\
         \t\t\t\tPLAY.dat.gz 14336 {} 0 \r\n",
        obj_debug.len(),
        empty_vp.len(),
        obj_play.len(),
        empty_vp.len()
    );
    let text_gpda = build_gpda(&[("scriptname.txt.gz", b"DBG.txt\r\nPLAY.txt\r\n")]);
    let mut z1 = Vec::new();
    z1.extend_from_slice(&2u32.to_le_bytes());
    z1.extend_from_slice(&2u32.to_le_bytes());
    z1.extend_from_slice(&2u32.to_le_bytes());
    let z2 = 0u32.to_le_bytes().to_vec();
    let z3 = 0u32.to_le_bytes().to_vec();
    let script_gpda = build_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
    let first = build_gpda(&[
        ("seekmap.dat", sm.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();

    let run_script = |stem: &str| {
        let vfs = MountedVfs::open(&root).unwrap();
        let mut rt = SceneRuntime::open(vfs, Some(stem)).unwrap();
        struct Wrap<'a>(&'a mut SceneRuntime);
        impl AuditTarget for Wrap<'_> {
            fn runtime(&self) -> &SceneRuntime {
                self.0
            }
            fn runtime_mut(&mut self) -> &mut SceneRuntime {
                self.0
            }
            fn capture_png(&mut self) -> Option<Vec<u8>> {
                None
            }
        }
        let mut acc = FindingAccumulator::new("ULJS-00358", None, "Gen2_0");
        let mut audio = NullAudioBackend::default();
        let mut cursor = 0usize;
        let mut checked = false;
        let mut ok = true;
        let cfg = AuditConfig {
            steps_per_script: 25,
            stuck_threshold: 5,
            branch_choices: false,
            ..Default::default()
        };
        crawl_script_with_branches(
            &mut Wrap(&mut rt),
            &cfg,
            &mut audio,
            &mut cursor,
            &mut acc,
            &mut checked,
            &mut ok,
            None,
        );
        acc.into_findings(&cfg)
    };
    assert!(run_script("DBG").iter().all(|f| f.code != "stuck_loop"));
    assert!(run_script("PLAY").iter().any(|f| f.code == "stuck_loop"));

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn debug_menu_and_dev_test_loop_classifiers_stay_scoped() {
    assert!(is_debug_menu_script("AASTARTPOINT"));
    assert!(is_debug_menu_script("StartPoint"));
    assert!(is_debug_menu_script("A00_00AA0"));
    assert!(is_debug_menu_script("ZZ_0003"));
    assert!(!is_debug_menu_script("_0021min9"));
    assert!(!is_debug_menu_script("s_a057ess0"));

    assert!(is_dev_test_loop_script(
        ogw_vfs::EngineGeneration::Gen2_2,
        "ZZ_0005"
    ));
    assert!(!is_dev_test_loop_script(
        ogw_vfs::EngineGeneration::Gen2_2,
        "A_K01_01"
    ));
    assert!(!is_dev_test_loop_script(
        ogw_vfs::EngineGeneration::Gen1_1,
        "ZZ_0005"
    ));
}

#[test]
fn gag_choice_loop_tries_next_enabled_option_to_escape() {
    let unique = format!(
        "ogw_audit_gag_choice_test_{}_{}",
        std::process::id(),
        SaveSnapshot::now_unix()
    );
    let root = std::env::temp_dir().join(&unique);
    std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
    std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
    std::fs::write(
        root.join("UMD_DATA.BIN"),
        b"ULJS-00358|0000000000000000|0001|G             |",
    )
    .unwrap();
    let make_choice = |target0: u32, target1: u32| -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&2u32.to_le_bytes());
        for (t, label) in [(target0, "Loop"), (target1, "Proceed")] {
            p.extend_from_slice(&t.to_le_bytes());
            let units: Vec<u16> = label.encode_utf16().collect();
            p.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                p.extend_from_slice(&u.to_le_bytes());
            }
            p.extend_from_slice(&0u32.to_le_bytes());
        }
        p.extend_from_slice(&0u32.to_le_bytes());
        p
    };
    let pack_obj = |insns: &[(u16, &[u8])]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
        out.extend_from_slice(&0x30u32.to_le_bytes());
        out.resize(0x30, 0);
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
    let build_gpda = |entries: &[(&str, &[u8])]| -> Vec<u8> {
        let mut names = Vec::new();
        let mut offs = Vec::new();
        for (name, _) in entries {
            offs.push(names.len());
            names.extend_from_slice(&(name.len() as u32).to_le_bytes());
            names.extend_from_slice(name.as_bytes());
        }
        let tbl_sz = 16 + entries.len() * 16;
        let name_base = tbl_sz;
        let mut data_off = (name_base + names.len()).div_ceil(2048) * 2048;
        let mut data_offs = Vec::new();
        for (_, b) in entries {
            data_offs.push(data_off);
            data_off += b.len().div_ceil(2048) * 2048;
        }
        let mut out = vec![0u8; data_off.max(2048)];
        let out_len = out.len() as u32;
        out[..4].copy_from_slice(b"GPDA");
        out[4..8].copy_from_slice(&out_len.to_le_bytes());
        out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
        for (i, (_, b)) in entries.iter().enumerate() {
            let e = 16 + i * 16;
            out[e..e + 4].copy_from_slice(&(data_offs[i] as u32).to_le_bytes());
            out[e + 8..e + 12].copy_from_slice(&(b.len() as u32).to_le_bytes());
            out[e + 12..e + 16].copy_from_slice(&((name_base + offs[i]) as u32).to_le_bytes());
            out[data_offs[i]..data_offs[i] + b.len()].copy_from_slice(b);
        }
        out[name_base..name_base + names.len()].copy_from_slice(&names);
        out
    };
    // Option 0 shows gag dialogue then jumps back to PC 0; option 1 halts cleanly at PC 3.
    let make_dlg = |txt: &str| -> Vec<u8> {
        let mut p = Vec::new();
        p.push(0); // Gen 2.0 leading wait flag
        p.extend_from_slice(&(-1i16).to_le_bytes());
        p.extend_from_slice(&(-1i16).to_le_bytes());
        let units: Vec<u16> = txt.encode_utf16().collect();
        p.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            p.extend_from_slice(&u.to_le_bytes());
        }
        p
    };
    let gag_dlg = make_dlg("Nope!");
    let choice_pay = make_choice(1, 3);
    let jump_pay = 0u32.to_le_bytes();
    let obj = pack_obj(&[
        (103, &choice_pay),
        (100, &gag_dlg),
        (702, &jump_pay),
        (705, &[0; 4]),
    ]);
    let empty_vp = build_gpda(&[]);
    let mut res = vec![0u8; 16384];
    res[2048..2048 + obj.len()].copy_from_slice(&obj);
    res[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
    std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &res).unwrap();
    std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"CPK ").unwrap();
    let sm = format!(
        "resource.dat 0 16384 0 0 1 \r\n\
         \tscript.dat 2048 8192 0 0 1 \r\n\
         \t\tGAG.dat 2048 8192 0 0 2 \r\n\
         \t\t\tGAG.dat 2048 8192 0 0 2 \r\n\
         \t\t\t\tGAG.obj.gz 2048 {} 0 \r\n\
         \t\t\t\tGAG.dat.gz 6144 {} 0 \r\n",
        obj.len(),
        empty_vp.len()
    );
    let text_gpda = build_gpda(&[("scriptname.txt.gz", b"GAG.txt\r\n")]);
    let z1 = [1u32, 1]
        .into_iter()
        .flat_map(|v| v.to_le_bytes())
        .collect::<Vec<_>>();
    let script_gpda = build_gpda(&[
        ("zz1.tmp", &z1),
        ("zz2.tmp", &0u32.to_le_bytes()),
        ("zz3.tmp", &0u32.to_le_bytes()),
    ]);
    let first = build_gpda(&[
        ("seekmap.dat", sm.as_bytes()),
        ("text.dat", &text_gpda),
        ("script.dat", &script_gpda),
    ]);
    std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();

    let vfs = MountedVfs::open(&root).unwrap();
    let mut rt = SceneRuntime::open(vfs, Some("GAG")).unwrap();
    struct Wrap<'a>(&'a mut SceneRuntime);
    impl AuditTarget for Wrap<'_> {
        fn runtime(&self) -> &SceneRuntime {
            self.0
        }
        fn runtime_mut(&mut self) -> &mut SceneRuntime {
            self.0
        }
        fn capture_png(&mut self) -> Option<Vec<u8>> {
            None
        }
    }
    let mut acc = FindingAccumulator::new("ULJS-00358", None, "Gen2_0");
    let mut audio = NullAudioBackend::default();
    let mut cursor = 0usize;
    let mut checked = false;
    let mut ok = true;
    let cfg = AuditConfig {
        steps_per_script: 40,
        stuck_threshold: 5,
        branch_choices: false,
        ..Default::default()
    };
    crawl_script_with_branches(
        &mut Wrap(&mut rt),
        &cfg,
        &mut audio,
        &mut cursor,
        &mut acc,
        &mut checked,
        &mut ok,
        None,
    );
    let findings = acc.into_findings(&cfg);
    assert!(findings.iter().all(|f| f.code != "infinite_cycle"));
    assert_eq!(*rt.block(), RuntimeBlock::Halted);

    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn deferred_offscreen_sprite_slot_parser_and_cleanup() {
    assert_eq!(
        parse_offscreen_sprite_slot("Sprite #2 offscreen_portrait at (736, 0) scale (1, 1)"),
        Some(2)
    );
    assert_eq!(
        parse_offscreen_sprite_slot("Live2D #1 offscreen_portrait at (900, 10) scale (1, 1)"),
        None
    );
}
