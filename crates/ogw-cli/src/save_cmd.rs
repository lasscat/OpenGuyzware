use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use ogw_engine::{
    canonical_series_save_id, export_save_bundle, format_saved_timestamp, import_native_save_dir,
    import_save_bundle, inspect_native_save_dir, inspect_save_bundle, is_native_save_dir,
    is_save_bundle_path, list_local_series_saves, push_native_save_to_emulator,
    scan_emulator_saves, summarize_series_saves, NativeImportOptions, NativeSaveEntry,
    NativeSavePlatform, SaveBundleExportOptions, SaveBundleImportOptions, SaveBundleManifest,
    SaveImportMode, SaveManager, SeriesSaveSummary,
};
use serde::Serialize;

/// Conflict resolution strategy for `ogw-cli save import`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CliSaveImportMode {
    #[default]
    Merge,
    Replace,
}

impl From<CliSaveImportMode> for SaveImportMode {
    fn from(mode: CliSaveImportMode) -> Self {
        match mode {
            CliSaveImportMode::Merge => SaveImportMode::Merge,
            CliSaveImportMode::Replace => SaveImportMode::Replace,
        }
    }
}

/// Target emulator platform for `ogw-cli save push-emulator`.
#[derive(ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum CliEmulatorTarget {
    Ppsspp,
    Rpcs3,
    Vita3k,
}

impl From<CliEmulatorTarget> for NativeSavePlatform {
    fn from(target: CliEmulatorTarget) -> Self {
        match target {
            CliEmulatorTarget::Ppsspp => NativeSavePlatform::Psp,
            CliEmulatorTarget::Rpcs3 => NativeSavePlatform::Ps3,
            CliEmulatorTarget::Vita3k => NativeSavePlatform::Vita,
        }
    }
}

#[derive(Subcommand, Debug)]
pub enum SaveCommands {
    /// List local OpenGuyzware saves and auto-detected emulator native saves
    List {
        /// Filter by series or disc ID (normalized via canonical series ID)
        #[arg(long)]
        series: Option<String>,
        /// Custom OpenGuyzware saves root directory or single series save directory
        #[arg(long = "save-dir")]
        save_dir: Option<PathBuf>,
        /// Extra emulator savedata root directory to scan (repeatable)
        #[arg(long = "extra-root")]
        extra_roots: Vec<PathBuf>,
        /// Include PSP media-install folders in emulator save detection
        #[arg(long)]
        include_media_installs: bool,
        /// Emit structured JSON output
        #[arg(long)]
        json: bool,
    },
    /// Inspect a portable .ogwsave.zip bundle or a native PSP/PS3/Vita SAVEDATA directory
    Inspect {
        /// Path to a .ogwsave.zip bundle or native SAVEDATA directory
        path: PathBuf,
        /// Emit structured JSON output
        #[arg(long)]
        json: bool,
    },
    /// Export a series save directory into a portable .ogwsave.zip bundle
    Export {
        /// Series or disc ID (normalized via canonical series ID)
        series_id: String,
        /// Output bundle path (e.g. backup.ogwsave.zip)
        output: PathBuf,
        /// Explicit source save directory (defaults to the platform save dir for series_id)
        #[arg(long = "save-dir")]
        save_dir: Option<PathBuf>,
        /// Include settings.json inside the exported bundle
        #[arg(long)]
        include_settings: bool,
        /// Exclude vaulted native_imports/ folders from the exported bundle
        #[arg(long)]
        no_native: bool,
    },
    /// Import a native PSP/PS3/Vita SAVEDATA directory or portable .ogwsave.zip bundle
    Import {
        /// Path to a native SAVEDATA directory or .ogwsave.zip bundle
        input: PathBuf,
        /// Override target series ID
        #[arg(long)]
        series: Option<String>,
        /// Explicit target save directory
        #[arg(long = "save-dir")]
        save_dir: Option<PathBuf>,
        /// Import conflict strategy
        #[arg(long, value_enum, default_value_t = CliSaveImportMode::Merge)]
        mode: CliSaveImportMode,
        /// Import settings.json from a .ogwsave.zip bundle
        #[arg(long)]
        include_settings: bool,
        /// Skip importing native_imports/ files from a .ogwsave.zip bundle
        #[arg(long)]
        no_native: bool,
        /// Preview changes without modifying disk or creating backups
        #[arg(long)]
        dry_run: bool,
    },
    /// Push vaulted native save folder(s) back to an emulator savedata directory
    PushEmulator {
        /// Series or disc ID (normalized via canonical series ID)
        series_id: String,
        /// Target emulator savedata format
        #[arg(long, value_enum)]
        target: CliEmulatorTarget,
        /// Explicit source OpenGuyzware save directory
        #[arg(long = "save-dir")]
        save_dir: Option<PathBuf>,
        /// Override destination emulator savedata root directory
        #[arg(long = "dest-dir")]
        dest_dir: Option<PathBuf>,
        /// Push only the vaulted folder matching this exact name
        #[arg(long)]
        folder: Option<String>,
        /// Preview changes without copying files or creating backups
        #[arg(long)]
        dry_run: bool,
    },
}

#[derive(Serialize)]
struct SaveListJson {
    series_filter: Option<String>,
    local_saves: Vec<SeriesSaveSummary>,
    emulator_saves: Vec<NativeSaveEntry>,
}

#[derive(Serialize)]
struct NativeInspectJson<'a> {
    kind: &'static str,
    has_icon: bool,
    icon_bytes: usize,
    encryption_label: &'static str,
    remediation_hint: Option<&'static str>,
    adapter_fidelity_label: &'static str,
    #[serde(flatten)]
    entry: &'a NativeSaveEntry,
}

#[derive(Serialize)]
struct BundleInspectJson<'a> {
    kind: &'static str,
    verified: bool,
    #[serde(flatten)]
    manifest: &'a SaveBundleManifest,
}

pub(crate) fn cmd_save(action: SaveCommands) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match action {
        SaveCommands::List {
            series,
            save_dir,
            extra_roots,
            include_media_installs,
            json,
        } => cmd_save_list(series, save_dir, extra_roots, include_media_installs, json),
        SaveCommands::Inspect { path, json } => Ok(cmd_save_inspect(&path, json)),
        SaveCommands::Export {
            series_id,
            output,
            save_dir,
            include_settings,
            no_native,
        } => cmd_save_export(
            &series_id,
            &output,
            save_dir.as_deref(),
            include_settings,
            no_native,
        ),
        SaveCommands::Import {
            input,
            series,
            save_dir,
            mode,
            include_settings,
            no_native,
            dry_run,
        } => cmd_save_import(
            &input,
            series.as_deref(),
            save_dir.as_deref(),
            mode.into(),
            include_settings,
            no_native,
            dry_run,
        ),
        SaveCommands::PushEmulator {
            series_id,
            target,
            save_dir,
            dest_dir,
            folder,
            dry_run,
        } => cmd_save_push_emulator(
            &series_id,
            target.into(),
            save_dir.as_deref(),
            dest_dir.as_deref(),
            folder.as_deref(),
            dry_run,
        ),
    }
}

fn normalize_optional_series(series: Option<&str>) -> Option<String> {
    series
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(canonical_series_save_id)
}

fn resolve_save_manager(canonical_series_id: &str, save_dir: Option<&Path>) -> SaveManager {
    match save_dir {
        Some(dir) => SaveManager::new(dir),
        None => SaveManager::default_for_series(canonical_series_id),
    }
}

fn has_zip_extension(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
}

fn looks_like_single_series_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    if dir.join("system.json").is_file()
        || dir.join("quicksave.json").is_file()
        || dir.join("settings.json").is_file()
        || dir.join("native_imports").is_dir()
    {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.flatten().any(|entry| {
        let path = entry.path();
        if !path.is_file() {
            return false;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        lower.starts_with("slot_") && lower.ends_with(".json")
    })
}

fn collect_local_saves(
    series_filter: Option<&str>,
    save_dir: Option<&Path>,
) -> Vec<SeriesSaveSummary> {
    let mut local_saves = match save_dir {
        Some(dir) if looks_like_single_series_dir(dir) => {
            let label = dir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .or_else(|| series_filter.map(ToOwned::to_owned))
                .unwrap_or_else(|| "unknown".to_string());
            vec![summarize_series_saves(&label, &SaveManager::new(dir))]
        }
        Some(dir) => list_local_series_saves(Some(dir)),
        None => list_local_series_saves(None),
    };

    if let Some(target) = series_filter {
        local_saves.retain(|summary| canonical_series_save_id(&summary.series_id) == target);
    }

    local_saves
}

fn cmd_save_list(
    series: Option<String>,
    save_dir: Option<PathBuf>,
    extra_roots: Vec<PathBuf>,
    include_media_installs: bool,
    json: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let series_filter = normalize_optional_series(series.as_deref());
    let local_saves = collect_local_saves(series_filter.as_deref(), save_dir.as_deref());
    let emulator_saves = scan_emulator_saves(
        series_filter.as_deref(),
        &extra_roots,
        include_media_installs,
    );

    if json {
        let payload = SaveListJson {
            series_filter,
            local_saves,
            emulator_saves,
        };
        println!("{}", serde_json::to_string_pretty(&payload)?);
        return Ok(ExitCode::SUCCESS);
    }

    println!("=== OpenGuyzware Saves ===");
    if let Some(ref filter) = series_filter {
        println!("Series Filter: {filter}");
    }

    println!("\nLocal OpenGuyzware Saves ({}):", local_saves.len());
    if local_saves.is_empty() {
        println!("  (none found)");
    } else {
        for s in &local_saves {
            println!(
                "  [{}] slots={} quicksave={} system={} read={} cg={} bgm={} endings={} vault={} updated={}",
                s.series_id,
                s.slot_count,
                if s.has_quicksave { "yes" } else { "no" },
                if s.has_system_save { "yes" } else { "no" },
                s.read_message_count,
                s.unlocked_cg_count,
                s.unlocked_bgm_count,
                s.cleared_ending_count,
                s.native_vault_count,
                format_saved_timestamp(s.last_updated_unix),
            );
            println!("    dir: {}", s.save_dir.display());
        }
    }

    println!(
        "\nDetected Emulator Native Saves ({}):",
        emulator_saves.len()
    );
    if emulator_saves.is_empty() {
        println!("  (none detected)");
    } else {
        for e in &emulator_saves {
            let title = e
                .savedata_title
                .as_deref()
                .or(e.title.as_deref())
                .unwrap_or("(untitled)");
            let detail = e.savedata_detail.as_deref().unwrap_or("");
            let mut flags = Vec::new();
            if e.is_media_install {
                flags.push("media-install");
            }
            if e.is_system_save {
                flags.push("system");
            }
            let flags_str = if flags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flags.join(", "))
            };
            println!(
                "  [{} / {}] {} (series={}, disc={}){} | {} | {}",
                e.platform.display_name(),
                e.platform.emulator_name(),
                e.folder_name,
                e.series_id,
                e.disc_id,
                flags_str,
                e.encryption.label(),
                e.adapter_fidelity.label(),
            );
            if detail.is_empty() {
                println!("    title: {title}");
            } else {
                println!("    title: {title} — {detail}");
            }
            println!("    path:  {}", e.dir_path.display());
            if let Some(hint) = e.encryption.remediation_hint() {
                println!("    hint:  {hint}");
            }
        }
    }

    Ok(ExitCode::SUCCESS)
}

fn cmd_save_inspect(path: &Path, json: bool) -> ExitCode {
    if is_native_save_dir(path) {
        let entry = match inspect_native_save_dir(path) {
            Ok(entry) => entry,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        };
        if json {
            let payload = NativeInspectJson {
                kind: "native_save",
                has_icon: entry.icon_png.is_some(),
                icon_bytes: entry.icon_png.as_ref().map_or(0, Vec::len),
                encryption_label: entry.encryption.label(),
                remediation_hint: entry.encryption.remediation_hint(),
                adapter_fidelity_label: entry.adapter_fidelity.label(),
                entry: &entry,
            };
            match serde_json::to_string_pretty(&payload) {
                Ok(text) => println!("{text}"),
                Err(err) => {
                    eprintln!("error: failed to serialize inspection JSON: {err}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            print_native_entry(&entry);
        }
        return ExitCode::SUCCESS;
    }

    if is_save_bundle_path(path) || has_zip_extension(path) {
        let manifest = match inspect_save_bundle(path) {
            Ok(manifest) => manifest,
            Err(err) => {
                eprintln!("error: {err}");
                return ExitCode::FAILURE;
            }
        };
        if json {
            let payload = BundleInspectJson {
                kind: "save_bundle",
                verified: true,
                manifest: &manifest,
            };
            match serde_json::to_string_pretty(&payload) {
                Ok(text) => println!("{text}"),
                Err(err) => {
                    eprintln!("error: failed to serialize inspection JSON: {err}");
                    return ExitCode::FAILURE;
                }
            }
        } else {
            print_bundle_manifest(path, &manifest);
        }
        return ExitCode::SUCCESS;
    }

    if !path.exists() {
        eprintln!("error: path does not exist: {}", path.display());
    } else {
        eprintln!(
            "error: {} is neither a native PSP/PS3/Vita save directory (PARAM.SFO / sce_sys/param.sfo) nor a .ogwsave.zip bundle",
            path.display()
        );
    }
    ExitCode::FAILURE
}

fn print_native_entry(entry: &NativeSaveEntry) {
    println!("=== Native Save Inspection ===");
    println!(
        "Platform:        {} ({})",
        entry.platform.display_name(),
        entry.platform.emulator_name()
    );
    println!("Path:            {}", entry.dir_path.display());
    println!("Folder:          {}", entry.folder_name);
    println!("Disc ID:         {}", entry.disc_id);
    println!("Series ID:       {}", entry.series_id);
    if let Some(ref title) = entry.title {
        println!("Game Title:      {title}");
    }
    if let Some(ref stitle) = entry.savedata_title {
        println!("Save Title:      {stitle}");
    }
    if let Some(ref detail) = entry.savedata_detail {
        println!("Save Detail:     {detail}");
    }
    if let Some(ref cat) = entry.category {
        println!("Category:        {cat}");
    }
    println!(
        "Flags:           media_install={}, system_save={}",
        entry.is_media_install, entry.is_system_save
    );
    println!("Encryption:      {}", entry.encryption.label());
    if let Some(hint) = entry.encryption.remediation_hint() {
        println!("Hint:            {hint}");
    }
    println!("Adapter Fidelity: {}", entry.adapter_fidelity.label());
    match entry.icon_png {
        Some(ref bytes) => println!("Icon (ICON0):    present ({} bytes)", bytes.len()),
        None => println!("Icon (ICON0):    none"),
    }
    println!(
        "Updated:         {}",
        format_saved_timestamp(entry.modified_unix)
    );
    println!("Payload Files ({}):", entry.payload_files.len());
    for file in &entry.payload_files {
        println!("  {} ({} bytes)", file.relative_path, file.size_bytes);
    }
}

fn print_bundle_manifest(path: &Path, manifest: &SaveBundleManifest) {
    println!("=== Save Bundle Inspection (SHA-256 Verified) ===");
    println!("Bundle Path:     {}", path.display());
    println!("Format Version:  {}", manifest.format_version);
    println!("Series ID:       {}", manifest.series_id);
    if !manifest.disc_ids.is_empty() {
        println!("Disc ID(s):      {}", manifest.disc_ids.join(", "));
    }
    println!(
        "Exported At:     {} ({})",
        format_saved_timestamp(manifest.exported_at_unix),
        manifest.exported_at_unix
    );
    println!("Settings:        {}", manifest.includes_settings);
    println!("Native Vault:    {}", manifest.includes_native_vault);
    println!("Files ({}):", manifest.files.len());
    for file in &manifest.files {
        println!(
            "  {} ({} bytes, sha256={})",
            file.path, file.size_bytes, file.sha256_hex
        );
    }
}

fn cmd_save_export(
    series_id: &str,
    output: &Path,
    save_dir: Option<&Path>,
    include_settings: bool,
    no_native: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let canonical_id = canonical_series_save_id(series_id);
    let save_manager = resolve_save_manager(&canonical_id, save_dir);
    let opts = SaveBundleExportOptions {
        include_settings,
        include_native_vault: !no_native,
    };
    let result = export_save_bundle(&canonical_id, &save_manager, output, &opts)?;
    println!("=== Save Bundle Exported ===");
    println!("Output Path:     {}", result.output_path.display());
    println!("Series ID:       {}", result.series_id);
    println!("Files Packed:    {}", result.file_count);
    println!("Story Slots:     {}", result.slot_count);
    println!("Quicksave:       {}", result.has_quicksave);
    println!("System Save:     {}", result.has_system_save);
    println!("Native Vault:    {} file(s)", result.native_file_count);
    Ok(ExitCode::SUCCESS)
}

fn cmd_save_import(
    input: &Path,
    series: Option<&str>,
    save_dir: Option<&Path>,
    mode: SaveImportMode,
    include_settings: bool,
    no_native: bool,
    dry_run: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let series_override = normalize_optional_series(series);
    let mode_label = match mode {
        SaveImportMode::Merge => "merge",
        SaveImportMode::Replace => "replace",
    };

    if is_native_save_dir(input) {
        let target_series_id = match series_override.clone() {
            Some(id) => id,
            None => inspect_native_save_dir(input)?.series_id,
        };
        let save_manager = resolve_save_manager(&target_series_id, save_dir);
        let opts = NativeImportOptions {
            target_series_id: series_override,
            mode,
            dry_run,
        };
        let result = import_native_save_dir(input, &save_manager, &opts)?;

        println!(
            "=== Native Save Import ({mode_label}{}) ===",
            if result.dry_run { ", dry-run" } else { "" }
        );
        println!(
            "Source:          {} ({} / {})",
            input.display(),
            result.entry.platform.display_name(),
            result.entry.folder_name
        );
        println!("Series ID:       {}", result.series_id);
        println!("Save Dir:        {}", save_manager.save_dir().display());
        println!("Encryption:      {}", result.entry.encryption.label());
        println!("Fidelity:        {}", result.entry.adapter_fidelity.label());
        if let Some(ref backup) = result.backup_dir {
            println!("Safety Backup:   {}", backup.display());
        }
        if let Some(ref vaulted) = result.vaulted_dir {
            println!("Vaulted Dir:     {}", vaulted.display());
        }
        println!("System Merged:   {}", result.merged_system_save);
        if result.converted_slots.is_empty() {
            println!("Converted Slots: none");
        } else {
            let slots: Vec<String> = result
                .converted_slots
                .iter()
                .map(|s| format!("{s:02}"))
                .collect();
            println!("Converted Slots: {}", slots.join(", "));
        }
        for note in &result.notes {
            println!("  [NOTE] {note}");
        }
        for warning in &result.warnings {
            eprintln!("  [WARN] {warning}");
        }
        return Ok(ExitCode::SUCCESS);
    }

    if is_save_bundle_path(input) || has_zip_extension(input) {
        let target_series_id = match series_override.clone() {
            Some(id) => id,
            None => canonical_series_save_id(&inspect_save_bundle(input)?.series_id),
        };
        let save_manager = resolve_save_manager(&target_series_id, save_dir);
        let opts = SaveBundleImportOptions {
            target_series_id: series_override,
            mode,
            import_settings: include_settings,
            import_native_vault: !no_native,
            dry_run,
        };
        let result = import_save_bundle(input, &save_manager, &opts)?;

        println!(
            "=== Save Bundle Import ({mode_label}{}) ===",
            if result.dry_run { ", dry-run" } else { "" }
        );
        println!("Source:          {}", input.display());
        println!("Series ID:       {}", result.series_id);
        println!("Save Dir:        {}", save_manager.save_dir().display());
        if let Some(ref backup) = result.backup_dir {
            println!("Safety Backup:   {}", backup.display());
        }
        if result.imported_slots.is_empty() {
            println!("Imported Slots:  none");
        } else {
            let slots: Vec<String> = result
                .imported_slots
                .iter()
                .map(|s| format!("{s:02}"))
                .collect();
            println!("Imported Slots:  {}", slots.join(", "));
        }
        println!("Quicksave:       {}", result.imported_quicksave);
        println!("System Save:     {}", result.merged_system_save);
        println!("Settings:        {}", result.imported_settings);
        println!("Native Vault:    {} file(s)", result.imported_native_files);
        for warning in &result.warnings {
            eprintln!("  [WARN] {warning}");
        }
        return Ok(ExitCode::SUCCESS);
    }

    if !input.exists() {
        return Err(format!("input path does not exist: {}", input.display()).into());
    }
    Err(format!(
        "{} is neither a native PSP/PS3/Vita save directory (PARAM.SFO / sce_sys/param.sfo) nor a .ogwsave.zip bundle",
        input.display()
    )
    .into())
}

fn cmd_save_push_emulator(
    series_id: &str,
    target: NativeSavePlatform,
    save_dir: Option<&Path>,
    dest_dir: Option<&Path>,
    folder: Option<&str>,
    dry_run: bool,
) -> Result<ExitCode, Box<dyn std::error::Error>> {
    let canonical_id = canonical_series_save_id(series_id);
    let save_manager = resolve_save_manager(&canonical_id, save_dir);
    let result = push_native_save_to_emulator(&save_manager, target, dest_dir, folder, dry_run)?;

    println!(
        "=== Push Native Save to {} ({}) ===",
        result.platform.emulator_name(),
        if result.dry_run { "dry-run" } else { "applied" }
    );
    println!("Series ID:       {canonical_id}");
    println!("Source Vault:    {}", save_manager.save_dir().display());
    println!("Destination:     {}", result.destination_root.display());
    println!("Pushed Folders ({}):", result.pushed_folders.len());
    for pushed in &result.pushed_folders {
        println!("  {}", pushed.display());
    }
    if !result.backup_dirs.is_empty() {
        println!("Pre-Push Backups ({}):", result.backup_dirs.len());
        for backup in &result.backup_dirs {
            println!("  {}", backup.display());
        }
    }
    for warning in &result.warnings {
        eprintln!("  [WARN] {warning}");
    }
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, BTreeSet};
    use std::sync::atomic::{AtomicU64, Ordering};

    use clap::Parser;
    use ogw_engine::{SaveSnapshot, SystemSave};
    use ogw_script::{LayerSlot, VmState};
    use ogw_vfs::{ParamSfo, SfoValue};

    use super::*;
    use crate::{Cli, Commands};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);
    const FAKE_PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDRcli-save-test";

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "ogw_cli_save_cmd_{label}_{}_{seq}",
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

    fn make_snapshot(disc_id: &str, script: &str, text: &str, saved_at_unix: u64) -> SaveSnapshot {
        SaveSnapshot {
            schema_version: 1,
            disc_id: disc_id.to_string(),
            script_name: script.to_string(),
            chapter_title: Some("Chapter 1".into()),
            last_speaker: Some("Speaker".into()),
            last_dialogue: text.to_string(),
            dialogue_preview: format!("Speaker: {text}"),
            play_time_secs: 42,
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

    fn write_synthetic_psp_save(dir: &Path, folder: &str, payload: &[u8]) {
        std::fs::create_dir_all(dir).unwrap();
        let entries = BTreeMap::from([
            ("CATEGORY".to_string(), SfoValue::String("MS".into())),
            (
                "SAVEDATA_DIRECTORY".to_string(),
                SfoValue::String(folder.into()),
            ),
            (
                "SAVEDATA_TITLE".to_string(),
                SfoValue::String("CLI Slot 1".into()),
            ),
            (
                "SAVEDATA_DETAIL".to_string(),
                SfoValue::String("Synthetic detail".into()),
            ),
            ("TITLE".to_string(), SfoValue::String("Test Game".into())),
        ]);
        let sfo = ParamSfo {
            version: 0x0000_0101,
            entries,
        };
        std::fs::write(dir.join("PARAM.SFO"), sfo.to_bytes()).unwrap();
        std::fs::write(dir.join("ICON0.PNG"), FAKE_PNG).unwrap();
        std::fs::write(dir.join("DATA.BIN"), payload).unwrap();
    }

    #[test]
    fn parses_all_save_subcommands_and_defaults() {
        let list_cli = Cli::try_parse_from([
            "ogw-cli",
            "save",
            "list",
            "--series",
            "ULJS-00185",
            "--save-dir",
            "/tmp/saves",
            "--extra-root",
            "/tmp/emu1",
            "--extra-root",
            "/tmp/emu2",
            "--include-media-installs",
            "--json",
        ])
        .unwrap();
        let Commands::Save {
            action:
                SaveCommands::List {
                    series,
                    save_dir,
                    extra_roots,
                    include_media_installs,
                    json,
                },
        } = list_cli.command
        else {
            panic!("expected Save::List");
        };
        assert_eq!(series.as_deref(), Some("ULJS-00185"));
        assert_eq!(save_dir.as_deref(), Some(Path::new("/tmp/saves")));
        assert_eq!(
            extra_roots,
            vec![PathBuf::from("/tmp/emu1"), PathBuf::from("/tmp/emu2")]
        );
        assert!(include_media_installs);
        assert!(json);

        let inspect_cli =
            Cli::try_parse_from(["ogw-cli", "save", "inspect", "backup.ogwsave.zip", "--json"])
                .unwrap();
        let Commands::Save {
            action: SaveCommands::Inspect { path, json },
        } = inspect_cli.command
        else {
            panic!("expected Save::Inspect");
        };
        assert_eq!(path, PathBuf::from("backup.ogwsave.zip"));
        assert!(json);

        let export_cli = Cli::try_parse_from([
            "ogw-cli",
            "save",
            "export",
            "ULJS-00186",
            "out.ogwsave.zip",
            "--save-dir",
            "/tmp/src",
            "--include-settings",
            "--no-native",
        ])
        .unwrap();
        let Commands::Save {
            action:
                SaveCommands::Export {
                    series_id,
                    output,
                    save_dir,
                    include_settings,
                    no_native,
                },
        } = export_cli.command
        else {
            panic!("expected Save::Export");
        };
        assert_eq!(series_id, "ULJS-00186");
        assert_eq!(output, PathBuf::from("out.ogwsave.zip"));
        assert_eq!(save_dir.as_deref(), Some(Path::new("/tmp/src")));
        assert!(include_settings);
        assert!(no_native);

        let import_default_cli =
            Cli::try_parse_from(["ogw-cli", "save", "import", "in.ogwsave.zip"]).unwrap();
        let Commands::Save {
            action:
                SaveCommands::Import {
                    input,
                    mode,
                    include_settings,
                    no_native,
                    dry_run,
                    ..
                },
        } = import_default_cli.command
        else {
            panic!("expected Save::Import");
        };
        assert_eq!(input, PathBuf::from("in.ogwsave.zip"));
        assert_eq!(mode, CliSaveImportMode::Merge);
        assert!(!include_settings);
        assert!(!no_native);
        assert!(!dry_run);

        let import_replace_cli = Cli::try_parse_from([
            "ogw-cli",
            "save",
            "import",
            "in.ogwsave.zip",
            "--series",
            "ULJS-00186",
            "--save-dir",
            "/tmp/dst",
            "--mode",
            "replace",
            "--include-settings",
            "--no-native",
            "--dry-run",
        ])
        .unwrap();
        let Commands::Save {
            action:
                SaveCommands::Import {
                    series,
                    save_dir,
                    mode,
                    include_settings,
                    no_native,
                    dry_run,
                    ..
                },
        } = import_replace_cli.command
        else {
            panic!("expected Save::Import");
        };
        assert_eq!(series.as_deref(), Some("ULJS-00186"));
        assert_eq!(save_dir.as_deref(), Some(Path::new("/tmp/dst")));
        assert_eq!(mode, CliSaveImportMode::Replace);
        assert!(include_settings);
        assert!(no_native);
        assert!(dry_run);

        let push_cli = Cli::try_parse_from([
            "ogw-cli",
            "save",
            "push-emulator",
            "ULJS-00186",
            "--target",
            "ppsspp",
            "--save-dir",
            "/tmp/vault",
            "--dest-dir",
            "/tmp/psp",
            "--folder",
            "ULJS00186DATA00",
            "--dry-run",
        ])
        .unwrap();
        let Commands::Save {
            action:
                SaveCommands::PushEmulator {
                    series_id,
                    target,
                    save_dir,
                    dest_dir,
                    folder,
                    dry_run,
                },
        } = push_cli.command
        else {
            panic!("expected Save::PushEmulator");
        };
        assert_eq!(series_id, "ULJS-00186");
        assert_eq!(target, CliEmulatorTarget::Ppsspp);
        assert_eq!(save_dir.as_deref(), Some(Path::new("/tmp/vault")));
        assert_eq!(dest_dir.as_deref(), Some(Path::new("/tmp/psp")));
        assert_eq!(folder.as_deref(), Some("ULJS00186DATA00"));
        assert!(dry_run);
    }

    #[test]
    fn bundle_export_inspect_dry_run_and_merge_import_roundtrip() {
        let tmp = TempDir::new("bundle_e2e");
        let src_dir = tmp.path().join("src_saves");
        let dst_dir = tmp.path().join("dst_saves");
        let bundle_path = tmp.path().join("backup.ogwsave.zip");

        let src_mgr = SaveManager::new(&src_dir);
        let mut src_sys = SystemSave::new("ULJS-00186");
        src_sys.global_vars.insert(1, 42);
        src_sys.unlocked_cgs.insert("ULJS-00186:CG_1".into());
        src_sys
            .read_messages_by_disc
            .insert("ULJS-00186".into(), BTreeSet::from([1, 2]));
        src_sys.updated_at_unix = 1_800_000_000;
        src_mgr.save_system_save(&src_sys).unwrap();
        src_mgr
            .save_slot(
                0,
                &make_snapshot("ULJS-00186", "S00", "Slot 0", 1_800_000_010),
            )
            .unwrap();
        std::fs::write(src_mgr.slot_thumbnail_path(0), FAKE_PNG).unwrap();

        let export_code = cmd_save(SaveCommands::Export {
            series_id: "ULJS-00185".into(),
            output: bundle_path.clone(),
            save_dir: Some(src_dir.clone()),
            include_settings: false,
            no_native: false,
        })
        .unwrap();
        assert_eq!(export_code, ExitCode::SUCCESS);
        assert!(bundle_path.is_file());

        let inspect_code = cmd_save(SaveCommands::Inspect {
            path: bundle_path.clone(),
            json: true,
        })
        .unwrap();
        assert_eq!(inspect_code, ExitCode::SUCCESS);

        // Corrupt bundle must fail inspection with ExitCode::FAILURE.
        let bad_bundle = tmp.path().join("corrupt.ogwsave.zip");
        std::fs::write(&bad_bundle, b"not-a-valid-zip").unwrap();
        let bad_code = cmd_save(SaveCommands::Inspect {
            path: bad_bundle,
            json: false,
        })
        .unwrap();
        assert_eq!(bad_code, ExitCode::FAILURE);

        // Seed destination save directory with an existing slot and older system.json.
        let dst_mgr = SaveManager::new(&dst_dir);
        let mut dst_sys = SystemSave::new("ULJS-00186");
        dst_sys.unlocked_cgs.insert("ULJS-00186:CG_EXISTING".into());
        dst_sys.updated_at_unix = 1_700_000_000;
        dst_mgr.save_system_save(&dst_sys).unwrap();
        dst_mgr
            .save_slot(
                1,
                &make_snapshot("ULJS-00186", "KEEP", "Keep 1", 1_700_000_005),
            )
            .unwrap();

        // Dry run must leave destination unchanged and create no backup dir.
        let dry_code = cmd_save(SaveCommands::Import {
            input: bundle_path.clone(),
            series: None,
            save_dir: Some(dst_dir.clone()),
            mode: CliSaveImportMode::Merge,
            include_settings: false,
            no_native: false,
            dry_run: true,
        })
        .unwrap();
        assert_eq!(dry_code, ExitCode::SUCCESS);
        assert!(!dst_mgr.slot_path(0).exists());
        assert!(!dst_dir.join("backups").exists());

        // Merge import must merge system.json, keep slot 1, write slot 0 + thumbnail, and back up.
        let merge_code = cmd_save(SaveCommands::Import {
            input: bundle_path,
            series: None,
            save_dir: Some(dst_dir.clone()),
            mode: CliSaveImportMode::Merge,
            include_settings: false,
            no_native: false,
            dry_run: false,
        })
        .unwrap();
        assert_eq!(merge_code, ExitCode::SUCCESS);
        assert!(dst_mgr.slot_path(0).is_file());
        assert!(dst_mgr.slot_path(1).is_file());
        assert_eq!(
            std::fs::read(dst_mgr.slot_thumbnail_path(0)).unwrap(),
            FAKE_PNG
        );
        let merged_sys = dst_mgr.load_system_save().unwrap().unwrap();
        assert!(merged_sys.unlocked_cgs.contains("ULJS-00186:CG_1"));
        assert!(merged_sys.unlocked_cgs.contains("ULJS-00186:CG_EXISTING"));
        assert!(dst_dir.join("backups").is_dir());
    }

    #[test]
    fn native_psp_inspect_import_and_push_emulator_roundtrip() {
        let tmp = TempDir::new("native_e2e");
        let emu_src_root = tmp.path().join("emu_src");
        let native_dir = emu_src_root
            .join("PSP")
            .join("SAVEDATA")
            .join("ULJS00186DATA00");
        write_synthetic_psp_save(&native_dir, "ULJS00186DATA00", b"native-payload-v1");

        let vault_save_dir = tmp.path().join("vault_saves");
        let emu_dst_root = tmp.path().join("emu_dst");
        let emu_dst_folder = emu_dst_root
            .join("PSP")
            .join("SAVEDATA")
            .join("ULJS00186DATA00");

        let list_code = cmd_save(SaveCommands::List {
            series: Some("ULJS-00185".into()),
            save_dir: Some(tmp.path().join("empty_local_root")),
            extra_roots: vec![emu_src_root],
            include_media_installs: false,
            json: true,
        })
        .unwrap();
        assert_eq!(list_code, ExitCode::SUCCESS);

        let inspect_code = cmd_save(SaveCommands::Inspect {
            path: native_dir.clone(),
            json: false,
        })
        .unwrap();
        assert_eq!(inspect_code, ExitCode::SUCCESS);

        let import_code = cmd_save(SaveCommands::Import {
            input: native_dir,
            series: None,
            save_dir: Some(vault_save_dir.clone()),
            mode: CliSaveImportMode::Merge,
            include_settings: false,
            no_native: false,
            dry_run: false,
        })
        .unwrap();
        assert_eq!(import_code, ExitCode::SUCCESS);
        assert!(vault_save_dir
            .join("native_imports")
            .join("psp")
            .join("ULJS00186DATA00")
            .join("DATA.BIN")
            .is_file());

        // Seed existing destination folder so push-emulator creates a pre-push backup.
        write_synthetic_psp_save(&emu_dst_folder, "ULJS00186DATA00", b"old-emu-payload");

        let push_code = cmd_save(SaveCommands::PushEmulator {
            series_id: "ULJS-00186".into(),
            target: CliEmulatorTarget::Ppsspp,
            save_dir: Some(vault_save_dir.clone()),
            dest_dir: Some(emu_dst_root),
            folder: Some("ULJS00186DATA00".into()),
            dry_run: false,
        })
        .unwrap();
        assert_eq!(push_code, ExitCode::SUCCESS);
        assert_eq!(
            std::fs::read(emu_dst_folder.join("DATA.BIN")).unwrap(),
            b"native-payload-v1"
        );

        let backups_root = vault_save_dir.join("backups");
        let backup_entries: Vec<_> = std::fs::read_dir(&backups_root)
            .unwrap()
            .flatten()
            .collect();
        assert_eq!(backup_entries.len(), 1);
        assert_eq!(
            std::fs::read(
                backup_entries[0]
                    .path()
                    .join("ULJS00186DATA00")
                    .join("DATA.BIN")
            )
            .unwrap(),
            b"old-emu-payload"
        );
    }
}
