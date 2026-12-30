pub mod adapters;
pub mod bundle;
pub mod emulator_dirs;
pub mod native;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_vfs::format_disc_id;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::save::{default_user_data_dir, SaveManager, SaveSnapshot, SystemSave};

pub use adapters::{
    ConversionFidelity, NativeAdapterImport, NativeSaveAdapter, NativeSaveAdapterRegistry,
};
pub use bundle::{
    export_save_bundle, import_save_bundle, inspect_save_bundle, is_save_bundle_path,
    SaveBundleExportOptions, SaveBundleExportResult, SaveBundleFileEntry, SaveBundleImportOptions,
    SaveBundleImportResult, SaveBundleManifest, SAVE_BUNDLE_EXTENSION, SAVE_BUNDLE_FORMAT_VERSION,
};
pub use emulator_dirs::{
    detect_ppsspp_memstick_dirs, detect_rpcs3_data_dirs, detect_vita3k_fs_roots,
    ppsspp_savedata_dir, read_ppsspp_encrypt_save_flag, rpcs3_savedata_roots,
    vita3k_savedata_roots,
};
pub use native::{
    import_native_save_dir, import_native_save_dir_with_registry, inspect_native_save_dir,
    inspect_native_save_dir_with_encrypt_hint, is_native_save_dir, list_vaulted_native_saves,
    push_native_save_to_emulator, scan_emulator_saves, NativeEncryptionStatus, NativeImportOptions,
    NativeImportResult, NativePayloadFile, NativePushResult, NativeSaveEntry, NativeSavePlatform,
    NativeVaultEntry,
};

static ATOMIC_TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Strategy used when importing a save bundle or native save into an existing series save folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SaveImportMode {
    /// Union-merges `system.json` progress and keeps existing slots that are absent in the import.
    #[default]
    Merge,
    /// Replaces existing story slots, quicksave, and `system.json` (after creating a safety backup).
    Replace,
}

/// High-level summary of a local OpenGuyzware series save directory.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SeriesSaveSummary {
    pub series_id: String,
    pub save_dir: PathBuf,
    pub slot_count: usize,
    pub has_quicksave: bool,
    pub has_system_save: bool,
    pub has_settings: bool,
    pub read_message_count: usize,
    pub unlocked_cg_count: usize,
    pub unlocked_bgm_count: usize,
    pub cleared_ending_count: usize,
    pub native_vault_count: usize,
    pub last_updated_unix: u64,
}

/// Builds a [`SeriesSaveSummary`] by inspecting files in `save_manager.save_dir()`.
pub fn summarize_series_saves(series_id: &str, save_manager: &SaveManager) -> SeriesSaveSummary {
    let save_dir = save_manager.save_dir().to_path_buf();
    let mut summary = SeriesSaveSummary {
        series_id: series_id.to_string(),
        save_dir: save_dir.clone(),
        ..Default::default()
    };

    if !save_dir.is_dir() {
        return summary;
    }

    if let Ok(entries) = std::fs::read_dir(&save_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if is_slot_json_filename(name).is_some() {
                if let Ok(json) = std::fs::read_to_string(&path) {
                    if let Ok(snap) = SaveSnapshot::from_json(&json) {
                        summary.slot_count += 1;
                        summary.last_updated_unix =
                            summary.last_updated_unix.max(snap.saved_at_unix);
                    }
                }
            }
        }
    }

    let quicksave_path = save_manager.quicksave_path();
    if quicksave_path.is_file() {
        summary.has_quicksave = true;
        if let Ok(snap) = save_manager.quick_load() {
            summary.last_updated_unix = summary.last_updated_unix.max(snap.saved_at_unix);
        }
    }

    if let Ok(Some(sys)) = save_manager.load_system_save() {
        summary.has_system_save = true;
        summary.read_message_count = sys.read_messages_by_disc.values().map(BTreeSet::len).sum();
        summary.unlocked_cg_count = sys.unlocked_cgs.len();
        summary.unlocked_bgm_count = sys.unlocked_bgms.len();
        summary.cleared_ending_count = sys.cleared_endings.len();
        summary.last_updated_unix = summary.last_updated_unix.max(sys.updated_at_unix);
    }

    summary.has_settings = save_manager.settings_path().is_file();
    summary.native_vault_count = count_native_vault_folders(&save_dir);
    summary
}

/// Lists all local series save folders under `custom_root` or
/// `<default_user_data_dir>/OpenGuyzware/saves/`.
pub fn list_local_series_saves(custom_root: Option<&Path>) -> Vec<SeriesSaveSummary> {
    let root = custom_root
        .map(PathBuf::from)
        .unwrap_or_else(|| default_user_data_dir().join("OpenGuyzware").join("saves"));
    if !root.is_dir() {
        return Vec::new();
    }

    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&root) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if name.starts_with('.') {
                continue;
            }
            out.push(summarize_series_saves(name, &SaveManager::new(&path)));
        }
    }

    out.sort_by(|a, b| {
        b.last_updated_unix
            .cmp(&a.last_updated_unix)
            .then_with(|| a.series_id.cmp(&b.series_id))
    });
    out
}

/// Union-merges two [`SystemSave`] records for `target_series_id` without losing unlocked
/// gallery items, endings, read messages, visited choices, or flowchart nodes.
///
/// For `global_vars`, `incoming` wins on conflicting keys when
/// `incoming.updated_at_unix >= existing.updated_at_unix`; otherwise `existing` wins while
/// still inserting keys only present in `incoming`.
pub fn merge_system_saves(
    existing: &SystemSave,
    incoming: &SystemSave,
    target_series_id: &str,
) -> SystemSave {
    let incoming_newer = incoming.updated_at_unix >= existing.updated_at_unix;

    let mut global_vars = BTreeMap::new();
    if incoming_newer {
        global_vars.extend(existing.global_vars.iter().map(|(&k, &v)| (k, v)));
        global_vars.extend(incoming.global_vars.iter().map(|(&k, &v)| (k, v)));
    } else {
        global_vars.extend(incoming.global_vars.iter().map(|(&k, &v)| (k, v)));
        global_vars.extend(existing.global_vars.iter().map(|(&k, &v)| (k, v)));
    }

    let mut visited_choices_by_disc: BTreeMap<String, BTreeMap<usize, BTreeSet<usize>>> =
        BTreeMap::new();
    for src in [
        &existing.visited_choices_by_disc,
        &incoming.visited_choices_by_disc,
    ] {
        for (disc, choices) in src {
            let disc_key = format_disc_id(disc);
            let dst_choices = visited_choices_by_disc.entry(disc_key).or_default();
            for (&choice_id, opts) in choices {
                dst_choices
                    .entry(choice_id)
                    .or_default()
                    .extend(opts.iter().copied());
            }
        }
    }

    let mut read_messages_by_disc: BTreeMap<String, BTreeSet<usize>> = BTreeMap::new();
    for src in [
        &existing.read_messages_by_disc,
        &incoming.read_messages_by_disc,
    ] {
        for (disc, msgs) in src {
            let disc_key = format_disc_id(disc);
            read_messages_by_disc
                .entry(disc_key)
                .or_default()
                .extend(msgs.iter().copied());
        }
    }

    let mut visited_flowchart_nodes_by_disc: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for src in [
        &existing.visited_flowchart_nodes_by_disc,
        &incoming.visited_flowchart_nodes_by_disc,
    ] {
        for (disc, nodes) in src {
            let disc_key = format_disc_id(disc);
            visited_flowchart_nodes_by_disc
                .entry(disc_key)
                .or_default()
                .extend(nodes.iter().cloned());
        }
    }

    let mut cleared_endings = existing.cleared_endings.clone();
    cleared_endings.extend(incoming.cleared_endings.iter().cloned());

    let mut unlocked_cgs = existing.unlocked_cgs.clone();
    unlocked_cgs.extend(incoming.unlocked_cgs.iter().cloned());

    let mut unlocked_bgms = existing.unlocked_bgms.clone();
    unlocked_bgms.extend(incoming.unlocked_bgms.iter().cloned());

    let last_disc_id = if incoming_newer {
        incoming
            .last_disc_id
            .clone()
            .or_else(|| existing.last_disc_id.clone())
    } else {
        existing
            .last_disc_id
            .clone()
            .or_else(|| incoming.last_disc_id.clone())
    };

    let updated_at_unix = existing
        .updated_at_unix
        .max(incoming.updated_at_unix)
        .max(SaveSnapshot::now_unix());

    SystemSave {
        schema_version: 1,
        series_id: target_series_id.to_string(),
        global_vars,
        visited_choices_by_disc,
        read_messages_by_disc,
        cleared_endings,
        unlocked_cgs,
        unlocked_bgms,
        visited_flowchart_nodes_by_disc,
        last_disc_id,
        updated_at_unix,
    }
}

/// Backs up `system.json`, `settings.json`, `quicksave.*`, `slot_*.*`, and `native_imports/`
/// (never recursively copying `backups/`) into `<save_dir>/backups/<label>_<timestamp>/`.
///
/// Returns `Ok(None)` when there is nothing to back up.
pub fn backup_series_save_dir(save_dir: &Path, label: &str) -> Result<Option<PathBuf>, String> {
    if !save_dir.is_dir() {
        return Ok(None);
    }

    let mut files_to_copy = Vec::new();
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
        if is_series_backup_file(name) {
            files_to_copy.push((name.to_string(), path));
        }
    }

    let native_imports_dir = save_dir.join("native_imports");
    let has_native_imports = dir_has_any_entry(&native_imports_dir);

    if files_to_copy.is_empty() && !has_native_imports {
        return Ok(None);
    }

    let backup_root = save_dir.join("backups");
    let dest = unique_backup_dir(&backup_root, label);
    std::fs::create_dir_all(&dest)
        .map_err(|e| format!("failed to create backup dir {}: {e}", dest.display()))?;

    for (name, src) in files_to_copy {
        let dst = dest.join(name);
        std::fs::copy(&src, &dst).map_err(|e| {
            format!(
                "failed to back up {} to {}: {e}",
                src.display(),
                dst.display()
            )
        })?;
    }

    if has_native_imports {
        copy_dir_recursive(&native_imports_dir, &dest.join("native_imports"))?;
    }

    Ok(Some(dest))
}

/// Copies `src_dir` recursively into `<backup_root>/<label>_<timestamp>/` when `src_dir`
/// exists and contains at least one entry.
pub fn backup_directory_to(
    src_dir: &Path,
    backup_root: &Path,
    label: &str,
) -> Result<Option<PathBuf>, String> {
    if !dir_has_any_entry(src_dir) {
        return Ok(None);
    }
    let dest = unique_backup_dir(backup_root, label);
    copy_dir_recursive(src_dir, &dest)?;
    Ok(Some(dest))
}

/// Recursively copies regular files and subdirectories from `src` to `dst`, returning the
/// number of copied files. Symlinks are skipped to avoid escaping source directories.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, String> {
    if !src.is_dir() {
        return Err(format!("source directory not found: {}", src.display()));
    }
    std::fs::create_dir_all(dst)
        .map_err(|e| format!("failed to create directory {}: {e}", dst.display()))?;

    let mut copied = 0usize;
    let entries = std::fs::read_dir(src)
        .map_err(|e| format!("failed to read directory {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if file_type.is_dir() {
            copied += copy_dir_recursive(&src_path, &dst_path)?;
        } else if file_type.is_file() {
            std::fs::copy(&src_path, &dst_path).map_err(|e| {
                format!(
                    "failed to copy {} to {}: {e}",
                    src_path.display(),
                    dst_path.display()
                )
            })?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Sanitizes a single path component for safe cross-platform filesystem use.
pub fn sanitize_path_component(raw: &str) -> String {
    let replaced: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = replaced.trim_matches(|c| c == '.' || c == ' ');
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "unnamed".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Computes the lowercase hexadecimal SHA-256 digest of `data`.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write;
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex
}

pub(crate) fn is_slot_json_filename(name: &str) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("slot_")?;
    let digits = rest.strip_suffix(".json")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

pub(crate) fn is_slot_png_filename(name: &str) -> Option<usize> {
    let lower = name.to_ascii_lowercase();
    let rest = lower.strip_prefix("slot_")?;
    let digits = rest.strip_suffix(".png")?;
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

pub(crate) fn is_slot_artifact_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("slot_") && !lower.ends_with(".tmp") && lower.contains('.')
}

pub(crate) fn is_quicksave_artifact_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("quicksave.") && !lower.ends_with(".tmp")
}

fn is_series_backup_file(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".tmp") {
        return false;
    }
    lower == "system.json"
        || lower == "settings.json"
        || is_quicksave_artifact_filename(&lower)
        || is_slot_artifact_filename(&lower)
}

pub(crate) fn clear_series_core_saves(save_dir: &Path) -> Result<(), String> {
    if !save_dir.is_dir() {
        return Ok(());
    }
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
        let lower = name.to_ascii_lowercase();
        if lower == "system.json"
            || is_quicksave_artifact_filename(&lower)
            || is_slot_artifact_filename(&lower)
        {
            std::fs::remove_file(&path)
                .map_err(|e| format!("failed to remove {}: {e}", path.display()))?;
        }
    }
    Ok(())
}

pub(crate) fn write_bytes_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy())
        .ok_or_else(|| format!("destination path has no file name: {}", path.display()))?;
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("failed to create directory {}: {e}", parent.display()))?;
    let seq = ATOMIC_TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{file_name}.tmp.{}.{seq}", std::process::id()));
    if let Err(err) = std::fs::write(&tmp, data) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("failed to write {}: {err}", tmp.display()));
    }
    if let Err(err) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!(
            "failed to rename {} to {}: {err}",
            tmp.display(),
            path.display()
        ));
    }
    Ok(())
}

pub(crate) fn unique_backup_dir(backup_root: &Path, label: &str) -> PathBuf {
    let clean_label = sanitize_path_component(label);
    let ts = format_compact_timestamp(SaveSnapshot::now_unix());
    let base_name = format!("{clean_label}_{ts}");
    let first = backup_root.join(&base_name);
    if !first.exists() {
        return first;
    }
    for idx in 1..10_000usize {
        let candidate = backup_root.join(format!("{base_name}_{idx}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    backup_root.join(format!("{base_name}_{nanos}"))
}

pub(crate) fn format_compact_timestamp(unix_secs: u64) -> String {
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;

    // Civil date from Unix days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}{mo:02}{d:02}_{h:02}{m:02}{s:02}")
}

fn dir_has_any_entry(dir: &Path) -> bool {
    dir.is_dir()
        && std::fs::read_dir(dir)
            .ok()
            .and_then(|mut it| it.next())
            .is_some()
}

fn count_native_vault_folders(save_dir: &Path) -> usize {
    let root = save_dir.join("native_imports");
    if !root.is_dir() {
        return 0;
    }
    let mut count = 0usize;
    if let Ok(platforms) = std::fs::read_dir(&root) {
        for plat in platforms.flatten() {
            let plat_path = plat.path();
            if !plat_path.is_dir() {
                continue;
            }
            if let Ok(folders) = std::fs::read_dir(&plat_path) {
                for folder in folders.flatten() {
                    if folder.path().is_dir() {
                        count += 1;
                    }
                }
            }
        }
    }
    count
}
