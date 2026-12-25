use std::path::PathBuf;

use ogw_engine::{
    default_patches_root_dir, inspect_community_patch, install_community_patch_for_game,
    install_community_patch_standalone, lookup_known_game, match_patch_to_library, GameLibrary,
    PatchMatchResult,
};

pub(crate) fn cmd_inspect_patch(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let inspected = inspect_community_patch(&path)?;
    println!("=== OpenGuyzware Community Patch Inspection ===");
    println!("Source:          {}", inspected.source_filename);
    println!("Container:       {:?}", inspected.container_kind);
    println!("Payload Kind:    {:?}", inspected.payload_kind);
    println!("Format:          {}", inspected.format_label);
    println!(
        "Language:        {} [{}]",
        inspected.attribution.language, inspected.attribution.language_code
    );
    if let Some(ref ver) = inspected.attribution.version {
        println!("Version:         {ver}");
    }
    if let Some(ref authors) = inspected.attribution.authors {
        println!("Authors/Credits: {authors}");
    }
    if !inspected.detected_disc_ids.is_empty() {
        println!(
            "Disc ID(s):      {}",
            inspected.detected_disc_ids.join(", ")
        );
    }
    if !inspected.detected_series_ids.is_empty() {
        let labeled: Vec<String> = inspected
            .detected_series_ids
            .iter()
            .map(|sid| match lookup_known_game(sid) {
                Some(k) => format!("{sid} ({})", k.title),
                None => sid.clone(),
            })
            .collect();
        println!("Target Series:   {}", labeled.join(", "));
    }
    println!(
        "Contents:        {} binary patch(es), {} UMD file(s), {} JSON translation(s), {} loose asset(s)",
        inspected.binary_patches.len(),
        inspected.umd_files.len(),
        inspected.translation_jsons.len(),
        inspected.loose_assets.len()
    );
    for bp in &inspected.binary_patches {
        let tgt = bp
            .target_umd_file_hint
            .as_deref()
            .unwrap_or("whole disc ISO");
        println!(
            "  [BIN] {} ({}, {} bytes -> {})",
            bp.rel_path,
            bp.format.display_name(),
            bp.size,
            tgt
        );
    }
    for uf in inspected.umd_files.iter().take(20) {
        println!(
            "  [UMD] {} -> {} ({} bytes)",
            uf.rel_path, uf.target_hint, uf.size
        );
    }
    if inspected.umd_files.len() > 20 {
        println!("  ... +{} more UMD file(s)", inspected.umd_files.len() - 20);
    }
    if !inspected.skipped_helper_files.is_empty() {
        println!(
            "Skipped Helpers: {} (safely ignored, never executed: {})",
            inspected.skipped_helper_files.len(),
            inspected.skipped_helper_files.join(", ")
        );
    }
    if !inspected.attribution.credit_docs.is_empty() {
        let doc_names: Vec<&str> = inspected
            .attribution
            .credit_docs
            .iter()
            .map(|d| d.filename.as_str())
            .collect();
        println!("Preserved Docs:  {}", doc_names.join(", "));
    }
    if let Some(ref summary) = inspected.attribution.credits_summary {
        println!("Credits Excerpt: {summary}");
    }
    Ok(())
}

pub(crate) fn cmd_install_patch(
    patch_path: PathBuf,
    discs: Vec<PathBuf>,
    out_dir: Option<PathBuf>,
    series_id: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let inspected = inspect_community_patch(&patch_path)?;
    let patches_root = out_dir.unwrap_or_else(default_patches_root_dir);

    if !discs.is_empty() {
        let outcome = install_community_patch_standalone(&inspected, &discs, &patches_root, |p| {
            eprint!("\r  [{:3.0}%] {:<64}", p.fraction * 100.0, p.stage);
        })?;
        eprintln!();
        print_install_outcome(&outcome);
        return Ok(());
    }

    let lib_path = GameLibrary::default_library_path();
    let mut library = GameLibrary::load_or_default(&lib_path);

    let target_sid = if let Some(forced) = series_id {
        forced
    } else {
        match match_patch_to_library(&inspected, &library, None) {
            PatchMatchResult::Matched {
                series_id, reason, ..
            } => {
                println!("Auto-matched library target: {series_id} ({reason})");
                series_id
            }
            PatchMatchResult::Ambiguous { candidates } => {
                let list: Vec<String> = candidates
                    .into_iter()
                    .map(|(sid, label)| format!("{sid} ({label})"))
                    .collect();
                return Err(format!(
                    "patch matched multiple games ({}); re-run with `--series <GAME_ID>` or `--disc <iso>`",
                    list.join(", ")
                )
                .into());
            }
            PatchMatchResult::NoMatchingGameInLibrary { message, .. } => {
                return Err(message.into());
            }
        }
    };

    let game = library
        .find_game(&target_sid)
        .cloned()
        .ok_or_else(|| format!("game {target_sid} is not in {}", lib_path.display()))?;

    let outcome = install_community_patch_for_game(&inspected, &game, &patches_root, |p| {
        eprint!("\r  [{:3.0}%] {:<64}", p.fraction * 100.0, p.stage);
    })?;
    eprintln!();

    library.upsert_language_patch(&target_sid, outcome.patch.clone())?;
    library.save(&lib_path)?;
    print_install_outcome(&outcome);
    println!("Updated library: {}", lib_path.display());
    Ok(())
}

fn print_install_outcome(outcome: &ogw_engine::PatchInstallOutcome) {
    println!(
        "  [OK] Installed {} patch '{}' for {} ({} patched file(s))",
        outcome.patch.language,
        outcome.patch.display_name,
        outcome.series_id,
        outcome.patch.files_patched_count
    );
    println!("  Overlay dir:   {}", outcome.patch.overlay_dir.display());
    if !outcome.patch.credit_files.is_empty() {
        println!(
            "  Credits saved: {} ({})",
            outcome.patch.credits_dir.display(),
            outcome.patch.credit_files.join(", ")
        );
    }
    if outcome.skipped_helpers > 0 {
        println!(
            "  Safe mode:     ignored {} bundled helper script/executable file(s)",
            outcome.skipped_helpers
        );
    }
    for w in &outcome.warnings {
        eprintln!("  [WARN] {w}");
    }
}
