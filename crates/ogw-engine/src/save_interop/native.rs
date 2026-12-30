use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use ogw_vfs::{format_disc_id, normalize_disc_id, ParamSfo};
use serde::{Deserialize, Serialize};

use crate::profile::canonical_series_save_id;
use crate::save::SaveManager;

use super::adapters::{ConversionFidelity, NativeSaveAdapterRegistry};
use super::emulator_dirs::{
    detect_ppsspp_memstick_dirs, detect_rpcs3_data_dirs, detect_vita3k_fs_roots,
    ppsspp_savedata_dir, read_ppsspp_encrypt_save_flag, rpcs3_savedata_roots,
    vita3k_savedata_roots,
};
use super::{
    backup_directory_to, backup_series_save_dir, clear_series_core_saves, copy_dir_recursive,
    merge_system_saves, sanitize_path_component, write_bytes_atomic, SaveImportMode,
};

const MAX_SFO_BYTES: u64 = 4 * 1024 * 1024;
const MAX_ICON_BYTES: u64 = 8 * 1024 * 1024;
const ENTROPY_SAMPLE_BYTES: usize = 64 * 1024;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Target console platform for a native Guyzware save directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum NativeSavePlatform {
    Psp,
    Ps3,
    Vita,
}

impl NativeSavePlatform {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::Psp => "PSP",
            Self::Ps3 => "PS3",
            Self::Vita => "PS Vita",
        }
    }

    pub fn emulator_name(self) -> &'static str {
        match self {
            Self::Psp => "PPSSPP",
            Self::Ps3 => "RPCS3",
            Self::Vita => "Vita3K",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Psp => "psp",
            Self::Ps3 => "ps3",
            Self::Vita => "vita",
        }
    }

    pub fn from_str_lossy(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "psp" | "ppsspp" => Some(Self::Psp),
            "ps3" | "rpcs3" => Some(Self::Ps3),
            "vita" | "psvita" | "ps-vita" | "ps_vita" | "vita3k" => Some(Self::Vita),
            _ => None,
        }
    }
}

/// Protection / encryption status detected on a native save folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum NativeEncryptionStatus {
    Decrypted,
    PspKirkEncrypted,
    Ps3PfdProtected,
    VitaPfsEncrypted,
    Unknown,
}

impl NativeEncryptionStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Decrypted => "Decrypted",
            Self::PspKirkEncrypted => "PSP Encrypted (Kirk)",
            Self::Ps3PfdProtected => "PS3 Protected (PARAM.PFD)",
            Self::VitaPfsEncrypted => "PS Vita Encrypted (PFS)",
            Self::Unknown => "Unknown",
        }
    }

    pub fn remediation_hint(self) -> Option<&'static str> {
        match self {
            Self::Decrypted => None,
            Self::PspKirkEncrypted => Some(
                "In PPSSPP, open Settings -> System, disable 'Encrypt savedata' (EncryptSave = False in ppsspp.ini), load the save, and re-save it to produce a decrypted folder.",
            ),
            Self::Ps3PfdProtected => Some(
                "Export an unencrypted copy of the save folder without PARAM.PFD protection before running semantic save conversion.",
            ),
            Self::VitaPfsEncrypted => Some(
                "Use a decrypted PS Vita save export without sce_pfs/sealedkey encryption before running semantic save conversion.",
            ),
            Self::Unknown => Some(
                "Verify that the save folder contains a valid PARAM.SFO (or sce_sys/param.sfo) and decrypted payload files.",
            ),
        }
    }
}

/// Single game payload file inside a native save folder (excluding SFO/icons/encryption headers).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativePayloadFile {
    pub relative_path: String,
    pub size_bytes: u64,
}

/// Parsed metadata and health report for a native PSP, PS3, or PS Vita save folder.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeSaveEntry {
    pub platform: NativeSavePlatform,
    pub dir_path: PathBuf,
    pub folder_name: String,
    pub disc_id: String,
    pub series_id: String,
    pub title: Option<String>,
    pub savedata_title: Option<String>,
    pub savedata_detail: Option<String>,
    pub category: Option<String>,
    #[serde(skip)]
    pub icon_png: Option<Vec<u8>>,
    pub payload_files: Vec<NativePayloadFile>,
    pub encryption: NativeEncryptionStatus,
    pub is_media_install: bool,
    pub is_system_save: bool,
    pub modified_unix: u64,
    pub adapter_fidelity: ConversionFidelity,
}

/// Options controlling native save folder import into OpenGuyzware.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeImportOptions {
    pub target_series_id: Option<String>,
    pub mode: SaveImportMode,
    pub dry_run: bool,
}

impl Default for NativeImportOptions {
    fn default() -> Self {
        Self {
            target_series_id: None,
            mode: SaveImportMode::Merge,
            dry_run: false,
        }
    }
}

/// Result of importing a native PSP/PS3/Vita save folder into a series save vault.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NativeImportResult {
    pub entry: NativeSaveEntry,
    pub series_id: String,
    pub vaulted_dir: Option<PathBuf>,
    pub backup_dir: Option<PathBuf>,
    pub converted_slots: Vec<usize>,
    pub merged_system_save: bool,
    pub notes: Vec<String>,
    pub warnings: Vec<String>,
    pub dry_run: bool,
}

/// Native save folder archived under `<save_dir>/native_imports/<platform>/<folder>/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeVaultEntry {
    pub platform: NativeSavePlatform,
    pub folder_name: String,
    pub vault_dir: PathBuf,
    pub entry: NativeSaveEntry,
}

/// Summary of pushing vaulted native save folders back to an emulator savedata root.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativePushResult {
    pub platform: NativeSavePlatform,
    pub destination_root: PathBuf,
    pub pushed_folders: Vec<PathBuf>,
    pub backup_dirs: Vec<PathBuf>,
    pub warnings: Vec<String>,
    pub dry_run: bool,
}

/// Returns `true` when `path` is a directory containing `PARAM.SFO` or `sce_sys/param.sfo`.
pub fn is_native_save_dir(path: &Path) -> bool {
    path.is_dir() && find_param_sfo_path(path).is_some()
}

/// Inspects a native PSP, PS3, or PS Vita save folder, automatically checking for a sibling
/// `ppsspp.ini` `EncryptSave` hint when applicable.
pub fn inspect_native_save_dir(path: &Path) -> Result<NativeSaveEntry, String> {
    let hint = infer_ppsspp_encrypt_hint(path);
    inspect_native_save_dir_with_encrypt_hint(path, hint)
}

/// Inspects a native PSP, PS3, or PS Vita save folder using an explicit `ppsspp_encrypt_hint`.
pub fn inspect_native_save_dir_with_encrypt_hint(
    path: &Path,
    ppsspp_encrypt_hint: Option<bool>,
) -> Result<NativeSaveEntry, String> {
    if !path.is_dir() {
        return Err(format!(
            "native save path is not a directory: {}",
            path.display()
        ));
    }
    let (sfo_path, is_vita_layout) = find_param_sfo_path(path).ok_or_else(|| {
        format!(
            "no PARAM.SFO or sce_sys/param.sfo found in {}",
            path.display()
        )
    })?;
    let sfo_meta = std::fs::metadata(&sfo_path)
        .map_err(|e| format!("failed to stat {}: {e}", sfo_path.display()))?;
    if sfo_meta.len() > MAX_SFO_BYTES {
        return Err(format!(
            "PARAM.SFO exceeds {MAX_SFO_BYTES} byte safety limit: {}",
            sfo_path.display()
        ));
    }
    let sfo_bytes = std::fs::read(&sfo_path)
        .map_err(|e| format!("failed to read {}: {e}", sfo_path.display()))?;
    let sfo = ParamSfo::parse(&sfo_bytes)
        .map_err(|e| format!("failed to parse {}: {e}", sfo_path.display()))?;

    let folder_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let category = sfo.category().map(|s| s.trim().to_string());
    let savedata_dir = sfo.savedata_directory().map(|s| s.trim().to_string());
    let raw_id_hint = savedata_dir
        .as_deref()
        .or_else(|| sfo.disc_id())
        .or(Some(folder_name.as_str()));

    let platform = infer_platform(
        is_vita_layout,
        category.as_deref(),
        raw_id_hint,
        sfo.disc_id(),
    );
    let disc_id = extract_disc_id(&sfo, &folder_name);
    let series_id = canonical_series_save_id(&disc_id);

    let title = sfo
        .title()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let savedata_title = sfo
        .savedata_title()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);
    let savedata_detail = sfo
        .savedata_detail()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

    let mut payload_files = Vec::new();
    collect_payload_files(path, path, &mut payload_files)?;
    payload_files.sort_by(|a, b| a.relative_path.cmp(&b.relative_path));

    let is_media_install = detect_media_install(
        category.as_deref(),
        &folder_name,
        savedata_dir.as_deref(),
        savedata_title.as_deref(),
        title.as_deref(),
    );
    let is_system_save = detect_system_save(&folder_name, savedata_dir.as_deref(), &payload_files);

    let encryption =
        detect_encryption_status(path, platform, &sfo, ppsspp_encrypt_hint, &payload_files);

    let icon_png = load_icon_png(path, platform);
    let modified_unix = latest_modified_unix(path);
    let adapter_fidelity =
        NativeSaveAdapterRegistry::default_registry().fidelity_for_series(&series_id);

    Ok(NativeSaveEntry {
        platform,
        dir_path: path.to_path_buf(),
        folder_name,
        disc_id,
        series_id,
        title,
        savedata_title,
        savedata_detail,
        category,
        icon_png,
        payload_files,
        encryption,
        is_media_install,
        is_system_save,
        modified_unix,
        adapter_fidelity,
    })
}

/// Scans detected PPSSPP, RPCS3, and Vita3K save directories plus `extra_roots` for native save
/// folders, deduplicating results and sorting newest-first.
pub fn scan_emulator_saves(
    series_id: Option<&str>,
    extra_roots: &[PathBuf],
    include_media_installs: bool,
) -> Vec<NativeSaveEntry> {
    let target_series = series_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(canonical_series_save_id);

    let mut scan_roots: Vec<(PathBuf, Option<bool>)> = Vec::new();
    for root in detect_ppsspp_memstick_dirs() {
        let hint = read_ppsspp_encrypt_save_flag(&root);
        let savedata = ppsspp_savedata_dir(&root);
        if savedata.is_dir() {
            scan_roots.push((savedata, hint));
        }
    }
    for data_dir in detect_rpcs3_data_dirs() {
        for savedata in rpcs3_savedata_roots(&data_dir) {
            scan_roots.push((savedata, None));
        }
    }
    for fs_root in detect_vita3k_fs_roots() {
        for savedata in vita3k_savedata_roots(&fs_root) {
            scan_roots.push((savedata, None));
        }
    }

    let mut direct_dirs: Vec<(PathBuf, Option<bool>)> = Vec::new();
    for extra in extra_roots {
        if !extra.is_dir() {
            continue;
        }
        if is_native_save_dir(extra) {
            direct_dirs.push((extra.clone(), infer_ppsspp_encrypt_hint(extra)));
            continue;
        }
        let mut expanded = false;
        let psp_hint = read_ppsspp_encrypt_save_flag(extra);
        let psp_sd = ppsspp_savedata_dir(extra);
        if psp_sd.is_dir() && psp_sd != *extra {
            scan_roots.push((psp_sd, psp_hint));
            expanded = true;
        }
        for sd in rpcs3_savedata_roots(extra) {
            scan_roots.push((sd, None));
            expanded = true;
        }
        for sd in vita3k_savedata_roots(extra) {
            scan_roots.push((sd, None));
            expanded = true;
        }
        if !expanded {
            scan_roots.push((extra.clone(), psp_hint));
        }
    }

    for (root, hint) in scan_roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let child = entry.path();
            if is_native_save_dir(&child) {
                direct_dirs.push((child, hint));
            }
        }
    }

    let mut seen_paths = BTreeSet::new();
    let mut results = Vec::new();
    for (dir, hint) in direct_dirs {
        let canon = std::fs::canonicalize(&dir).unwrap_or_else(|_| dir.clone());
        if !seen_paths.insert(canon) {
            continue;
        }
        let Ok(entry) = inspect_native_save_dir_with_encrypt_hint(&dir, hint) else {
            continue;
        };
        if !include_media_installs && entry.is_media_install {
            continue;
        }
        if let Some(ref target) = target_series {
            if &entry.series_id != target {
                continue;
            }
        }
        results.push(entry);
    }

    results.sort_by(|a, b| {
        b.modified_unix
            .cmp(&a.modified_unix)
            .then_with(|| a.folder_name.cmp(&b.folder_name))
    });
    results
}

/// Lists all native save folders archived inside `<save_dir>/native_imports/<platform>/<folder>/`.
pub fn list_vaulted_native_saves(save_manager: &SaveManager) -> Vec<NativeVaultEntry> {
    let vault_root = save_manager.save_dir().join("native_imports");
    if !vault_root.is_dir() {
        return Vec::new();
    }

    let mut out = Vec::new();
    let Ok(plat_dirs) = std::fs::read_dir(&vault_root) else {
        return out;
    };
    for plat in plat_dirs.flatten() {
        let plat_path = plat.path();
        if !plat_path.is_dir() {
            continue;
        }
        let Some(plat_name) = plat_path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Some(platform) = NativeSavePlatform::from_str_lossy(plat_name) else {
            continue;
        };
        let Ok(folders) = std::fs::read_dir(&plat_path) else {
            continue;
        };
        for folder in folders.flatten() {
            let folder_path = folder.path();
            if !folder_path.is_dir() || !is_native_save_dir(&folder_path) {
                continue;
            }
            let folder_name = folder.file_name().to_string_lossy().into_owned();
            if let Ok(mut entry) = inspect_native_save_dir_with_encrypt_hint(&folder_path, None) {
                entry.platform = platform;
                out.push(NativeVaultEntry {
                    platform,
                    folder_name,
                    vault_dir: folder_path,
                    entry,
                });
            }
        }
    }

    out.sort_by(|a, b| {
        a.platform
            .slug()
            .cmp(b.platform.slug())
            .then_with(|| a.folder_name.cmp(&b.folder_name))
    });
    out
}

/// Imports a native PSP, PS3, or PS Vita save folder using the default adapter registry.
pub fn import_native_save_dir(
    native_dir: &Path,
    save_manager: &SaveManager,
    opts: &NativeImportOptions,
) -> Result<NativeImportResult, String> {
    let registry = NativeSaveAdapterRegistry::default_registry();
    import_native_save_dir_with_registry(native_dir, save_manager, opts, &registry)
}

/// Imports a native PSP, PS3, or PS Vita save folder using `registry`, running semantic
/// conversion when decrypted and an adapter is registered, and always vaulting the raw folder.
pub fn import_native_save_dir_with_registry(
    native_dir: &Path,
    save_manager: &SaveManager,
    opts: &NativeImportOptions,
    registry: &NativeSaveAdapterRegistry,
) -> Result<NativeImportResult, String> {
    let mut entry = inspect_native_save_dir(native_dir)?;
    if entry.is_media_install {
        return Err(format!(
            "refusing to import media-install folder {} ({})",
            entry.folder_name,
            entry.dir_path.display()
        ));
    }

    let series_id = opts
        .target_series_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(canonical_series_save_id)
        .unwrap_or_else(|| entry.series_id.clone());

    entry.adapter_fidelity = registry.fidelity_for_series(&series_id);

    let mut notes = Vec::new();
    let mut warnings = Vec::new();
    let mut converted_slots = Vec::new();
    let mut merged_system_save = false;
    let mut backup_dir: Option<PathBuf> = None;

    if entry.encryption != NativeEncryptionStatus::Decrypted {
        let mut msg = format!(
            "Native save is {} — skipping semantic conversion and archiving raw folder only.",
            entry.encryption.label()
        );
        if let Some(hint) = entry.encryption.remediation_hint() {
            msg.push(' ');
            msg.push_str(hint);
        }
        warnings.push(msg);
    } else if let Some(adapter) = registry.lookup(&series_id) {
        match adapter.import_native(&entry) {
            Ok(imported) => {
                notes.extend(imported.notes);
                let has_semantic_output =
                    imported.system_save.is_some() || !imported.slots.is_empty();
                if has_semantic_output {
                    if !opts.dry_run {
                        backup_dir =
                            backup_series_save_dir(save_manager.save_dir(), "pre_native_import")?;
                        std::fs::create_dir_all(save_manager.save_dir()).map_err(|e| {
                            format!(
                                "failed to create save dir {}: {e}",
                                save_manager.save_dir().display()
                            )
                        })?;
                        if opts.mode == SaveImportMode::Replace {
                            clear_series_core_saves(save_manager.save_dir())?;
                        }
                    }

                    if let Some(incoming_sys) = imported.system_save {
                        if !opts.dry_run {
                            let existing = if opts.mode == SaveImportMode::Merge {
                                save_manager.load_system_save().ok().flatten()
                            } else {
                                None
                            };
                            let final_sys = if let Some(ref cur) = existing {
                                merge_system_saves(cur, &incoming_sys, &series_id)
                            } else {
                                let mut replaced = incoming_sys;
                                replaced.schema_version = 1;
                                replaced.series_id = series_id.clone();
                                replaced
                            };
                            save_manager.save_system_save(&final_sys).map_err(|e| {
                                format!("failed to save converted system.json: {e}")
                            })?;
                        }
                        merged_system_save = true;
                    }

                    for (slot, snap, thumb_png) in imported.slots {
                        if !opts.dry_run {
                            if opts.mode == SaveImportMode::Merge
                                && save_manager.slot_path(slot).is_file()
                            {
                                warnings.push(format!("Replaced existing slot {:02}", slot));
                            }
                            save_manager.save_slot(slot, &snap).map_err(|e| {
                                format!("failed to save converted slot {slot}: {e}")
                            })?;
                            if let Some(png) = thumb_png {
                                if png.starts_with(PNG_SIGNATURE) {
                                    write_bytes_atomic(
                                        &save_manager.slot_thumbnail_path(slot),
                                        &png,
                                    )?;
                                } else {
                                    warnings.push(format!(
                                        "Skipped invalid PNG thumbnail for converted slot {:02}",
                                        slot
                                    ));
                                }
                            }
                        }
                        converted_slots.push(slot);
                    }
                    converted_slots.sort_unstable();
                    converted_slots.dedup();
                }
            }
            Err(err) => {
                warnings.push(format!(
                    "Adapter conversion for {series_id} failed (raw save still vaulted): {err}"
                ));
            }
        }
    } else {
        notes.push(format!(
            "No semantic converter registered for {series_id}; archived verbatim in native vault ({}).",
            entry.adapter_fidelity.label()
        ));
    }

    let safe_folder = sanitize_path_component(&entry.folder_name);
    let vault_dir = save_manager
        .save_dir()
        .join("native_imports")
        .join(entry.platform.slug())
        .join(&safe_folder);

    let vaulted_dir = if opts.dry_run {
        notes.push(format!(
            "Dry run: would archive native folder to {}",
            vault_dir.display()
        ));
        None
    } else {
        if vault_dir.exists() {
            let label = format!("pre_native_vault_{}_{}", entry.platform.slug(), safe_folder);
            let prev_backup =
                backup_directory_to(&vault_dir, &save_manager.save_dir().join("backups"), &label)?;
            if backup_dir.is_none() {
                backup_dir = prev_backup;
            }
            std::fs::remove_dir_all(&vault_dir).map_err(|e| {
                format!(
                    "failed to clear previous vault copy {}: {e}",
                    vault_dir.display()
                )
            })?;
        }
        copy_dir_recursive(native_dir, &vault_dir)?;
        notes.push(format!("Archived native folder to {}", vault_dir.display()));
        Some(vault_dir)
    };

    Ok(NativeImportResult {
        entry,
        series_id,
        vaulted_dir,
        backup_dir,
        converted_slots,
        merged_system_save,
        notes,
        warnings,
        dry_run: opts.dry_run,
    })
}

/// Pushes vaulted native save folder(s) for `target_platform` back to an emulator savedata root,
/// backing up any existing destination folder under `<save_dir>/backups/emulator_pre_push_<ts>/`.
pub fn push_native_save_to_emulator(
    save_manager: &SaveManager,
    target_platform: NativeSavePlatform,
    dest_root_override: Option<&Path>,
    folder_filter: Option<&str>,
    dry_run: bool,
) -> Result<NativePushResult, String> {
    let filter_ci = folder_filter
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase);

    let matching: Vec<NativeVaultEntry> = list_vaulted_native_saves(save_manager)
        .into_iter()
        .filter(|v| v.platform == target_platform)
        .filter(|v| match &filter_ci {
            Some(f) => v.folder_name.to_ascii_lowercase() == *f,
            None => true,
        })
        .collect();

    if matching.is_empty() {
        return Err(format!(
            "no vaulted {} native saves found in {}",
            target_platform.display_name(),
            save_manager.save_dir().display()
        ));
    }

    let destination_root = if let Some(override_dir) = dest_root_override {
        resolve_override_destination(override_dir, target_platform)
    } else {
        detect_default_emulator_savedata(target_platform).ok_or_else(|| {
            format!(
                "no {} savedata directory detected; specify an explicit destination path",
                target_platform.emulator_name()
            )
        })?
    };

    let mut pushed_folders = Vec::new();
    let mut backup_dirs = Vec::new();
    let mut warnings = Vec::new();
    let mut pre_push_backup_root: Option<PathBuf> = None;

    if !dry_run {
        std::fs::create_dir_all(&destination_root).map_err(|e| {
            format!(
                "failed to create destination root {}: {e}",
                destination_root.display()
            )
        })?;
    }

    for vaulted in matching {
        if vaulted.entry.encryption != NativeEncryptionStatus::Decrypted {
            warnings.push(format!(
                "Pushing {} save folder {} with status '{}'.",
                target_platform.display_name(),
                vaulted.folder_name,
                vaulted.entry.encryption.label()
            ));
        }

        let safe_name = sanitize_path_component(&vaulted.folder_name);
        let dest_folder = destination_root.join(&safe_name);

        if !dry_run {
            if dest_folder.exists() {
                let root = match &pre_push_backup_root {
                    Some(existing) => existing.clone(),
                    None => {
                        let created = super::unique_backup_dir(
                            &save_manager.save_dir().join("backups"),
                            "emulator_pre_push",
                        );
                        pre_push_backup_root = Some(created.clone());
                        created
                    }
                };
                let folder_backup = root.join(&safe_name);
                copy_dir_recursive(&dest_folder, &folder_backup)?;
                backup_dirs.push(folder_backup);
                std::fs::remove_dir_all(&dest_folder).map_err(|e| {
                    format!(
                        "failed to replace existing destination {}: {e}",
                        dest_folder.display()
                    )
                })?;
            }
            copy_dir_recursive(&vaulted.vault_dir, &dest_folder)?;
        } else if dest_folder.exists() {
            warnings.push(format!(
                "Dry run: would back up and overwrite existing {}",
                dest_folder.display()
            ));
        }

        pushed_folders.push(dest_folder);
    }

    Ok(NativePushResult {
        platform: target_platform,
        destination_root,
        pushed_folders,
        backup_dirs,
        warnings,
        dry_run,
    })
}

fn find_param_sfo_path(dir: &Path) -> Option<(PathBuf, bool)> {
    let vita_candidates = [
        dir.join("sce_sys").join("param.sfo"),
        dir.join("sce_sys").join("PARAM.SFO"),
    ];
    for candidate in vita_candidates {
        if candidate.is_file() {
            return Some((candidate, true));
        }
    }
    let std_candidates = [dir.join("PARAM.SFO"), dir.join("param.sfo")];
    for candidate in std_candidates {
        if candidate.is_file() {
            return Some((candidate, false));
        }
    }
    None
}

fn infer_platform(
    is_vita_layout: bool,
    category: Option<&str>,
    raw_id_hint: Option<&str>,
    sfo_disc_id: Option<&str>,
) -> NativeSavePlatform {
    if is_vita_layout {
        return NativeSavePlatform::Vita;
    }
    if let Some(cat) = category {
        match cat.to_ascii_uppercase().as_str() {
            "SD" => return NativeSavePlatform::Ps3,
            "MS" => return NativeSavePlatform::Psp,
            _ => {}
        }
    }
    for hint in [sfo_disc_id, raw_id_hint].into_iter().flatten() {
        let norm = normalize_disc_id(hint);
        if norm.starts_with("BL")
            || norm.starts_with("BC")
            || norm.starts_with("NPJB")
            || norm.starts_with("NPUB")
            || norm.starts_with("NPEB")
            || norm.starts_with("NPUA")
            || norm.starts_with("NPEA")
            || norm.starts_with("NPJA")
        {
            return NativeSavePlatform::Ps3;
        }
        if norm.starts_with("PCS")
            || norm.starts_with("VLJ")
            || norm.starts_with("VLU")
            || norm.starts_with("VLE")
        {
            return NativeSavePlatform::Vita;
        }
    }
    NativeSavePlatform::Psp
}

fn extract_disc_id(sfo: &ParamSfo, folder_name: &str) -> String {
    if let Some(sd) = sfo.savedata_directory() {
        if let Some(id) = extract_leading_disc_id(sd) {
            return format_disc_id(&id);
        }
    }
    if let Some(id) = sfo.disc_id() {
        let norm = normalize_disc_id(id);
        if !norm.is_empty() {
            return format_disc_id(&norm);
        }
    }
    if let Some(id) = extract_leading_disc_id(folder_name) {
        return format_disc_id(&id);
    }
    let norm = normalize_disc_id(folder_name);
    if norm.is_empty() {
        "UNKNOWN".to_string()
    } else {
        format_disc_id(&norm)
    }
}

fn extract_leading_disc_id(raw: &str) -> Option<String> {
    let alnum: String = raw.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if alnum.len() < 9 {
        return None;
    }
    let prefix = &alnum[..9];
    let bytes = prefix.as_bytes();
    if bytes[..4].iter().all(|b| b.is_ascii_alphabetic())
        && bytes[4..9].iter().all(|b| b.is_ascii_digit())
    {
        Some(prefix.to_ascii_uppercase())
    } else {
        None
    }
}

fn suffix_after_disc_id(raw: &str) -> Option<&str> {
    let bytes = raw.as_bytes();
    if bytes.len() <= 9 {
        return None;
    }
    if bytes[..4].iter().all(|b| b.is_ascii_alphabetic())
        && bytes[4..9].iter().all(|b| b.is_ascii_digit())
    {
        return Some(&raw[9..]);
    }
    if bytes.len() > 10
        && bytes[4] == b'-'
        && bytes[..4].iter().all(|b| b.is_ascii_alphabetic())
        && bytes[5..10].iter().all(|b| b.is_ascii_digit())
    {
        return Some(&raw[10..]);
    }
    None
}

fn detect_media_install(
    category: Option<&str>,
    folder_name: &str,
    savedata_dir: Option<&str>,
    savedata_title: Option<&str>,
    title: Option<&str>,
) -> bool {
    if let Some(cat) = category {
        let up = cat.to_ascii_uppercase();
        if up == "GD" || up == "DG" {
            return true;
        }
    }
    for name in [Some(folder_name), savedata_dir].into_iter().flatten() {
        if let Some(suffix) = suffix_after_disc_id(name) {
            if suffix.eq_ignore_ascii_case("DAT") {
                return true;
            }
        }
    }
    for text in [savedata_title, title].into_iter().flatten() {
        let lower = text.to_ascii_lowercase();
        if lower.contains("install") || text.contains("インストール") {
            return true;
        }
    }
    false
}

fn detect_system_save(
    folder_name: &str,
    savedata_dir: Option<&str>,
    payload_files: &[NativePayloadFile],
) -> bool {
    for name in [Some(folder_name), savedata_dir].into_iter().flatten() {
        let target = suffix_after_disc_id(name).unwrap_or(name);
        if target.to_ascii_uppercase().contains("SYS") {
            return true;
        }
    }
    payload_files.iter().any(|f| {
        let leaf = Path::new(&f.relative_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("")
            .to_ascii_uppercase();
        matches!(
            leaf.as_str(),
            "SYSTEM.DAT" | "SYS.DAT" | "SYS-DATA" | "SYSTEM.BIN"
        )
    })
}

fn detect_encryption_status(
    dir: &Path,
    platform: NativeSavePlatform,
    sfo: &ParamSfo,
    ppsspp_encrypt_hint: Option<bool>,
    payload_files: &[NativePayloadFile],
) -> NativeEncryptionStatus {
    match platform {
        NativeSavePlatform::Ps3 => {
            if dir.join("PARAM.PFD").is_file() || dir.join("param.pfd").is_file() {
                NativeEncryptionStatus::Ps3PfdProtected
            } else {
                NativeEncryptionStatus::Decrypted
            }
        }
        NativeSavePlatform::Vita => {
            if dir.join("sce_pfs").is_dir()
                || dir.join("sce_sys").join("sealedkey").is_file()
                || dir.join("sealedkey").is_file()
            {
                NativeEncryptionStatus::VitaPfsEncrypted
            } else {
                NativeEncryptionStatus::Decrypted
            }
        }
        NativeSavePlatform::Psp => {
            let params = sfo.get_bytes("SAVEDATA_PARAMS");
            let params_flag_set = params
                .and_then(|b| b.first())
                .is_some_and(|&flag| flag != 0);
            let params_nonzero = params.is_some_and(|b| b.iter().any(|&v| v != 0));
            if params_flag_set || ppsspp_encrypt_hint == Some(true) {
                return NativeEncryptionStatus::PspKirkEncrypted;
            }
            if params_nonzero && has_high_entropy_payload(dir, payload_files) {
                return NativeEncryptionStatus::PspKirkEncrypted;
            }
            NativeEncryptionStatus::Decrypted
        }
    }
}

fn has_high_entropy_payload(dir: &Path, payload_files: &[NativePayloadFile]) -> bool {
    for pf in payload_files {
        if pf.size_bytes < 256 {
            continue;
        }
        let path = dir.join(&pf.relative_path);
        let Ok(file) = std::fs::File::open(&path) else {
            continue;
        };
        use std::io::Read;
        let mut buf = vec![0u8; (pf.size_bytes as usize).min(ENTROPY_SAMPLE_BYTES)];
        let mut limited = file.take(buf.len() as u64);
        if let Ok(n) = limited.read(&mut buf) {
            if n >= 256 && shannon_entropy(&buf[..n]) >= 7.5 {
                return true;
            }
        }
    }
    false
}

fn shannon_entropy(data: &[u8]) -> f64 {
    if data.is_empty() {
        return 0.0;
    }
    let mut counts = [0u64; 256];
    for &b in data {
        counts[b as usize] += 1;
    }
    let total = data.len() as f64;
    let mut entropy = 0.0f64;
    for count in counts {
        if count == 0 {
            continue;
        }
        let p = (count as f64) / total;
        entropy -= p * p.log2();
    }
    entropy
}

fn collect_payload_files(
    root: &Path,
    current: &Path,
    out: &mut Vec<NativePayloadFile>,
) -> Result<(), String> {
    let entries = std::fs::read_dir(current)
        .map_err(|e| format!("failed to read directory {}: {e}", current.display()))?;
    for entry in entries.flatten() {
        let file_type = entry
            .file_type()
            .map_err(|e| format!("failed to inspect {}: {e}", entry.path().display()))?;
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        let Ok(rel) = path.strip_prefix(root) else {
            continue;
        };
        let rel_str = rel.to_string_lossy().replace('\\', "/");
        if is_metadata_or_system_rel_path(&rel_str) {
            continue;
        }
        if file_type.is_dir() {
            collect_payload_files(root, &path, out)?;
        } else if file_type.is_file() {
            let size_bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(NativePayloadFile {
                relative_path: rel_str,
                size_bytes,
            });
        }
    }
    Ok(())
}

fn is_metadata_or_system_rel_path(rel_path: &str) -> bool {
    let lower = rel_path.to_ascii_lowercase();
    if lower == "sce_sys"
        || lower.starts_with("sce_sys/")
        || lower == "sce_pfs"
        || lower.starts_with("sce_pfs/")
    {
        return true;
    }
    matches!(
        lower.as_str(),
        "param.sfo"
            | "param.pfd"
            | "icon0.png"
            | "pic1.png"
            | "icon1.pmf"
            | "snd0.at3"
            | "sealedkey"
    )
}

fn load_icon_png(dir: &Path, platform: NativeSavePlatform) -> Option<Vec<u8>> {
    let candidates: &[&str] = match platform {
        NativeSavePlatform::Vita => &["sce_sys/icon0.png", "sce_sys/ICON0.PNG", "ICON0.PNG"],
        NativeSavePlatform::Psp | NativeSavePlatform::Ps3 => &["ICON0.PNG", "icon0.png"],
    };
    for rel in candidates {
        let path = dir.join(rel);
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if !meta.is_file() || meta.len() > MAX_ICON_BYTES {
            continue;
        }
        if let Ok(bytes) = std::fs::read(&path) {
            if bytes.len() >= PNG_SIGNATURE.len() && &bytes[..8] == PNG_SIGNATURE {
                return Some(bytes);
            }
        }
    }
    None
}

fn latest_modified_unix(dir: &Path) -> u64 {
    let mut latest = 0u64;
    if let Ok(meta) = std::fs::metadata(dir) {
        if let Ok(t) = meta.modified() {
            latest = latest.max(
                t.duration_since(UNIX_EPOCH)
                    .map(|d| d.as_secs())
                    .unwrap_or(0),
            );
        }
    }
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            if let Ok(meta) = entry.metadata() {
                if let Ok(t) = meta.modified() {
                    latest = latest.max(
                        t.duration_since(UNIX_EPOCH)
                            .map(|d| d.as_secs())
                            .unwrap_or(0),
                    );
                }
            }
        }
    }
    latest
}

fn infer_ppsspp_encrypt_hint(save_dir: &Path) -> Option<bool> {
    let savedata_dir = save_dir.parent()?;
    if let Some(flag) = read_ppsspp_encrypt_save_flag(savedata_dir) {
        return Some(flag);
    }
    let psp_dir = savedata_dir.parent()?;
    if let Some(flag) = read_ppsspp_encrypt_save_flag(psp_dir) {
        return Some(flag);
    }
    psp_dir.parent().and_then(read_ppsspp_encrypt_save_flag)
}

fn resolve_override_destination(override_dir: &Path, platform: NativeSavePlatform) -> PathBuf {
    if platform == NativeSavePlatform::Psp
        && (override_dir.join("PSP").join("SAVEDATA").is_dir()
            || override_dir.join("SAVEDATA").is_dir())
    {
        return ppsspp_savedata_dir(override_dir);
    }
    override_dir.to_path_buf()
}

fn detect_default_emulator_savedata(platform: NativeSavePlatform) -> Option<PathBuf> {
    match platform {
        NativeSavePlatform::Psp => detect_ppsspp_memstick_dirs()
            .into_iter()
            .map(|d| ppsspp_savedata_dir(&d))
            .find(|p| p.is_dir()),
        NativeSavePlatform::Ps3 => detect_rpcs3_data_dirs()
            .into_iter()
            .flat_map(|d| rpcs3_savedata_roots(&d))
            .next(),
        NativeSavePlatform::Vita => detect_vita3k_fs_roots()
            .into_iter()
            .flat_map(|d| vita3k_savedata_roots(&d))
            .next(),
    }
}
