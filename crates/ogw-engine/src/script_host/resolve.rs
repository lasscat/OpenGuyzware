use std::collections::HashMap;

use ogw_script::ScriptList;
use ogw_vfs::{EngineGeneration, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

use super::ResolvedScriptEntry;

/// Resolves every script in `script_list` against either Gen 1.0 loose `data/script/s_*.dat`
/// files or Gen 1.1–2.1 seekmap `.obj(.gz)` + companion voicepack entries.
pub fn resolve_disc_scripts(
    vfs: &MountedVfs,
    script_list: &ScriptList,
) -> Result<Vec<ResolvedScriptEntry>> {
    if vfs.features().generation == EngineGeneration::CpkAno {
        return Ok(script_list
            .entries
            .iter()
            .map(|s| {
                let raw_name = format!("{}_CMD.DAT", s.stem);
                let synthetic_entry = SeekmapEntry {
                    depth: 1,
                    name: raw_name.clone(),
                    path: format!("SCRIPT.cpk/{raw_name}"),
                    offset: 0,
                    size: 0,
                    crc32: 0,
                    child_count: None,
                };
                ResolvedScriptEntry {
                    script_id: s.script_id,
                    stem: s.stem.clone(),
                    obj_entry: synthetic_entry,
                    voicepack_entry: None,
                    loose_umd_path: Some(raw_name),
                }
            })
            .collect());
    }

    if vfs.features().generation == EngineGeneration::CpkSsb {
        return Ok(script_list
            .entries
            .iter()
            .map(|s| {
                let raw_name = format!("{}.ssb", s.stem);
                let synthetic_entry = SeekmapEntry {
                    depth: 1,
                    name: raw_name.clone(),
                    path: format!("DATA.cpk/{raw_name}"),
                    offset: 0,
                    size: 0,
                    crc32: 0,
                    child_count: None,
                };
                ResolvedScriptEntry {
                    script_id: s.script_id,
                    stem: s.stem.clone(),
                    obj_entry: synthetic_entry,
                    voicepack_entry: None,
                    loose_umd_path: Some(raw_name),
                }
            })
            .collect());
    }

    if vfs.features().is_loose_filesystem {
        let mut by_stem: HashMap<String, (String, u64)> = HashMap::new();
        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            if let Some(rel) = low.strip_prefix("psp_game/usrdir/data/script/") {
                if let Some(stem) = rel.strip_suffix(".dat") {
                    let usrdir_rel = f
                        .path
                        .get("PSP_GAME/USRDIR/".len()..)
                        .unwrap_or(&f.path)
                        .to_string();
                    by_stem.insert(stem.to_string(), (usrdir_rel, f.size));
                }
            }
        }

        let mut resolved = Vec::with_capacity(script_list.entries.len());
        for s in &script_list.entries {
            let key = s.stem.to_ascii_lowercase();
            let (rel_path, size) = by_stem
                .get(&key)
                .cloned()
                .unwrap_or_else(|| (format!("data/script/{}", s.raw_name), 0));
            let synthetic_entry = SeekmapEntry {
                depth: 1,
                name: s.raw_name.clone(),
                path: rel_path.clone(),
                offset: 0,
                size,
                crc32: 0,
                child_count: None,
            };
            resolved.push(ResolvedScriptEntry {
                script_id: s.script_id,
                stem: s.stem.clone(),
                obj_entry: synthetic_entry,
                voicepack_entry: None,
                loose_umd_path: Some(rel_path),
            });
        }
        return Ok(resolved);
    }

    let map = vfs
        .seekmap()
        .ok_or_else(|| EngineError::Vfs(ogw_vfs::VfsError::NotFound("seekmap".into())))?;

    // Index all `.obj.gz` leaf entries by normalized stem and all sibling companion voicepacks by parent dir.
    // On Gen 3.0 (`RESOURCE.DAT/script.dat/<STEM>.dat`), also index nested script GPDA containers.
    let mut obj_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
    let mut vp_by_parent: HashMap<String, SeekmapEntry> = HashMap::new();
    let mut gen3_script_dat_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();

    for entry in &map.entries {
        if entry.child_count.is_some() {
            let path_low = entry.path.to_ascii_lowercase();
            let low = entry.name.to_ascii_lowercase();
            if path_low.contains("script.dat/") && low.ends_with(".dat") && entry.depth == 2 {
                if let Some(stem) = low.strip_suffix(".dat") {
                    gen3_script_dat_by_stem.insert(stem.to_string(), entry.clone());
                }
            }
            continue;
        }
        let low = entry.name.to_ascii_lowercase();
        let parent = entry
            .path
            .rsplit_once('/')
            .map(|(p, _)| p.to_ascii_lowercase())
            .unwrap_or_default();

        if low.ends_with(".obj.gz") || low.ends_with(".obj") {
            let mut stem = low
                .strip_suffix(".obj.gz")
                .or_else(|| low.strip_suffix(".obj"))
                .unwrap_or(&low)
                .to_string();
            if let Some(stripped) = stem.strip_prefix("000script") {
                stem = stripped.to_string();
            }
            obj_by_stem.insert(stem, entry.clone());
        } else if low == "001voicepack.gz"
            || low == "001voicepack"
            || (low.ends_with(".dat.gz") && parent.contains("script"))
        {
            vp_by_parent.insert(parent, entry.clone());
        } else if vfs.features().generation == EngineGeneration::Gen3_0
            && parent.ends_with("script.dat")
            && low.ends_with(".dat")
        {
            if let Some(stem) = low.strip_suffix(".dat") {
                gen3_script_dat_by_stem.insert(stem.to_string(), entry.clone());
            }
        }
    }

    let mut resolved = Vec::with_capacity(script_list.entries.len());
    for s in &script_list.entries {
        let key = s.stem.to_ascii_lowercase();
        if let Some(obj_entry) = obj_by_stem
            .get(&key)
            .or_else(|| obj_by_stem.get(key.trim_start_matches('_')))
            .cloned()
        {
            let parent = obj_entry
                .path
                .rsplit_once('/')
                .map(|(p, _)| p.to_ascii_lowercase())
                .unwrap_or_default();
            let voicepack_entry = vp_by_parent.get(&parent).cloned();

            resolved.push(ResolvedScriptEntry {
                script_id: s.script_id,
                stem: s.stem.clone(),
                obj_entry,
                voicepack_entry,
                loose_umd_path: None,
            });
        } else if let Some(bundle_entry) = gen3_script_dat_by_stem
            .get(&key)
            .or_else(|| gen3_script_dat_by_stem.get(key.trim_start_matches('_')))
            .cloned()
        {
            resolved.push(ResolvedScriptEntry {
                script_id: s.script_id,
                stem: s.stem.clone(),
                obj_entry: bundle_entry.clone(),
                voicepack_entry: Some(bundle_entry),
                loose_umd_path: None,
            });
        } else {
            return Err(EngineError::Vfs(ogw_vfs::VfsError::NotFound(format!(
                "script .obj.gz for {} (script_id={})",
                s.stem, s.script_id
            ))));
        }
    }

    Ok(resolved)
}
