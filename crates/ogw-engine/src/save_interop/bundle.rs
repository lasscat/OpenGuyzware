use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use ogw_vfs::{format_disc_id, sanitize_zip_entry_path, ZipArchive, ZipCompression, ZipWriter};
use serde::{Deserialize, Serialize};

use crate::profile::canonical_series_save_id;
use crate::save::{SaveManager, SaveSnapshot, SystemSave};
use crate::settings::UserSettings;

use super::{
    backup_series_save_dir, clear_series_core_saves, is_quicksave_artifact_filename,
    is_slot_artifact_filename, is_slot_json_filename, is_slot_png_filename, merge_system_saves,
    sha256_hex, write_bytes_atomic, SaveImportMode,
};

/// Current portable `.ogwsave.zip` bundle manifest schema version.
pub const SAVE_BUNDLE_FORMAT_VERSION: u32 = 1;
/// Canonical filename suffix for OpenGuyzware portable save bundles.
pub const SAVE_BUNDLE_EXTENSION: &str = ".ogwsave.zip";

const MAX_MANIFEST_BYTES: u64 = 8 * 1024 * 1024;
const MAX_BUNDLE_ENTRY_BYTES: u64 = 512 * 1024 * 1024;

/// Single file entry recorded inside a `.ogwsave.zip` bundle manifest.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveBundleFileEntry {
    pub path: String,
    pub size_bytes: u64,
    pub sha256_hex: String,
}

/// Top-level `manifest.json` metadata stored inside a `.ogwsave.zip` bundle.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveBundleManifest {
    pub format_version: u32,
    pub series_id: String,
    #[serde(default)]
    pub disc_ids: Vec<String>,
    pub exported_at_unix: u64,
    #[serde(default)]
    pub includes_settings: bool,
    #[serde(default)]
    pub includes_native_vault: bool,
    #[serde(default)]
    pub files: Vec<SaveBundleFileEntry>,
}

/// Controls optional content included when exporting a `.ogwsave.zip` bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveBundleExportOptions {
    pub include_settings: bool,
    pub include_native_vault: bool,
}

impl Default for SaveBundleExportOptions {
    fn default() -> Self {
        Self {
            include_settings: false,
            include_native_vault: true,
        }
    }
}

/// Summary returned after successfully writing a `.ogwsave.zip` bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveBundleExportResult {
    pub output_path: PathBuf,
    pub series_id: String,
    pub file_count: usize,
    pub slot_count: usize,
    pub has_quicksave: bool,
    pub has_system_save: bool,
    pub native_file_count: usize,
}

/// Controls how a `.ogwsave.zip` bundle is imported into a local series save directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveBundleImportOptions {
    pub target_series_id: Option<String>,
    pub mode: SaveImportMode,
    pub import_settings: bool,
    pub import_native_vault: bool,
    pub dry_run: bool,
}

impl Default for SaveBundleImportOptions {
    fn default() -> Self {
        Self {
            target_series_id: None,
            mode: SaveImportMode::Merge,
            import_settings: false,
            import_native_vault: true,
            dry_run: false,
        }
    }
}

/// Summary returned after inspecting/importing a `.ogwsave.zip` bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveBundleImportResult {
    pub series_id: String,
    pub backup_dir: Option<PathBuf>,
    pub imported_slots: Vec<usize>,
    pub imported_quicksave: bool,
    pub merged_system_save: bool,
    pub imported_settings: bool,
    pub imported_native_files: usize,
    pub warnings: Vec<String>,
    pub dry_run: bool,
}

/// Returns `true` when `path` ends with `.ogwsave.zip` (case-insensitively) or is a readable
/// ZIP archive containing a `manifest.json` with `format_version` and `series_id`.
pub fn is_save_bundle_path(path: &Path) -> bool {
    if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
        if name.to_ascii_lowercase().ends_with(SAVE_BUNDLE_EXTENSION) {
            return true;
        }
    }
    if !path.is_file() {
        return false;
    }
    let Ok(mut arc) = ZipArchive::open_file(path) else {
        return false;
    };
    let Some(entry) = arc.find("manifest.json").cloned() else {
        return false;
    };
    let Ok(bytes) = arc.read_entry_capped(&entry, MAX_MANIFEST_BYTES) else {
        return false;
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return false;
    };
    value
        .get("format_version")
        .and_then(|v| v.as_u64())
        .is_some()
        && value.get("series_id").and_then(|v| v.as_str()).is_some()
}

/// Exports a local OpenGuyzware series save directory into a portable `.ogwsave.zip` bundle.
pub fn export_save_bundle(
    series_id: &str,
    save_manager: &SaveManager,
    output_path: &Path,
    opts: &SaveBundleExportOptions,
) -> Result<SaveBundleExportResult, String> {
    let save_dir = save_manager.save_dir();
    if !save_dir.is_dir() {
        return Err(format!(
            "save directory does not exist: {}",
            save_dir.display()
        ));
    }

    let trimmed_id = series_id.trim();
    let canonical_id = if trimmed_id.is_empty() {
        "unknown".to_string()
    } else {
        canonical_series_save_id(trimmed_id)
    };

    let mut files_to_pack: Vec<(String, PathBuf)> = Vec::new();
    let mut disc_ids: BTreeSet<String> = BTreeSet::new();
    let mut slot_count = 0usize;
    let mut has_quicksave = false;
    let mut has_system_save = false;
    let mut includes_settings = false;
    let mut native_file_count = 0usize;

    let system_path = save_manager.system_save_path();
    if system_path.is_file() {
        has_system_save = true;
        if let Ok(Some(sys)) = save_manager.load_system_save() {
            for k in sys.read_messages_by_disc.keys() {
                disc_ids.insert(format_disc_id(k));
            }
            for k in sys.visited_choices_by_disc.keys() {
                disc_ids.insert(format_disc_id(k));
            }
            for k in sys.visited_flowchart_nodes_by_disc.keys() {
                disc_ids.insert(format_disc_id(k));
            }
            if let Some(last) = sys.last_disc_id {
                disc_ids.insert(format_disc_id(&last));
            }
        }
        files_to_pack.push(("system.json".to_string(), system_path));
    }

    let quicksave_path = save_manager.quicksave_path();
    if quicksave_path.is_file() {
        has_quicksave = true;
        if let Ok(snap) = save_manager.quick_load() {
            if !snap.disc_id.trim().is_empty() {
                disc_ids.insert(format_disc_id(&snap.disc_id));
            }
        }
        files_to_pack.push(("quicksave.json".to_string(), quicksave_path));
    }

    let quicksave_png = save_manager.quicksave_thumbnail_path();
    if quicksave_png.is_file() {
        files_to_pack.push(("quicksave.png".to_string(), quicksave_png));
    }

    let mut slot_json_files: Vec<(usize, String, PathBuf)> = Vec::new();
    let mut slot_png_files: Vec<(usize, String, PathBuf)> = Vec::new();
    let entries = std::fs::read_dir(save_dir)
        .map_err(|e| format!("failed to read save dir {}: {e}", save_dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(slot) = is_slot_json_filename(name) {
            slot_json_files.push((slot, name.to_string(), path));
        } else if let Some(slot) = is_slot_png_filename(name) {
            slot_png_files.push((slot, name.to_string(), path));
        }
    }
    slot_json_files.sort_by_key(|(slot, name, _)| (*slot, name.clone()));
    slot_png_files.sort_by_key(|(slot, name, _)| (*slot, name.clone()));

    for (_, name, path) in slot_json_files {
        slot_count += 1;
        if let Ok(json) = std::fs::read_to_string(&path) {
            if let Ok(snap) = SaveSnapshot::from_json(&json) {
                if !snap.disc_id.trim().is_empty() {
                    disc_ids.insert(format_disc_id(&snap.disc_id));
                }
            }
        }
        files_to_pack.push((name, path));
    }
    for (_, name, path) in slot_png_files {
        files_to_pack.push((name, path));
    }

    if opts.include_settings {
        let settings_path = save_manager.settings_path();
        if settings_path.is_file() {
            includes_settings = true;
            files_to_pack.push(("settings.json".to_string(), settings_path));
        }
    }

    if opts.include_native_vault {
        let native_root = save_dir.join("native_imports");
        if native_root.is_dir() {
            let mut native_files = Vec::new();
            collect_relative_files(&native_root, "native_imports", &mut native_files)?;
            native_files.sort_by(|a, b| a.0.cmp(&b.0));
            native_file_count = native_files.len();
            files_to_pack.extend(native_files);
        }
    }

    if files_to_pack.is_empty() {
        return Err(format!(
            "no save files found to export in {}",
            save_dir.display()
        ));
    }

    let mut writer = ZipWriter::new();
    let mut manifest_files = Vec::with_capacity(files_to_pack.len());

    for (rel_path, fs_path) in &files_to_pack {
        let data = std::fs::read(fs_path)
            .map_err(|e| format!("failed to read {}: {e}", fs_path.display()))?;
        let digest = sha256_hex(&data);
        writer
            .add_file(rel_path, &data, ZipCompression::Deflated)
            .map_err(|e| format!("failed to add {rel_path} to bundle: {e}"))?;
        manifest_files.push(SaveBundleFileEntry {
            path: rel_path.clone(),
            size_bytes: data.len() as u64,
            sha256_hex: digest,
        });
    }

    let manifest = SaveBundleManifest {
        format_version: SAVE_BUNDLE_FORMAT_VERSION,
        series_id: canonical_id.clone(),
        disc_ids: disc_ids.into_iter().collect(),
        exported_at_unix: SaveSnapshot::now_unix(),
        includes_settings,
        includes_native_vault: native_file_count > 0,
        files: manifest_files,
    };

    let manifest_json = serde_json::to_vec_pretty(&manifest)
        .map_err(|e| format!("failed to serialize bundle manifest: {e}"))?;
    writer
        .add_file("manifest.json", &manifest_json, ZipCompression::Deflated)
        .map_err(|e| format!("failed to write manifest.json into bundle: {e}"))?;

    writer
        .write_to_path(output_path)
        .map_err(|e| format!("failed to write bundle {}: {e}", output_path.display()))?;

    Ok(SaveBundleExportResult {
        output_path: output_path.to_path_buf(),
        series_id: canonical_id,
        file_count: files_to_pack.len(),
        slot_count,
        has_quicksave,
        has_system_save,
        native_file_count,
    })
}

/// Opens a `.ogwsave.zip` bundle, validates `manifest.json`, and verifies the exact size and
/// SHA-256 digest of every listed file inside the archive.
pub fn inspect_save_bundle(bundle_path: &Path) -> Result<SaveBundleManifest, String> {
    let mut arc = ZipArchive::open_file(bundle_path)
        .map_err(|e| format!("failed to open save bundle {}: {e}", bundle_path.display()))?;

    let manifest_entry = arc
        .find("manifest.json")
        .cloned()
        .ok_or_else(|| "save bundle is missing manifest.json".to_string())?;
    let manifest_bytes = arc
        .read_entry_capped(&manifest_entry, MAX_MANIFEST_BYTES)
        .map_err(|e| format!("failed to read manifest.json: {e}"))?;
    let manifest: SaveBundleManifest = serde_json::from_slice(&manifest_bytes)
        .map_err(|e| format!("invalid manifest.json: {e}"))?;

    if manifest.format_version != SAVE_BUNDLE_FORMAT_VERSION {
        return Err(format!(
            "unsupported save bundle format_version {} (expected {SAVE_BUNDLE_FORMAT_VERSION})",
            manifest.format_version
        ));
    }
    if manifest.series_id.trim().is_empty() {
        return Err("save bundle manifest has empty series_id".to_string());
    }

    let mut seen_ci = BTreeSet::new();
    for file_entry in &manifest.files {
        validate_manifest_relative_path(&file_entry.path)?;
        let lower = file_entry.path.to_ascii_lowercase();
        if lower == "manifest.json" {
            return Err("manifest.json must not list itself in files".to_string());
        }
        if !seen_ci.insert(lower) {
            return Err(format!(
                "duplicate file entry in manifest: {}",
                file_entry.path
            ));
        }
        let zip_entry = arc
            .find(&file_entry.path)
            .cloned()
            .ok_or_else(|| format!("bundle is missing listed file: {}", file_entry.path))?;
        if zip_entry.is_dir {
            return Err(format!(
                "bundle entry listed as file is a directory: {}",
                file_entry.path
            ));
        }
        let payload = arc
            .read_entry_capped(&zip_entry, MAX_BUNDLE_ENTRY_BYTES)
            .map_err(|e| format!("failed to read bundle entry {}: {e}", file_entry.path))?;
        if payload.len() as u64 != file_entry.size_bytes {
            return Err(format!(
                "size mismatch for {} (expected {} bytes, got {})",
                file_entry.path,
                file_entry.size_bytes,
                payload.len()
            ));
        }
        let actual_sha = sha256_hex(&payload);
        if !actual_sha.eq_ignore_ascii_case(&file_entry.sha256_hex) {
            return Err(format!(
                "SHA-256 mismatch for {} (expected {}, got {actual_sha})",
                file_entry.path, file_entry.sha256_hex
            ));
        }
    }

    Ok(manifest)
}

/// Verifies and imports a `.ogwsave.zip` bundle into `save_manager`, creating an automatic
/// timestamped safety backup before modifying disk unless `opts.dry_run` is `true`.
pub fn import_save_bundle(
    bundle_path: &Path,
    save_manager: &SaveManager,
    opts: &SaveBundleImportOptions,
) -> Result<SaveBundleImportResult, String> {
    let manifest = inspect_save_bundle(bundle_path)?;

    let effective_series_id = opts
        .target_series_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(canonical_series_save_id)
        .unwrap_or_else(|| canonical_series_save_id(&manifest.series_id));

    let mut arc = ZipArchive::open_file(bundle_path).map_err(|e| {
        format!(
            "failed to reopen save bundle {}: {e}",
            bundle_path.display()
        )
    })?;

    let mut warnings = Vec::new();
    let existing_system = if opts.mode == SaveImportMode::Merge {
        save_manager.load_system_save().ok().flatten()
    } else {
        None
    };

    let backup_dir = if opts.dry_run {
        None
    } else {
        let backed_up = backup_series_save_dir(save_manager.save_dir(), "pre_bundle_import")?;
        std::fs::create_dir_all(save_manager.save_dir()).map_err(|e| {
            format!(
                "failed to create save dir {}: {e}",
                save_manager.save_dir().display()
            )
        })?;
        if opts.mode == SaveImportMode::Replace {
            clear_series_core_saves(save_manager.save_dir())?;
        }
        backed_up
    };

    let mut imported_slots = Vec::new();
    let mut imported_quicksave = false;
    let mut merged_system_save = false;
    let mut imported_settings = false;
    let mut imported_native_files = 0usize;

    for file_entry in &manifest.files {
        let rel = &file_entry.path;
        let zip_entry = arc
            .find(rel)
            .cloned()
            .ok_or_else(|| format!("bundle entry disappeared: {rel}"))?;
        let bytes = arc
            .read_entry_capped(&zip_entry, MAX_BUNDLE_ENTRY_BYTES)
            .map_err(|e| format!("failed to read {rel}: {e}"))?;

        let lower = rel.to_ascii_lowercase();
        if lower == "system.json" {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("system.json is not valid UTF-8: {e}"))?;
            let incoming = SystemSave::from_json(text)
                .map_err(|e| format!("invalid system.json in bundle: {e}"))?;
            let final_sys = if let Some(ref existing) = existing_system {
                merge_system_saves(existing, &incoming, &effective_series_id)
            } else {
                let mut replaced = incoming;
                replaced.schema_version = 1;
                replaced.series_id = effective_series_id.clone();
                replaced
            };
            if !opts.dry_run {
                save_manager
                    .save_system_save(&final_sys)
                    .map_err(|e| format!("failed to write system.json: {e}"))?;
            }
            merged_system_save = true;
        } else if lower == "settings.json" {
            if !opts.import_settings {
                continue;
            }
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("settings.json is not valid UTF-8: {e}"))?;
            let settings = UserSettings::from_json(text)
                .map_err(|e| format!("invalid settings.json in bundle: {e}"))?;
            if !opts.dry_run {
                save_manager
                    .save_settings(&settings)
                    .map_err(|e| format!("failed to write settings.json: {e}"))?;
            }
            imported_settings = true;
        } else if lower == "quicksave.json" {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("quicksave.json is not valid UTF-8: {e}"))?;
            SaveSnapshot::from_json(text)
                .map_err(|e| format!("invalid quicksave.json in bundle: {e}"))?;
            if opts.mode == SaveImportMode::Merge && save_manager.quicksave_path().is_file() {
                warnings.push("Replaced existing quicksave.json".to_string());
            }
            if !opts.dry_run {
                write_bytes_atomic(&save_manager.quicksave_path(), &bytes)?;
            }
            imported_quicksave = true;
        } else if lower == "quicksave.png" {
            if !opts.dry_run {
                write_bytes_atomic(&save_manager.quicksave_thumbnail_path(), &bytes)?;
            }
        } else if let Some(slot) = is_slot_json_filename(rel) {
            let text = std::str::from_utf8(&bytes)
                .map_err(|e| format!("{rel} is not valid UTF-8: {e}"))?;
            SaveSnapshot::from_json(text).map_err(|e| format!("invalid {rel} in bundle: {e}"))?;
            if opts.mode == SaveImportMode::Merge && save_manager.slot_path(slot).is_file() {
                warnings.push(format!("Replaced existing slot {:02}", slot));
            }
            if !opts.dry_run {
                write_bytes_atomic(&save_manager.slot_path(slot), &bytes)?;
            }
            imported_slots.push(slot);
        } else if let Some(slot) = is_slot_png_filename(rel) {
            if !opts.dry_run {
                write_bytes_atomic(&save_manager.slot_thumbnail_path(slot), &bytes)?;
            }
        } else if lower.starts_with("native_imports/") {
            if !opts.import_native_vault {
                continue;
            }
            let clean = sanitize_zip_entry_path(rel)
                .ok_or_else(|| format!("unsafe native vault path in bundle: {rel}"))?;
            let component_count = Path::new(&clean).components().count();
            if !clean.starts_with("native_imports/") || component_count < 3 {
                return Err(format!("invalid native vault entry path in bundle: {rel}"));
            }
            if !opts.dry_run {
                let dest = save_manager.save_dir().join(&clean);
                write_bytes_atomic(&dest, &bytes)?;
            }
            imported_native_files += 1;
        } else if is_slot_artifact_filename(rel) || is_quicksave_artifact_filename(rel) {
            if !opts.dry_run {
                write_bytes_atomic(&save_manager.save_dir().join(rel), &bytes)?;
            }
        } else {
            warnings.push(format!("Skipped unrecognized bundle entry: {rel}"));
        }
    }

    imported_slots.sort_unstable();
    imported_slots.dedup();

    Ok(SaveBundleImportResult {
        series_id: effective_series_id,
        backup_dir,
        imported_slots,
        imported_quicksave,
        merged_system_save,
        imported_settings,
        imported_native_files,
        warnings,
        dry_run: opts.dry_run,
    })
}

fn validate_manifest_relative_path(path: &str) -> Result<(), String> {
    if path.is_empty()
        || path.starts_with('/')
        || path.starts_with('\\')
        || path.ends_with('/')
        || path.ends_with('\\')
        || path.contains('\\')
    {
        return Err(format!("invalid path in bundle manifest: {path:?}"));
    }
    let clean = sanitize_zip_entry_path(path)
        .ok_or_else(|| format!("unsafe path in bundle manifest: {path:?}"))?;
    if clean != path {
        return Err(format!("non-canonical path in bundle manifest: {path:?}"));
    }
    Ok(())
}

fn collect_relative_files(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<(String, PathBuf)>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(dir)
        .map_err(|e| format!("failed to read directory {}: {e}", dir.display()))?;
    for entry in entries.flatten() {
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = format!("{prefix}/{name}");
        if file_type.is_dir() {
            collect_relative_files(&path, &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, path));
        }
    }
    Ok(())
}
