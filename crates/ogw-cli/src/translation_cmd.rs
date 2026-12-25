use std::path::PathBuf;

use ogw_engine::{
    extract_translation_template, resolve_translation_dir, verify_script_translation, VfsScriptHost,
};
use ogw_vfs::MountedVfs;

pub(crate) fn cmd_dump_translations(
    path: PathBuf,
    out_dir: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let disc_id = ogw_vfs::format_disc_id(vfs.disc_id().unwrap_or("UNKNOWN"));
    let mut host = VfsScriptHost::open(&mut vfs)?;
    let target_dir = out_dir.join(&disc_id).join("translations");
    std::fs::create_dir_all(&target_dir)?;

    let script_count = host.resolved_scripts().len();
    let mut files_written = 0usize;
    let mut total_entries = 0usize;
    let mut total_ruby_entries = 0usize;

    for sid in 0..script_count {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let ir = host.parse_ir(sid)?;
        let tpl = extract_translation_template(&disc_id, sid, &stem, &ir);
        if tpl.entries.is_empty() {
            continue;
        }
        total_entries += tpl.entries.len();
        total_ruby_entries += tpl
            .entries
            .values()
            .filter(|e| !e.ruby_tags.is_empty())
            .count();

        let out_path = target_dir.join(format!("{stem}.json"));
        std::fs::write(&out_path, serde_json::to_string_pretty(&tpl)?)?;
        files_written += 1;
    }

    let manifest = serde_json::json!({
        "schema_version": 1,
        "disc_id": disc_id,
        "scripts_total": script_count,
        "translation_files": files_written,
        "translatable_entries": total_entries,
        "ruby_tagged_entries": total_ruby_entries,
    });
    std::fs::write(
        target_dir.join("_manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    println!(
        "Exported {files_written}/{script_count} script translation templates to {} ({total_entries} translatable entries, {total_ruby_entries} with ruby tags)",
        target_dir.display()
    );
    Ok(())
}

pub(crate) fn cmd_verify_translations(
    path: PathBuf,
    trans_dir: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let disc_id = ogw_vfs::format_disc_id(vfs.disc_id().unwrap_or("UNKNOWN"));
    let resolved_dir = resolve_translation_dir(&trans_dir, &disc_id);
    if !resolved_dir.is_dir() {
        return Err(format!(
            "translation directory not found: {}",
            resolved_dir.display()
        )
        .into());
    }

    let mut host = VfsScriptHost::open(&mut vfs)?;
    let mut json_files: Vec<PathBuf> = std::fs::read_dir(&resolved_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| !n.eq_ignore_ascii_case("_manifest.json"))
        })
        .collect();
    json_files.sort();

    if json_files.is_empty() {
        return Err(format!(
            "no script translation .json files found in {}",
            resolved_dir.display()
        )
        .into());
    }

    let mut total_translatable_in_files = 0usize;
    let mut total_translated = 0usize;
    let mut total_ruby_preserved = 0usize;
    let mut all_errors: Vec<String> = Vec::new();

    for file_path in &json_files {
        let stem = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let Some(entry) = host.find_script(&stem).cloned() else {
            all_errors.push(format!(
                "{}: unknown script stem {:?} (not in disc script list)",
                file_path.display(),
                stem
            ));
            continue;
        };
        let raw_json = std::fs::read_to_string(file_path)?;
        let ir = host.parse_ir(entry.script_id)?;
        let check = verify_script_translation(&ir, &raw_json);
        total_translatable_in_files += check.total_translatable;
        total_translated += check.translated_entries;
        total_ruby_preserved += check.ruby_entries_preserved;
        for err in check.errors {
            all_errors.push(format!("{stem}.json: {err}"));
        }
    }

    let coverage_pct = if total_translatable_in_files > 0 {
        (total_translated as f64 / total_translatable_in_files as f64) * 100.0
    } else {
        0.0
    };

    if !all_errors.is_empty() {
        for err in all_errors.iter().take(30) {
            eprintln!("  [ERR] {err}");
        }
        return Err(format!(
            "verify-translations found {} error(s) across {} file(s)",
            all_errors.len(),
            json_files.len()
        )
        .into());
    }

    println!(
        "  [OK] Verified {} translation file(s) for {disc_id} in {}: {total_translated}/{total_translatable_in_files} entries translated ({coverage_pct:.1}%), {total_ruby_preserved} ruby-tagged lines preserved, 0 errors",
        json_files.len(),
        resolved_dir.display()
    );
    Ok(())
}
