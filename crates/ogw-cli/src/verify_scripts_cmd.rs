use std::collections::BTreeSet;
use std::path::PathBuf;

use ogw_engine::VfsScriptHost;
use ogw_script::{
    Ano3dScript, AnoKeyTable, AnoMapTable, AnoMesTable, AnoScript, AnoUvTable, BtdTopicTable,
    IrScript, ObjOperands, SsbScript, YakusokuMapTable,
};
use ogw_vfs::{CpkArchive, EngineGeneration, MountedVfs};

pub(crate) fn cmd_verify_scripts(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying scripts for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_scripts_on_vfs(&mut vfs)?;
    Ok(())
}

pub(crate) fn verify_scripts_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().is_loose_filesystem {
        return verify_gen10_scripts_on_vfs(vfs);
    }
    if vfs.features().generation == EngineGeneration::CpkAno {
        return verify_cpk_ano_scripts_on_vfs(vfs);
    }
    if vfs.features().generation == EngineGeneration::CpkSsb {
        return verify_cpk_ssb_scripts_on_vfs(vfs);
    }
    let mut host = VfsScriptHost::open(vfs)?;
    let script_count = host.resolved_scripts().len();
    let tables = host.tables().clone();

    // 1. Report environment config & text tables
    if let Some(ref env) = tables.envpsp {
        println!(
            "  [OK] envpsp.dat parsed (ver={}, active_id={}, disc_flags={:?}, install_msgs={}, ui_strings={})",
            env.version,
            env.active_disc_id(),
            env.disc_flags,
            env.install_messages.len(),
            env.ui_strings.len()
        );
    } else if let Some(ref f1) = tables.flist_umd {
        println!(
            "  [OK] Gen 1.1 flist parsed (1flist={}, 3flist={}, utf8={}, utf16={}, charas={}, places={}, items={})",
            f1.paths.len(),
            tables.flist_install.as_ref().map(|f| f.paths.len()).unwrap_or(0),
            tables.utf8_table.as_ref().map(|t| t.lines.len()).unwrap_or(0),
            tables.utf16_table.as_ref().map(|t| t.lines.len()).unwrap_or(0),
            tables.chara_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.place_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.item_list.as_ref().map(|t| t.entries.len()).unwrap_or(0),
        );
    }
    println!(
        "  [OK] first.dat/text tables (scripts={}, selist={}, loadscriptimage={})",
        tables.script_list.entries.len(),
        tables
            .se_list
            .as_ref()
            .map(|s| s.entries.len())
            .unwrap_or(0),
        tables
            .load_script_image
            .as_ref()
            .map(|l| l.entries.len())
            .unwrap_or(0),
    );
    if !tables.hint_mails.is_empty()
        || !tables.pamphlet_phases.is_empty()
        || !tables.stamps.is_empty()
    {
        println!(
            "  [OK] Gen 2.0b RES.DAT CSV tables (charas={}, items={}, hint_mails={}, pamphlet_phases={}, stamps={})",
            tables.chara_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.item_list.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.hint_mails.len(),
            tables.pamphlet_phases.len(),
            tables.stamps.len(),
        );
    }
    if tables.vl_flags.is_some() || tables.map_settings.is_some() || !tables.map_csvs.is_empty() {
        println!(
            "  [OK] Gen 2.0c tables (vl_flags={}, map_settings={}, map_csvs={})",
            tables
                .vl_flags
                .as_ref()
                .map(|v| v.entries.len())
                .unwrap_or(0),
            tables
                .map_settings
                .as_ref()
                .map(|s| s.values.len())
                .unwrap_or(0),
            tables.map_csvs.len(),
        );
    }

    // 2. Parse, disassemble, lower to IR, and cross-reference 100% of .obj.gz + voicepacks
    let zz1 = host.zz1().clone();
    let zz2 = host.zz2().clone();
    let zz3 = host.zz3().clone();

    if zz1.entries.len() != script_count {
        return Err(format!(
            "zz1.tmp count ({}) != resolved script count ({script_count})",
            zz1.entries.len()
        )
        .into());
    }

    let mut total_insns = 0usize;
    let mut total_dialogues = 0usize;
    let mut total_ruby = 0usize;
    let mut total_vp_files = 0usize;
    let mut total_vp_entries = 0usize;
    let mut total_footers_ok = 0usize;
    let mut unique_opcodes = BTreeSet::new();
    let mut observed_zz2_positions: Vec<(u32, u32)> = Vec::new();
    let mut observed_zz3: Vec<(u32, u32)> = Vec::new();
    let gen = host.generation();

    for sid in 0..script_count {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host
            .parse_obj(sid)
            .map_err(|e| format!("failed to parse script #{sid} ({stem}): {e}"))?;

        if matches!(gen, EngineGeneration::Gen2_2 | EngineGeneration::Gen3_0) {
            if obj.source_lines.len() != obj.instructions.len() || obj.source_filename.is_none() {
                return Err(format!(
                    "missing or invalid {gen:?} footer in #{sid} ({stem}): lines={}, insns={}, filename={:?}",
                    obj.source_lines.len(),
                    obj.instructions.len(),
                    obj.source_filename
                )
                .into());
            }
            total_footers_ok += 1;
        }

        let expected_cnt = zz1.entries[sid] as usize;
        if obj.instructions.len() != expected_cnt {
            return Err(format!(
                "zz1 mismatch on script #{sid} ({stem}): expected {expected_cnt} insns, got {}",
                obj.instructions.len()
            )
            .into());
        }

        // Verify jump targets & cross-reference zz2/zz3
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            unique_opcodes.insert(insn.opcode);
            match (insn.opcode, &insn.operands) {
                (100, ObjOperands::Dialogue { parsed, .. }) => {
                    total_dialogues += 1;
                    if parsed.has_ruby() {
                        total_ruby += 1;
                    }
                    observed_zz3.push((sid as u32, insn.index as u32));
                }
                (101, ObjOperands::ChoiceMenu { options, .. })
                    if matches!(
                        gen,
                        EngineGeneration::Gen1_1b
                            | EngineGeneration::Gen2_2
                            | EngineGeneration::Gen3_0
                    ) =>
                {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 101 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (1006, ObjOperands::TimedChoice { options, .. })
                    if gen == EngineGeneration::Gen2_2 =>
                {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for (tgt, _, _) in options {
                        if (*tgt as usize) >= n {
                            return Err(format!(
                                "OOB OP 1006 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                    }
                }
                (1008, _) if gen == EngineGeneration::Gen2_2 => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                }
                (103, ObjOperands::ChoiceMenu { options, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 103 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (105, ObjOperands::ChoiceMenu { options, .. }) => {
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 105 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (107, ObjOperands::ChoiceMenu { options, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 107 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (1300, ObjOperands::Sos2ItemHint { subcmd: 2, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                }
                (1700, ObjOperands::Sos2TopicMenu { groups }) => {
                    for g in groups {
                        for opt in &g.options {
                            if (opt.target_insn as usize) >= n {
                                return Err(format!(
                                    "OOB OP 1700 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                    opt.target_insn, insn.index
                                )
                                .into());
                            }
                        }
                    }
                }
                (702, ObjOperands::SingleU32(tgt)) => {
                    if (*tgt as usize) >= n {
                        return Err(format!(
                            "OOB OP 702 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
                (703, ObjOperands::SingleU32(tgt_script)) => {
                    if (*tgt_script as usize) >= script_count {
                        return Err(format!(
                            "OOB OP 703 script target {tgt_script} >= {script_count} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
                (1301, ObjOperands::OisChoice { options }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 1301 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                _ => {}
            }
        }

        // Lower to unified IR and verify 1:1 instruction count preservation
        let ir = IrScript::lower(&obj, Some(sid), Some(stem.clone()));
        if ir.instructions.len() != obj.instructions.len() {
            return Err(format!("IR lowering length mismatch in #{sid} ({stem})").into());
        }
        total_insns += obj.instructions.len();

        // Parse companion voicepack
        let vp = host
            .parse_voicepack(sid)
            .map_err(|e| format!("failed to parse voicepack for #{sid} ({stem}): {e}"))?;
        match vp {
            Some(pack) => {
                total_vp_files += 1;
                total_vp_entries += pack.len();
            }
            None => {
                return Err(format!("missing companion voicepack for #{sid} ({stem})").into());
            }
        }
    }

    let expected_zz2_positions: Vec<(u32, u32)> =
        zz2.records.iter().map(|r| (r[0], r[1])).collect();
    if observed_zz2_positions != expected_zz2_positions {
        return Err(format!(
            "zz2.tmp cross-reference mismatch: observed {} choice positions vs {} in zz2.tmp",
            observed_zz2_positions.len(),
            expected_zz2_positions.len()
        )
        .into());
    }
    if observed_zz3 != zz3.records {
        return Err(format!(
            "zz3.tmp cross-reference mismatch: observed {} dialogue lines vs {} in zz3.tmp",
            observed_zz3.len(),
            zz3.records.len()
        )
        .into());
    }

    println!(
        "  [OK] Parsed & lowered {script_count}/{script_count} .obj.gz scripts ({total_insns} insns, {} unique opcodes, {} footers, 0 unknown, 0 errors)",
        unique_opcodes.len(),
        total_footers_ok,
    );
    println!(
        "  [OK] Cross-referenced zz1 ({script_count}), zz2 ({} choices), zz3 ({total_dialogues} dialogues, {total_ruby} with ruby) — 100% exact",
        zz2.records.len()
    );
    println!(
        "  [OK] Parsed {total_vp_files}/{script_count} companion voicepacks ({total_vp_entries} .wav.vol lip-sync entries, 100% pass)"
    );

    // 3. Headless ScriptVm dry-run smoke test starting from STARTPOINT / AASTARTPOINT
    let smoke = host.run_headless_smoke_test(32)?;
    if !smoke.save_state_roundtrip_ok {
        return Err("headless ScriptVm save-state JSON round-trip check failed".into());
    }
    println!(
        "  [OK] Headless VM smoke test from {} (#{}): {} steps, scripts_visited={:?}, dialogues={}, choices={}, bgm={}, layers={}, read_tracked={}, save_roundtrip=ok, final={}",
        smoke.start_script_name,
        smoke.start_script_id,
        smoke.steps_executed,
        smoke.scripts_visited,
        smoke.dialogues_seen,
        smoke.choices_seen,
        smoke.bgm_events,
        smoke.layer_events,
        smoke.read_messages_recorded,
        smoke.final_yield
    );

    Ok(())
}

fn verify_gen10_scripts_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let smoke = {
        let mut host = VfsScriptHost::open(vfs)?;
        let script_count = host.resolved_scripts().len();
        if script_count == 0 {
            return Err("no Gen 1.0 data/script/s_*.dat scripts found".into());
        }

        let mut total_insns = 0usize;
        let mut total_dialogues = 0usize;
        let mut unique_opcodes = BTreeSet::new();
        for sid in 0..script_count {
            let stem = host.resolved_scripts()[sid].stem.clone();
            let obj = host
                .parse_obj_v1(sid)
                .map_err(|e| format!("failed to parse Gen 1.0 script #{sid} ({stem}): {e}"))?;
            let n = obj.instructions.len();
            for insn in &obj.instructions {
                unique_opcodes.insert(insn.opcode);
                if insn.opcode == 0x01 && insn.text.as_deref().is_some_and(|t| !t.trim().is_empty())
                {
                    total_dialogues += 1;
                }
                if let Some(tgt) = insn.target_index {
                    if tgt >= n {
                        return Err(format!(
                            "OOB Gen 1.0 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
            }
            let ir = obj.to_ir(Some(sid), Some(stem.clone()));
            if ir.instructions.len() != obj.instructions.len() {
                return Err(
                    format!("Gen 1.0 IR lowering length mismatch in #{sid} ({stem})").into(),
                );
            }
            total_insns += n;
        }

        println!(
            "  [OK] Parsed & lowered {script_count}/{script_count} Gen 1.0 OBJ\\0 scripts ({total_insns} insns, {total_dialogues} dialogues, {} unique opcodes, 0 unknown, 0 errors)",
            unique_opcodes.len()
        );

        host.run_headless_smoke_test(32)?
    };

    // Parse 100% of data/mp/*.btd S.O.S. topic tables and data/map/map*.bin tables
    let btd_files: Vec<String> = vfs
        .list_usrdir_files("data/mp/")
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".btd"))
        .map(|f| f.path)
        .collect();
    let mut btd_groups = 0usize;
    let mut btd_choices = 0usize;
    for p in &btd_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let tbl = BtdTopicTable::parse(&raw).map_err(|e| format!("BTD parse {p}: {e}"))?;
        btd_groups += tbl.groups.len();
        btd_choices += tbl.groups.iter().map(|g| g.choices.len()).sum::<usize>();
    }
    let map_files: Vec<String> = vfs
        .list_usrdir_files("data/map/")
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".bin"))
        .map(|f| f.path)
        .collect();
    let mut map_events = 0usize;
    for p in &map_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let tbl = YakusokuMapTable::parse(&raw);
        map_events += tbl.events.len();
    }
    println!(
        "  [OK] Parsed {}/{} S.O.S. .btd tables ({btd_groups} groups, {btd_choices} choices) and {}/{} map*.bin tables ({map_events} hotspots)",
        btd_files.len(),
        btd_files.len(),
        map_files.len(),
        map_files.len()
    );

    if !smoke.save_state_roundtrip_ok {
        return Err("Gen 1.0 headless ScriptVm save-state JSON round-trip check failed".into());
    }
    println!(
        "  [OK] Headless VM smoke test from {} (#{}): {} steps, scripts_visited={:?}, dialogues={}, choices={}, save_roundtrip=ok, final={}",
        smoke.start_script_name,
        smoke.start_script_id,
        smoke.steps_executed,
        smoke.scripts_visited,
        smoke.dialogues_seen,
        smoke.choices_seen,
        smoke.final_yield
    );

    Ok(())
}

pub(crate) fn verify_cpk_ano_scripts_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    let script_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
    let script_cpk = CpkArchive::parse(&script_bytes)?;

    let mut cmd_entries: Vec<(String, usize)> = Vec::new();
    let mut choreo_ok = 0usize;
    let mut choreo_cmds = 0usize;
    for (idx, entry) in script_cpk.entries().iter().enumerate() {
        let up = entry.file_name.to_ascii_uppercase();
        if let Some(stem) = up.strip_suffix("_CMD.DAT") {
            cmd_entries.push((stem.to_string(), idx));
        } else if up.starts_with("3D_START_") || up.starts_with("ANO3D_") {
            let raw = script_cpk.read_entry_decompressed(&script_bytes, entry)?;
            let parsed = Ano3dScript::parse(&raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", entry.file_name))?;
            choreo_cmds += parsed.voice_cues.len();
            choreo_ok += 1;
        }
    }
    cmd_entries.sort_by(|a, b| a.0.cmp(&b.0));
    let lookup_map: std::collections::HashMap<String, usize> = cmd_entries
        .iter()
        .enumerate()
        .map(|(sid, (stem, _))| (stem.clone(), sid))
        .collect();

    let mut total_insns = 0usize;
    let mut total_messages = 0usize;
    let mut total_ir = 0usize;
    for (sid, (stem, cmd_idx)) in cmd_entries.iter().enumerate() {
        let cmd_entry = &script_cpk.entries()[*cmd_idx];
        let cmd_raw = script_cpk.read_entry_decompressed(&script_bytes, cmd_entry)?;
        let ano = AnoScript::parse(&cmd_raw)
            .map_err(|e| format!("SCRIPT.cpk/{}: {e}", cmd_entry.file_name))?;
        let mes_name = format!("{stem}_MES.DAT");
        let mes = if let Some(mes_entry) = script_cpk.find(&mes_name) {
            let mes_raw = script_cpk.read_entry_decompressed(&script_bytes, mes_entry)?;
            AnoMesTable::parse(&mes_raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", mes_entry.file_name))?
        } else {
            AnoMesTable {
                messages: Vec::new(),
            }
        };
        total_insns += ano.instructions.len();
        total_messages += mes.messages.len();
        let ir = ano.to_ir(&mes, sid, stem, &|target: &str| {
            lookup_map.get(&target.to_ascii_uppercase()).copied()
        });
        total_ir += ir.instructions.len();
    }

    // Verify AnoKeyTable, AnoMapTable, AnoUvTable
    let mut key_count = 0usize;
    let mut map_pins = 0usize;
    let mut uv_entries = 0usize;
    if let (Some(k_entry), Some(kn_entry), Some(kd_entry), Some(kf_entry)) = (
        script_cpk.find("ANO00_00_00_00_KEY.DAT"),
        script_cpk.find("dat_key.dat"),
        script_cpk.find("dat_key_doc.dat"),
        script_cpk.find("dat_key_flag.dat"),
    ) {
        let k_raw = script_cpk.read_entry_decompressed(&script_bytes, k_entry)?;
        let kn_raw = script_cpk.read_entry_decompressed(&script_bytes, kn_entry)?;
        let kd_raw = script_cpk.read_entry_decompressed(&script_bytes, kd_entry)?;
        let kf_raw = script_cpk.read_entry_decompressed(&script_bytes, kf_entry)?;
        let kt = AnoKeyTable::from_parts(&k_raw, &kn_raw, &kd_raw, &kf_raw)?;
        key_count = kt.keys.len();
    }
    if let Some(m_entry) = script_cpk.find("dat_map.dat") {
        let m_raw = script_cpk.read_entry_decompressed(&script_bytes, m_entry)?;
        map_pins = AnoMapTable::parse(&m_raw)?.pins.len();
    }
    if let Some(u_entry) = script_cpk.find("dat_uv.dat") {
        let u_raw = script_cpk.read_entry_decompressed(&script_bytes, u_entry)?;
        uv_entries = AnoUvTable::parse(&u_raw)?.entries.len();
    }

    println!(
        "  [OK] CpkAno scripts: {}/{} ANO*_CMD/MES parsed & lowered ({total_insns} insns, {total_messages} msgs, {total_ir} IR ops), {choreo_ok} 3d_start_*/ano3d_* ({choreo_cmds} voice cues)",
        cmd_entries.len(),
        cmd_entries.len(),
    );
    println!(
        "  [OK] CpkAno tables: AnoKeyTable({key_count} keys), AnoMapTable({map_pins} pins), AnoUvTable({uv_entries} rects)"
    );
    Ok(())
}

pub(crate) fn verify_cpk_ssb_scripts_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    let data_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
    let data_cpk = CpkArchive::parse(&data_bytes)?;
    let mut ssb_count = 0usize;
    let mut total_insns = 0usize;
    let mut total_dialogues = 0usize;
    for (sid, entry) in data_cpk.entries().iter().enumerate() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".ssb") {
            continue;
        }
        let stem = entry
            .file_name
            .strip_suffix(".ssb")
            .or_else(|| entry.file_name.strip_suffix(".SSB"))
            .unwrap_or(&entry.file_name);
        let raw = data_cpk.read_entry_decompressed(&data_bytes, entry)?;
        let ssb =
            SsbScript::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
        let ir = ssb.to_ir(sid, stem);
        total_insns += ir.instructions.len();
        total_dialogues += ir
            .instructions
            .iter()
            .filter(|ins| matches!(ins.op, ogw_script::IrOp::ShowDialogue { .. }))
            .count();
        ssb_count += 1;
    }
    println!(
        "  [OK] CpkSsb scripts: {ssb_count}/{ssb_count} .ssb parsed & lowered ({total_insns} IR ops, {total_dialogues} dialogues, 100% pass)"
    );
    Ok(())
}
