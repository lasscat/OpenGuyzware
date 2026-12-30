use std::collections::BTreeSet;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;
use ogw_vfs::{
    detect_binary_patch_format, format_disc_id, inspect_binary_patch_file,
    inspect_binary_patch_reader, is_zip, normalize_disc_id, probe_binary_patch_against_file,
    probe_binary_patch_readers, BinaryPatchFormat, BinaryPatchHeader, EnvPspDiscHeader,
    GpdaArchive, ParamSfo, PatchProbeMatch, TarArchive, UmdData, ZipArchive,
};

use crate::fingerprint::{EngineError, Result};
use crate::library::{GameLibrary, GameLibraryEntry};
use crate::profile::{canonical_series_save_id, lookup_known_game};

use super::{
    DiscoveredBinaryPatch, DiscoveredUmdFile, InspectedCommunityPatch, MatchConfidence,
    PatchAttribution, PatchContainerKind, PatchCreditDoc, PatchMatchResult, PatchPayloadKind,
};

const MAX_CREDIT_DOC_BYTES: u64 = 512 * 1024;
const MAX_JSON_INSPECT_BYTES: u64 = 8 * 1024 * 1024;
const MAX_META_PROBE_BYTES: u64 = 16 * 1024 * 1024;

/// Returns `true` if `path` looks like a community patch file, archive, or folder suitable for
/// drag-and-drop patch installation (distinct from `.iso` discs and `.ttf`/`.otf` fonts).
pub fn is_supported_patch_drop_path(path: &Path) -> bool {
    if path.is_dir() {
        return !ogw_vfs::is_extracted_umd_dir(path);
    }
    if !path.is_file() {
        return false;
    }
    let ext = path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if matches!(
        ext.as_str(),
        "xdelta"
            | "xdelta3"
            | "vcdiff"
            | "delta"
            | "patch"
            | "xd"
            | "ppf"
            | "bps"
            | "ups"
            | "ips"
            | "zip"
            | "tar"
            | "tgz"
            | "gz"
            | "7z"
            | "rar"
            | "json"
    ) {
        return true;
    }
    // Also detect extensionless or arbitrarily named binary patches/ZIPs by magic bytes.
    if let Ok(mut f) = File::open(path) {
        let mut head = [0u8; 8];
        if let Ok(n) = f.read(&mut head) {
            return detect_binary_patch_format(&head[..n]).is_some() || is_zip(&head[..n]);
        }
    }
    false
}

/// Inspects any dropped community patch (`.xdelta`/`.patch`/`.ppf`/`.bps`/`.ups`/`.ips`, `.zip`,
/// `.tar.gz`/`.tgz`/`.tar`, `.7z`, `.rar`, `.json`, or extracted folder) non-destructively,
/// preserving community credits/READMEs and skipping unsafe executables/scripts.
pub fn inspect_community_patch(path: impl AsRef<Path>) -> Result<InspectedCommunityPatch> {
    let path = path.as_ref();
    if !path.exists() {
        return Err(EngineError::Runtime(format!(
            "patch path does not exist: {}",
            path.display()
        )));
    }
    let source_filename = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());

    let mut acc = InspectionAccumulator::new(path.to_path_buf(), source_filename.clone());

    if path.is_dir() {
        acc.container_kind = PatchContainerKind::Directory;
        inspect_directory_recursive(path, path, &mut acc)?;
    } else {
        let low_name = source_filename.to_ascii_lowercase();
        let mut magic = [0u8; 8];
        let magic_len = {
            let mut f = File::open(path)?;
            read_prefix(&mut f, &mut magic)?
        };
        let magic_slice = &magic[..magic_len];

        if detect_binary_patch_format(magic_slice).is_some() {
            acc.container_kind = PatchContainerKind::SingleFile;
            let hdr = inspect_binary_patch_file(path)?;
            let size = std::fs::metadata(path)?.len();
            acc.register_binary_patch(&source_filename, hdr, size);
        } else if is_zip(magic_slice) || low_name.ends_with(".zip") {
            acc.container_kind = PatchContainerKind::ZipArchive;
            inspect_zip_file(path, &mut acc)?;
        } else if low_name.ends_with(".tar.gz") || low_name.ends_with(".tgz") {
            acc.container_kind = PatchContainerKind::TarGzArchive;
            inspect_tar_file(path, true, &mut acc)?;
        } else if low_name.ends_with(".tar") {
            acc.container_kind = PatchContainerKind::TarArchive;
            inspect_tar_file(path, false, &mut acc)?;
        } else if low_name.ends_with(".7z")
            || (magic_len >= 6 && magic_slice[..6] == [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C])
        {
            acc.container_kind = PatchContainerKind::SevenZipArchive;
            inspect_external_archive_via_temp(path, "7z", &mut acc)?;
        } else if low_name.ends_with(".rar")
            || (magic_len >= 6 && &magic_slice[..6] == b"Rar!\x1A\x07")
        {
            acc.container_kind = PatchContainerKind::RarArchive;
            inspect_external_archive_via_temp(path, "rar", &mut acc)?;
        } else if low_name.ends_with(".json") {
            acc.container_kind = PatchContainerKind::SingleFile;
            let raw = std::fs::read_to_string(path)?;
            acc.register_translation_json(&source_filename, &raw);
        } else {
            return Err(EngineError::Runtime(format!(
                "unsupported patch format for {source_filename} (supported: .zip, .xdelta/.vcdiff/.patch, .ppf, .bps, .ups, .ips, .tar.gz, .7z, .json, or extracted patch folder)"
            )));
        }
    }

    acc.finalize()
}

/// Matches an inspected community patch against all games in the user's [`GameLibrary`],
/// using cryptographic/blockcheck binary probing where available, explicit Disc IDs,
/// known-game title keywords, and optional `preferred_series_id` (e.g. currently selected/playing game).
pub fn match_patch_to_library(
    inspected: &InspectedCommunityPatch,
    library: &GameLibrary,
    preferred_series_id: Option<&str>,
) -> PatchMatchResult {
    if library.games.is_empty() {
        let detected_titles = titles_for_series(&inspected.detected_series_ids);
        let hint = if !detected_titles.is_empty() {
            format!(
                "Detected patch for {}. Drag your clean Japanese .iso or disc folder into OpenGuyzware first, then drop this patch again.",
                detected_titles.join(" / ")
            )
        } else {
            "Your library is empty. Drag your clean Japanese game .iso or disc folder into OpenGuyzware first, then drop this community patch again.".to_string()
        };
        return PatchMatchResult::NoMatchingGameInLibrary {
            detected_series_ids: inspected.detected_series_ids.clone(),
            detected_titles,
            message: hint,
        };
    }

    // 1. If binary patches are present and inspectable directly (single file or directory),
    //    probe them against every disc ISO in the library for exact blockcheck/CRC/Adler-32 match!
    if !inspected.binary_patches.is_empty()
        && matches!(
            inspected.container_kind,
            PatchContainerKind::SingleFile | PatchContainerKind::Directory
        )
    {
        let mut exact_series: Vec<(String, String)> = Vec::new();
        let mut non_mismatch_series: Vec<String> = Vec::new();

        for game in &library.games {
            let mut game_exact = false;
            let mut game_plausible = false;

            for bp in &inspected.binary_patches {
                let bp_path = match inspected.container_kind {
                    PatchContainerKind::SingleFile => inspected.source_path.clone(),
                    PatchContainerKind::Directory => inspected.source_path.join(&bp.rel_path),
                    _ => continue,
                };
                if !bp_path.is_file() {
                    continue;
                }
                for disc in &game.discs {
                    if !disc.path.is_file() {
                        continue;
                    }
                    // Whole-ISO probe
                    if bp.target_umd_file_hint.is_none() {
                        if let Ok(m) = probe_binary_patch_against_file(&disc.path, &bp_path) {
                            match m {
                                PatchProbeMatch::ExactMatch => game_exact = true,
                                PatchProbeMatch::Plausible => game_plausible = true,
                                PatchProbeMatch::Mismatch => {}
                            }
                        }
                    } else if let Some(ref hint) = bp.target_umd_file_hint {
                        if let Ok(m) = probe_umd_file_patch(&disc.path, hint, &bp_path) {
                            match m {
                                PatchProbeMatch::ExactMatch => game_exact = true,
                                PatchProbeMatch::Plausible => game_plausible = true,
                                PatchProbeMatch::Mismatch => {}
                            }
                        }
                    }
                }
            }

            if game_exact {
                exact_series.push((
                    game.logical_series_id.clone(),
                    format!("Verified binary checksum match for {}", game.title),
                ));
            } else if game_plausible {
                non_mismatch_series.push(game.logical_series_id.clone());
            }
        }

        if exact_series.len() == 1 {
            let (series_id, reason) = exact_series.remove(0);
            return PatchMatchResult::Matched {
                series_id,
                confidence: MatchConfidence::VerifiedBinary,
                reason,
            };
        }
        if exact_series.len() > 1 {
            if let Some(pref) = preferred_series_id {
                let norm = normalize_disc_id(pref);
                if let Some((sid, reason)) = exact_series
                    .iter()
                    .find(|(s, _)| normalize_disc_id(s) == norm)
                {
                    return PatchMatchResult::Matched {
                        series_id: sid.clone(),
                        confidence: MatchConfidence::VerifiedBinary,
                        reason: reason.clone(),
                    };
                }
            }
            return PatchMatchResult::Ambiguous {
                candidates: exact_series,
            };
        }
        // If every single game's ISO actively mismatched on binary probe AND we have detected series IDs,
        // still fall through to check explicit disc ID match so we can give a clean mismatch message on install.
        let _ = non_mismatch_series;
    }

    // 2. For ZIP archives containing binary patches, probe small/first binary patch header or exact disc IDs.
    if !inspected.binary_patches.is_empty()
        && inspected.container_kind == PatchContainerKind::ZipArchive
    {
        if let Some(verified) = probe_zip_binary_patches_against_library(inspected, library) {
            return verified;
        }
    }

    // 3. Explicit Disc ID match from manifest / folders / README / envpsp / first.dat
    let mut explicit_matches: Vec<(String, String)> = Vec::new();
    for sid in &inspected.detected_series_ids {
        if let Some(game) = library.find_game(sid) {
            if !explicit_matches
                .iter()
                .any(|(s, _)| s == &game.logical_series_id)
            {
                let has_explicit_id = inspected
                    .detected_disc_ids
                    .iter()
                    .any(|d| canonical_series_save_id(d) == game.logical_series_id);
                let reason = if has_explicit_id {
                    format!("Matched Disc ID {}", game.logical_series_id)
                } else {
                    format!("Matched game title ({})", game.title)
                };
                explicit_matches.push((game.logical_series_id.clone(), reason));
            }
        }
    }

    if explicit_matches.len() == 1 {
        let (series_id, reason) = explicit_matches.remove(0);
        let confidence = if inspected
            .detected_disc_ids
            .iter()
            .any(|d| canonical_series_save_id(d) == series_id)
        {
            MatchConfidence::ExplicitDiscId
        } else {
            MatchConfidence::TitleKeyword
        };
        return PatchMatchResult::Matched {
            series_id,
            confidence,
            reason,
        };
    }
    if explicit_matches.len() > 1 {
        if let Some(pref) = preferred_series_id {
            let norm = normalize_disc_id(pref);
            if let Some((sid, reason)) = explicit_matches
                .iter()
                .find(|(s, _)| normalize_disc_id(s) == norm)
            {
                return PatchMatchResult::Matched {
                    series_id: sid.clone(),
                    confidence: MatchConfidence::TitleKeyword,
                    reason: reason.clone(),
                };
            }
        }
        return PatchMatchResult::Ambiguous {
            candidates: explicit_matches,
        };
    }

    // 4. If the patch explicitly identifies a specific game that is NOT in the library, tell the user clearly!
    if !inspected.detected_series_ids.is_empty() {
        let detected_titles = titles_for_series(&inspected.detected_series_ids);
        let label = if !detected_titles.is_empty() {
            detected_titles.join(" / ")
        } else {
            inspected.detected_series_ids.join(", ")
        };
        return PatchMatchResult::NoMatchingGameInLibrary {
            detected_series_ids: inspected.detected_series_ids.clone(),
            detected_titles,
            message: format!(
                "This community patch targets {label} ({}), which is not in your library yet. Drag your clean Japanese .iso or disc folder into OpenGuyzware first, then drop this patch again.",
                inspected.detected_series_ids.join(", ")
            ),
        };
    }

    // 5. Fallback when patch carries no disc ID/keyword: if only 1 game in library or user selected a game, use it;
    //    otherwise ask the user to pick the target game.
    if library.games.len() == 1 {
        let game = &library.games[0];
        return PatchMatchResult::Matched {
            series_id: game.logical_series_id.clone(),
            confidence: MatchConfidence::SelectedOrSingleGame,
            reason: format!("Matched sole game in library ({})", game.title),
        };
    }
    if let Some(pref) = preferred_series_id {
        if let Some(game) = library.find_game(pref) {
            return PatchMatchResult::Matched {
                series_id: game.logical_series_id.clone(),
                confidence: MatchConfidence::SelectedOrSingleGame,
                reason: format!("Targeting selected game ({})", game.title),
            };
        }
    }

    PatchMatchResult::Ambiguous {
        candidates: library
            .games
            .iter()
            .map(|g| (g.logical_series_id.clone(), g.title.clone()))
            .collect(),
    }
}

fn probe_umd_file_patch(
    disc_path: &Path,
    umd_hint: &str,
    patch_path: &Path,
) -> Result<PatchProbeMatch> {
    let umd = ogw_vfs::UmdSource::open(disc_path)?;
    let target_entry = resolve_umd_hint_in_source(&umd, umd_hint)
        .ok_or_else(|| EngineError::Runtime(format!("no UMD file matching {umd_hint}")))?;
    let mut src_reader = umd.open_file_reader(&target_entry)?;
    let mut patch_file = File::open(patch_path)?;
    Ok(probe_binary_patch_readers(
        &mut src_reader,
        &mut patch_file,
    )?)
}

fn probe_zip_binary_patches_against_library(
    inspected: &InspectedCommunityPatch,
    library: &GameLibrary,
) -> Option<PatchMatchResult> {
    let mut zip = ZipArchive::open_file(&inspected.source_path).ok()?;
    let mut exact_matches: Vec<(String, String)> = Vec::new();

    // Only probe binary patches up to 64 MiB directly in memory during quick matching
    // (larger binary patches match by disc ID/keywords first, then verify cleanly on install).
    for bp in &inspected.binary_patches {
        if bp.size > 64 * 1024 * 1024 {
            continue;
        }
        let Some(entry) = zip.find(&bp.rel_path).cloned() else {
            continue;
        };
        let Ok(patch_bytes) = zip.read_entry_capped(&entry, 64 * 1024 * 1024) else {
            continue;
        };
        for game in &library.games {
            for disc in &game.discs {
                let probe = if let Some(ref hint) = bp.target_umd_file_hint {
                    ogw_vfs::UmdSource::open(&disc.path).ok().and_then(|umd| {
                        let umd_path = resolve_umd_hint_in_source(&umd, hint)?;
                        let mut src = umd.open_file_reader(&umd_path).ok()?;
                        probe_binary_patch_readers(&mut src, &mut Cursor::new(&patch_bytes)).ok()
                    })
                } else if disc.path.is_file() {
                    File::open(&disc.path).ok().and_then(|mut f| {
                        probe_binary_patch_readers(&mut f, &mut Cursor::new(&patch_bytes)).ok()
                    })
                } else {
                    None
                };

                if probe == Some(PatchProbeMatch::ExactMatch)
                    && !exact_matches
                        .iter()
                        .any(|(s, _)| s == &game.logical_series_id)
                {
                    exact_matches.push((
                        game.logical_series_id.clone(),
                        format!("Verified binary patch checksum for {}", game.title),
                    ));
                }
            }
        }
    }

    if exact_matches.len() == 1 {
        let (series_id, reason) = exact_matches.remove(0);
        Some(PatchMatchResult::Matched {
            series_id,
            confidence: MatchConfidence::VerifiedBinary,
            reason,
        })
    } else {
        None
    }
}

pub(crate) fn resolve_umd_hint_in_source(umd: &ogw_vfs::UmdSource, hint: &str) -> Option<String> {
    let clean = hint.replace('\\', "/").trim_start_matches('/').to_string();
    if let Some(found) = umd.find(&clean) {
        return Some(found.path.clone());
    }
    let low_leaf = clean
        .rsplit('/')
        .next()
        .unwrap_or(&clean)
        .to_ascii_lowercase();
    let files = umd.list_files();
    // Prefer exact suffix match (e.g. `USRDIR/first.dat` -> `PSP_GAME/USRDIR/first.dat`)
    let low_clean = clean.to_ascii_lowercase();
    if let Some(hit) = files.iter().find(|f| {
        f.path
            .to_ascii_lowercase()
            .ends_with(&format!("/{low_clean}"))
    }) {
        return Some(hit.path.clone());
    }
    // Otherwise match by leaf filename under PSP_GAME/ or PS3_GAME/ (skipping SYSDIR/UPDATE)
    files
        .iter()
        .find(|f| {
            let fl = f.path.to_ascii_lowercase();
            !fl.contains("/update/") && fl.rsplit('/').next().is_some_and(|leaf| leaf == low_leaf)
        })
        .map(|f| f.path.clone())
}

// ============================================================================
// Inspection Accumulator & Archive/Folder Walkers
// ============================================================================

struct InspectionAccumulator {
    source_path: PathBuf,
    source_filename: String,
    container_kind: PatchContainerKind,
    binary_patches: Vec<DiscoveredBinaryPatch>,
    umd_files: Vec<DiscoveredUmdFile>,
    translation_jsons: Vec<String>,
    loose_assets: Vec<String>,
    credit_docs: Vec<PatchCreditDoc>,
    skipped_helper_files: Vec<String>,
    detected_disc_ids: BTreeSet<String>,
    detected_series_ids: BTreeSet<String>,
    text_corpus_for_hints: Vec<String>,
}

impl InspectionAccumulator {
    fn new(source_path: PathBuf, source_filename: String) -> Self {
        let mut acc = Self {
            source_path,
            source_filename: source_filename.clone(),
            container_kind: PatchContainerKind::SingleFile,
            binary_patches: Vec::new(),
            umd_files: Vec::new(),
            translation_jsons: Vec::new(),
            loose_assets: Vec::new(),
            credit_docs: Vec::new(),
            skipped_helper_files: Vec::new(),
            detected_disc_ids: BTreeSet::new(),
            detected_series_ids: BTreeSet::new(),
            text_corpus_for_hints: Vec::new(),
        };
        acc.scan_text_for_hints(&source_filename);
        acc
    }

    fn scan_text_for_hints(&mut self, text: &str) {
        if self.text_corpus_for_hints.len() < 64 {
            let truncated: String = text.chars().take(4096).collect();
            self.text_corpus_for_hints.push(truncated);
        }
        for id in extract_disc_ids_from_text(text) {
            let sid = canonical_series_save_id(&id);
            self.detected_disc_ids.insert(id);
            self.detected_series_ids.insert(sid);
        }
        for sid in infer_series_ids_from_keywords(text) {
            self.detected_series_ids.insert(sid);
        }
    }

    fn register_binary_patch(&mut self, rel_path: &str, hdr: BinaryPatchHeader, size: u64) {
        self.scan_text_for_hints(rel_path);
        if let Some(ref desc) = hdr.description {
            self.scan_text_for_hints(desc);
        }
        if let Some(ref meta) = hdr.extended_metadata {
            self.scan_text_for_hints(meta);
            let doc_name = match hdr.format {
                BinaryPatchFormat::Ppf1 | BinaryPatchFormat::Ppf2 | BinaryPatchFormat::Ppf3 => {
                    "FILE_ID.DIZ"
                }
                BinaryPatchFormat::Bps => "BPS_METADATA.txt",
                _ => "PATCH_METADATA.txt",
            };
            self.push_credit_doc(doc_name, meta.clone());
        } else if let Some(ref desc) = hdr.description {
            if desc.len() >= 6 {
                let doc_name = match hdr.format {
                    BinaryPatchFormat::Vcdiff => "VCDIFF_HEADER.txt",
                    _ => "PATCH_HEADER.txt",
                };
                self.push_credit_doc(doc_name, desc.clone());
            }
        }

        let target_umd_file_hint = infer_umd_file_target_for_binary_patch(rel_path);
        let disc_id_hint = extract_disc_ids_from_text(rel_path).into_iter().next();
        let disc_number_hint = infer_disc_number_hint(rel_path);

        self.binary_patches.push(DiscoveredBinaryPatch {
            rel_path: rel_path.to_string(),
            format: hdr.format,
            header: hdr,
            size,
            target_umd_file_hint,
            disc_id_hint,
            disc_number_hint,
        });
    }

    fn register_translation_json(&mut self, rel_path: &str, content: &str) {
        self.scan_text_for_hints(rel_path);
        let leaf = rel_path.rsplit('/').next().unwrap_or(rel_path);
        if let Ok(val) = serde_json::from_str::<serde_json::Value>(content) {
            if let Some(did) = val.get("disc_id").and_then(|v| v.as_str()) {
                let fmt = format_disc_id(did);
                if looks_like_ps_disc_id(&fmt) {
                    self.detected_series_ids
                        .insert(canonical_series_save_id(&fmt));
                    self.detected_disc_ids.insert(fmt);
                }
            }
        }
        if !leaf.eq_ignore_ascii_case("_manifest.json")
            && !leaf.eq_ignore_ascii_case("patch_meta.json")
        {
            self.translation_jsons.push(rel_path.to_string());
        }
    }

    fn register_umd_file(
        &mut self,
        rel_path: &str,
        target_hint: String,
        size: u64,
        sample: Option<&[u8]>,
    ) {
        self.scan_text_for_hints(rel_path);
        if let Some(bytes) = sample {
            self.probe_umd_file_bytes_for_disc_id(&target_hint, bytes);
        }
        let disc_id_hint = extract_disc_ids_from_text(rel_path).into_iter().next();
        let disc_number_hint = infer_disc_number_hint(rel_path);
        self.umd_files.push(DiscoveredUmdFile {
            rel_path: rel_path.to_string(),
            target_hint,
            size,
            disc_id_hint,
            disc_number_hint,
        });
    }

    fn probe_umd_file_bytes_for_disc_id(&mut self, hint: &str, bytes: &[u8]) {
        let low = hint.to_ascii_lowercase();
        let leaf = low.rsplit('/').next().unwrap_or(&low);
        if leaf == "umd_data.bin" {
            if let Ok(u) = UmdData::parse(bytes) {
                let id = format_disc_id(&u.disc_id);
                self.detected_series_ids
                    .insert(canonical_series_save_id(&id));
                self.detected_disc_ids.insert(id);
            }
        } else if leaf == "param.sfo" {
            if let Ok(sfo) = ParamSfo::parse(bytes) {
                if let Some(id) = sfo.disc_id() {
                    let fmt = format_disc_id(id);
                    self.detected_series_ids
                        .insert(canonical_series_save_id(&fmt));
                    self.detected_disc_ids.insert(fmt);
                }
            }
        } else if leaf == "envpsp.dat" {
            if let Some(env) = EnvPspDiscHeader::parse(bytes) {
                for id in [env.active_disc_id, env.disc1_id, env.disc2_id]
                    .into_iter()
                    .flatten()
                {
                    let fmt = format_disc_id(&id);
                    if looks_like_ps_disc_id(&fmt) {
                        self.detected_series_ids
                            .insert(canonical_series_save_id(&fmt));
                        self.detected_disc_ids.insert(fmt);
                    }
                }
            }
        } else if leaf == "first.dat" {
            if let Ok(gpda) = GpdaArchive::parse(bytes) {
                if let Ok(text_gpda) = gpda.open_nested("text") {
                    if let Ok(utf8_raw) = text_gpda.read_decompressed("utf8.txt.gz") {
                        let txt = String::from_utf8_lossy(&utf8_raw);
                        self.scan_text_for_hints(&txt);
                    }
                }
            }
        }
    }

    fn push_credit_doc(&mut self, filename: &str, content: String) {
        let trimmed = content.trim();
        if trimmed.is_empty() {
            return;
        }
        if self
            .credit_docs
            .iter()
            .any(|d| d.filename.eq_ignore_ascii_case(filename))
        {
            return;
        }
        self.credit_docs.push(PatchCreditDoc {
            filename: filename.to_string(),
            content: trimmed.to_string(),
        });
    }

    fn finalize(mut self) -> Result<InspectedCommunityPatch> {
        let has_bin = !self.binary_patches.is_empty();
        let has_umd = !self.umd_files.is_empty();
        let has_json = !self.translation_jsons.is_empty();
        let has_loose = !self.loose_assets.is_empty();

        if !has_bin && !has_umd && !has_json && !has_loose {
            return Err(EngineError::Runtime(format!(
                "no supported patch files (.xdelta, .ppf, .bps, .ups, .ips, UMD replacement files, or JSON translations) were found inside {}",
                self.source_filename
            )));
        }

        let kinds_present = usize::from(has_bin)
            + usize::from(has_umd)
            + usize::from(has_json)
            + usize::from(has_loose);

        let payload_kind = if kinds_present > 1 {
            PatchPayloadKind::MixedCommunityBundle
        } else if has_bin {
            PatchPayloadKind::BinaryDelta
        } else if has_umd {
            PatchPayloadKind::UmdFileOverlay
        } else if has_json {
            PatchPayloadKind::JsonTranslationPack
        } else {
            PatchPayloadKind::LooseAssetOverlay
        };

        let format_label = match payload_kind {
            PatchPayloadKind::BinaryDelta => {
                let mut names: Vec<&str> = self
                    .binary_patches
                    .iter()
                    .map(|b| b.format.display_name())
                    .collect();
                names.dedup();
                names.join(" + ")
            }
            PatchPayloadKind::UmdFileOverlay => "UMD File Patch Pack".to_string(),
            PatchPayloadKind::JsonTranslationPack => "JSON Translation Pack".to_string(),
            PatchPayloadKind::LooseAssetOverlay => "Loose Asset Mod Pack".to_string(),
            PatchPayloadKind::MixedCommunityBundle => {
                if has_bin {
                    format!("{} + Assets", self.binary_patches[0].format.display_name())
                } else {
                    "Community Patch Bundle".to_string()
                }
            }
        };

        // Sort credit docs so README / CREDITS / LICENSE appear first.
        self.credit_docs
            .sort_by_key(|d| credit_doc_priority(&d.filename));
        let attribution = build_attribution(
            &self.source_filename,
            &self.text_corpus_for_hints,
            self.credit_docs,
        );

        Ok(InspectedCommunityPatch {
            source_path: self.source_path,
            source_filename: self.source_filename,
            container_kind: self.container_kind,
            payload_kind,
            format_label,
            attribution,
            detected_disc_ids: self.detected_disc_ids.into_iter().collect(),
            detected_series_ids: self.detected_series_ids.into_iter().collect(),
            binary_patches: self.binary_patches,
            umd_files: self.umd_files,
            translation_jsons: self.translation_jsons,
            loose_assets: self.loose_assets,
            skipped_helper_files: self.skipped_helper_files,
        })
    }
}

fn inspect_directory_recursive(
    root: &Path,
    dir: &Path,
    acc: &mut InspectionAccumulator,
) -> Result<()> {
    let mut entries: Vec<_> = std::fs::read_dir(dir)?.flatten().collect();
    entries.sort_by_key(|e| e.file_name());

    for entry in entries {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if is_junk_metadata_entry(&name) {
            continue;
        }
        if p.is_dir() {
            inspect_directory_recursive(root, &p, acc)?;
            continue;
        }
        if !p.is_file() {
            continue;
        }
        let rel = p
            .strip_prefix(root)
            .unwrap_or(&p)
            .to_string_lossy()
            .replace('\\', "/");
        let size = entry.metadata().map(|m| m.len()).unwrap_or(0);

        if is_unsafe_helper_file(&rel) {
            acc.skipped_helper_files.push(rel);
            continue;
        }
        if is_credit_doc_path(&rel) && size <= MAX_CREDIT_DOC_BYTES {
            if let Ok(bytes) = std::fs::read(&p) {
                let text = decode_doc_bytes(&bytes);
                acc.scan_text_for_hints(&text);
                acc.push_credit_doc(rel.rsplit('/').next().unwrap_or(&rel), text);
            }
            continue;
        }

        // Check binary patch magic bytes first!
        let mut magic = [0u8; 8];
        let mlen = File::open(&p)
            .and_then(|mut f| read_prefix(&mut f, &mut magic).map_err(std::io::Error::other))
            .unwrap_or(0);
        if detect_binary_patch_format(&magic[..mlen]).is_some() {
            if let Ok(hdr) = inspect_binary_patch_file(&p) {
                acc.register_binary_patch(&rel, hdr, size);
                continue;
            }
        }

        if let Some(umd_hint) = classify_umd_replacement_path(&rel) {
            let sample = if size <= MAX_META_PROBE_BYTES && is_metadata_rich_umd_file(&umd_hint) {
                std::fs::read(&p).ok()
            } else {
                None
            };
            acc.register_umd_file(&rel, umd_hint, size, sample.as_deref());
            continue;
        }

        if rel.to_ascii_lowercase().ends_with(".json") && size <= MAX_JSON_INSPECT_BYTES {
            if let Ok(raw) = std::fs::read_to_string(&p) {
                acc.register_translation_json(&rel, &raw);
                continue;
            }
        }

        if is_loose_asset_override_path(&rel) {
            acc.scan_text_for_hints(&rel);
            acc.loose_assets.push(rel);
        }
    }
    Ok(())
}

fn inspect_zip_file(path: &Path, acc: &mut InspectionAccumulator) -> Result<()> {
    let mut zip = ZipArchive::open_file(path)?;
    let entries = zip.entries().to_vec();

    for entry in entries {
        if entry.is_dir || is_junk_archive_path(&entry.name) {
            continue;
        }
        if is_unsafe_helper_file(&entry.name) {
            acc.skipped_helper_files.push(entry.name);
            continue;
        }
        if is_credit_doc_path(&entry.name) && entry.uncompressed_size <= MAX_CREDIT_DOC_BYTES {
            if let Ok(bytes) = zip.read_entry_capped(&entry, MAX_CREDIT_DOC_BYTES) {
                let text = decode_doc_bytes(&bytes);
                acc.scan_text_for_hints(&text);
                acc.push_credit_doc(entry.name.rsplit('/').next().unwrap_or(&entry.name), text);
            }
            continue;
        }

        let low = entry.name.to_ascii_lowercase();
        let likely_binary_patch = has_binary_patch_extension(&low);

        // Inspect binary patch header by streaming just the entry (or reading header if large).
        if likely_binary_patch
            || (!low.ends_with(".json")
                && classify_umd_replacement_path(&entry.name).is_none()
                && !is_loose_asset_override_path(&entry.name)
                && entry.uncompressed_size <= 64 * 1024 * 1024)
        {
            if entry.uncompressed_size <= 64 * 1024 * 1024 {
                if let Ok(bytes) = zip.read_entry_capped(&entry, 64 * 1024 * 1024) {
                    if detect_binary_patch_format(&bytes).is_some() {
                        if let Ok(hdr) = inspect_binary_patch_reader(&mut Cursor::new(&bytes)) {
                            acc.register_binary_patch(&entry.name, hdr, entry.uncompressed_size);
                            continue;
                        }
                    }
                }
            } else if likely_binary_patch {
                // Large >64 MiB binary patch inside ZIP: stream to a tiny header probe via temp file or infer from extension.
                if let Ok(hdr) = inspect_large_zip_binary_patch_header(&mut zip, &entry) {
                    acc.register_binary_patch(&entry.name, hdr, entry.uncompressed_size);
                    continue;
                }
            }
        }

        if let Some(umd_hint) = classify_umd_replacement_path(&entry.name) {
            let sample = if entry.uncompressed_size <= MAX_META_PROBE_BYTES
                && is_metadata_rich_umd_file(&umd_hint)
            {
                zip.read_entry_capped(&entry, MAX_META_PROBE_BYTES).ok()
            } else {
                None
            };
            acc.register_umd_file(
                &entry.name,
                umd_hint,
                entry.uncompressed_size,
                sample.as_deref(),
            );
            continue;
        }

        if low.ends_with(".json") && entry.uncompressed_size <= MAX_JSON_INSPECT_BYTES {
            if let Ok(bytes) = zip.read_entry_capped(&entry, MAX_JSON_INSPECT_BYTES) {
                let raw = String::from_utf8_lossy(&bytes);
                acc.register_translation_json(&entry.name, &raw);
                continue;
            }
        }

        if is_loose_asset_override_path(&entry.name) {
            acc.scan_text_for_hints(&entry.name);
            acc.loose_assets.push(entry.name);
        }
    }
    Ok(())
}

fn inspect_large_zip_binary_patch_header<R: Read + std::io::Seek>(
    zip: &mut ZipArchive<R>,
    entry: &ogw_vfs::ZipEntry,
) -> Result<BinaryPatchHeader> {
    let tmp = std::env::temp_dir().join(format!(
        "ogw_zip_patch_hdr_{}_{}.bin",
        std::process::id(),
        now_nanos()
    ));
    let res = zip
        .extract_entry_to_file(entry, &tmp)
        .map_err(EngineError::from)
        .and_then(|_| Ok(inspect_binary_patch_file(&tmp)?));
    let _ = std::fs::remove_file(&tmp);
    res
}

fn inspect_tar_file(path: &Path, gzipped: bool, acc: &mut InspectionAccumulator) -> Result<()> {
    let raw = if gzipped {
        let f = File::open(path)?;
        let dec = GzDecoder::new(f);
        let mut buf = Vec::new();
        dec.take(256 * 1024 * 1024).read_to_end(&mut buf)?;
        buf
    } else {
        std::fs::read(path)?
    };
    let tar = TarArchive::parse(&raw)?;
    for (idx, entry) in tar.entries().iter().enumerate() {
        let Some(clean) = ogw_vfs::sanitize_zip_entry_path(&entry.name) else {
            continue;
        };
        if is_junk_archive_path(&clean) {
            continue;
        }
        if is_unsafe_helper_file(&clean) {
            acc.skipped_helper_files.push(clean);
            continue;
        }
        let Ok(bytes) = tar.entry_bytes(idx) else {
            continue;
        };
        let size = bytes.len() as u64;
        if is_credit_doc_path(&clean) && size <= MAX_CREDIT_DOC_BYTES {
            let text = decode_doc_bytes(bytes);
            acc.scan_text_for_hints(&text);
            acc.push_credit_doc(clean.rsplit('/').next().unwrap_or(&clean), text);
            continue;
        }
        if detect_binary_patch_format(bytes).is_some() {
            if let Ok(hdr) = inspect_binary_patch_reader(&mut Cursor::new(bytes)) {
                acc.register_binary_patch(&clean, hdr, size);
                continue;
            }
        }
        if let Some(umd_hint) = classify_umd_replacement_path(&clean) {
            let sample = if is_metadata_rich_umd_file(&umd_hint) {
                Some(bytes)
            } else {
                None
            };
            acc.register_umd_file(&clean, umd_hint, size, sample);
            continue;
        }
        if clean.to_ascii_lowercase().ends_with(".json") && size <= MAX_JSON_INSPECT_BYTES {
            let raw_str = String::from_utf8_lossy(bytes);
            acc.register_translation_json(&clean, &raw_str);
            continue;
        }
        if is_loose_asset_override_path(&clean) {
            acc.scan_text_for_hints(&clean);
            acc.loose_assets.push(clean);
        }
    }
    Ok(())
}

pub(crate) fn extract_external_archive_to_dir(
    archive_path: &Path,
    kind: &str,
    dest_dir: &Path,
) -> Result<()> {
    #[cfg(not(target_os = "android"))]
    {
        use std::process::Command;

        std::fs::create_dir_all(dest_dir)?;
        let tools: &[(&str, Vec<String>)] = if kind == "7z" {
            &[
                (
                    "7z",
                    vec![
                        "x".into(),
                        "-y".into(),
                        format!("-o{}", dest_dir.display()),
                        archive_path.display().to_string(),
                    ],
                ),
                (
                    "7zz",
                    vec![
                        "x".into(),
                        "-y".into(),
                        format!("-o{}", dest_dir.display()),
                        archive_path.display().to_string(),
                    ],
                ),
                (
                    "7za",
                    vec![
                        "x".into(),
                        "-y".into(),
                        format!("-o{}", dest_dir.display()),
                        archive_path.display().to_string(),
                    ],
                ),
            ]
        } else {
            &[
                (
                    "unrar",
                    vec![
                        "x".into(),
                        "-y".into(),
                        archive_path.display().to_string(),
                        format!("{}/", dest_dir.display()),
                    ],
                ),
                (
                    "7z",
                    vec![
                        "x".into(),
                        "-y".into(),
                        format!("-o{}", dest_dir.display()),
                        archive_path.display().to_string(),
                    ],
                ),
            ]
        };

        for (bin, args) in tools {
            match Command::new(bin).args(args).output() {
                Ok(out) if out.status.success() => return Ok(()),
                Ok(_) => continue,
                Err(_) => continue,
            }
        }
        Err(EngineError::Runtime(format!(
            "cannot extract .{kind} archive directly (no `{}` tool found on PATH). Extract the .{kind} archive first, then drag the extracted folder (or the .xdelta / .ppf / .zip inside) into OpenGuyzware!",
            if kind == "7z" { "7z" } else { "unrar/7z" }
        )))
    }
    #[cfg(target_os = "android")]
    {
        let _ = (archive_path, dest_dir);
        Err(EngineError::Runtime(format!(
            "extract the .{kind} archive first, then select the extracted folder or .zip / .xdelta / .ppf file"
        )))
    }
}

fn inspect_external_archive_via_temp(
    archive_path: &Path,
    kind: &str,
    acc: &mut InspectionAccumulator,
) -> Result<()> {
    let tmp = std::env::temp_dir().join(format!(
        "ogw_ext_arc_{}_{}",
        std::process::id(),
        now_nanos()
    ));
    let res = extract_external_archive_to_dir(archive_path, kind, &tmp)
        .and_then(|()| inspect_directory_recursive(&tmp, &tmp, acc));
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

// ============================================================================
// Classification & Attribution Heuristics (Clean-Room, Zero Fabrication)
// ============================================================================

pub(crate) fn is_junk_metadata_entry(name: &str) -> bool {
    name.starts_with('.')
        || name.eq_ignore_ascii_case("__MACOSX")
        || name.eq_ignore_ascii_case("Thumbs.db")
        || name.eq_ignore_ascii_case("desktop.ini")
}

pub(crate) fn is_junk_archive_path(rel_path: &str) -> bool {
    rel_path.split('/').any(is_junk_metadata_entry)
}

pub(crate) fn is_unsafe_helper_file(rel_path: &str) -> bool {
    let low = rel_path.to_ascii_lowercase();
    let leaf = low.rsplit('/').next().unwrap_or(&low);
    matches!(
        leaf.rsplit('.').next().unwrap_or(""),
        "exe"
            | "dll"
            | "bat"
            | "cmd"
            | "sh"
            | "command"
            | "vbs"
            | "ps1"
            | "msi"
            | "dmg"
            | "so"
            | "dylib"
    ) || leaf == "mkisofs"
        || leaf == "xdelta3"
        || leaf == "xdelta"
        || leaf == "cygiconv-2"
        || leaf == "cygwin1"
}

pub(crate) fn is_credit_doc_path(rel_path: &str) -> bool {
    let low = rel_path.to_ascii_lowercase();
    let leaf = low.rsplit('/').next().unwrap_or(&low);
    if leaf.contains("readme")
        || leaf.contains("credit")
        || leaf.contains("license")
        || leaf.contains("licence")
        || leaf.contains("copying")
        || leaf.contains("changelog")
        || leaf.contains("changes")
        || leaf.contains("rules")
        || leaf.contains("notice")
        || leaf.contains("file_id.diz")
    {
        return matches!(
            leaf.rsplit('.').next().unwrap_or(""),
            "txt" | "md" | "nfo" | "diz" | "rst" | "rtf"
        ) || !leaf.contains('.');
    }
    // Root-level standalone `.txt` / `.md` / `.nfo` / `.diz` (excluding game text tables like `AlbumList.txt`)
    let depth = rel_path.matches('/').count();
    if depth <= 1
        && matches!(
            leaf.rsplit('.').next().unwrap_or(""),
            "txt" | "md" | "nfo" | "diz"
        )
        && !is_game_text_table_leaf(leaf)
    {
        return true;
    }
    false
}

fn is_game_text_table_leaf(leaf_low: &str) -> bool {
    matches!(
        leaf_low,
        "albumlist.txt"
            | "scriptlist.txt"
            | "scriptname.txt"
            | "charaname.txt"
            | "placename.txt"
            | "selist.txt"
            | "utf8.txt"
            | "utf16.txt"
            | "vl_flg.txt"
    ) || leaf_low.starts_with("hit")
}

fn has_binary_patch_extension(low_path: &str) -> bool {
    matches!(
        low_path.rsplit('.').next().unwrap_or(""),
        "xdelta" | "xdelta3" | "vcdiff" | "delta" | "patch" | "xd" | "ppf" | "bps" | "ups" | "ips"
    )
}

pub(crate) fn classify_umd_replacement_path(rel_path: &str) -> Option<String> {
    let norm = rel_path.replace('\\', "/");
    let low = norm.to_ascii_lowercase();

    // Direct `PSP_GAME/...` or `PS3_GAME/...` rooted anywhere inside archive/folder (e.g. `patch/PSP_GAME/USRDIR/first.dat`)
    for marker in ["psp_game/", "ps3_game/"] {
        if let Some(pos) = low.find(marker) {
            let sub = &norm[pos..];
            let sub_low = sub.to_ascii_lowercase();
            // Skip firmware update blobs and MIPS executables
            if sub_low.contains("/sysdir/update/")
                || sub_low.ends_with("/eboot.bin")
                || sub_low.ends_with("/boot.bin")
            {
                return None;
            }
            return Some(sub.to_string());
        }
    }

    let leaf = norm.rsplit('/').next().unwrap_or(&norm);
    let leaf_low = leaf.to_ascii_lowercase();

    // Known Guyzware UMD-level data files commonly placed directly under `data/` in repacker packs
    // (e.g. Rinjinbu's `data/first.dat`, `data/RES.DAT`, `data/envpsp.dat`, or CPK/PS3 replacements).
    let is_known_umd_leaf = matches!(
        leaf_low.as_str(),
        "first.dat"
            | "res.dat"
            | "resource.dat"
            | "envpsp.dat"
            | "1flist.dir"
            | "3flist.dir"
            | "font.gf"
            | "param.sfo"
            | "icon0.png"
            | "pic1.png"
            | "umd_data.bin"
            | "ps3_disc.sfb"
    ) || leaf_low.ends_with(".cpk")
        || leaf_low.ends_with(".afs")
        || leaf_low.ends_with(".awb")
        || leaf_low.ends_with(".pmf")
        || leaf_low.ends_with(".usm");

    if is_known_umd_leaf {
        return Some(leaf.to_string());
    }

    // Gen 1.0 loose UMD directories (`data/script/*.dat`, `data/bg/*.gim`, `data/bu/*.gim`, etc.)
    for prefix in [
        "data/script/",
        "data/bg/",
        "data/bu/",
        "data/obj/",
        "data/mp_",
    ] {
        if let Some(pos) = low.find(prefix) {
            return Some(format!("PSP_GAME/USRDIR/{}", &norm[pos..]));
        }
    }

    None
}

fn is_metadata_rich_umd_file(hint: &str) -> bool {
    let low = hint.to_ascii_lowercase();
    let leaf = low.rsplit('/').next().unwrap_or(&low);
    matches!(
        leaf,
        "umd_data.bin" | "param.sfo" | "envpsp.dat" | "first.dat" | "ps3_disc.sfb"
    )
}

pub(crate) fn is_loose_asset_override_path(rel_path: &str) -> bool {
    let low = rel_path.to_ascii_lowercase();
    let leaf = low.rsplit('/').next().unwrap_or(&low);
    matches!(
        leaf.rsplit('.').next().unwrap_or(""),
        "gim" | "obj" | "gz" | "csv" | "png" | "tga" | "moc" | "mtn" | "phyre"
    ) || is_game_text_table_leaf(leaf)
}

fn infer_umd_file_target_for_binary_patch(rel_path: &str) -> Option<String> {
    let leaf = rel_path.rsplit('/').next().unwrap_or(rel_path);
    let low = leaf.to_ascii_lowercase();
    let stem = [
        ".xdelta3", ".xdelta", ".vcdiff", ".delta", ".patch", ".xd", ".ppf", ".bps", ".ups", ".ips",
    ]
    .iter()
    .find_map(|ext| low.strip_suffix(ext))
    .unwrap_or(&low);

    if matches!(
        stem,
        "first.dat"
            | "res.dat"
            | "resource.dat"
            | "envpsp.dat"
            | "font.gf"
            | "script.cpk"
            | "graph.cpk"
            | "data.cpk"
            | "strm.cpk"
    ) || stem.ends_with(".cpk")
        || stem.ends_with(".dat")
    {
        return Some(stem.to_string());
    }
    None
}

pub(crate) fn infer_disc_number_hint(path: &str) -> Option<u8> {
    let low = path.to_ascii_lowercase();
    if low.contains("disc2")
        || low.contains("disc 2")
        || low.contains("disc_2")
        || low.contains("disc-2")
        || low.contains("_d2")
        || low.contains("-d2")
        || low.contains("cd2")
        || low.contains("npjh50569")
        || low.contains("npjh-50569")
    {
        return Some(2);
    }
    if low.contains("disc1")
        || low.contains("disc 1")
        || low.contains("disc_1")
        || low.contains("disc-1")
        || low.contains("_d1")
        || low.contains("-d1")
        || low.contains("cd1")
        || low.contains("npjh50568")
        || low.contains("npjh-50568")
    {
        return Some(1);
    }
    None
}

pub(crate) fn looks_like_ps_disc_id(formatted: &str) -> bool {
    let b = formatted.as_bytes();
    b.len() == 10
        && b[4] == b'-'
        && b[0..4].iter().all(u8::is_ascii_uppercase)
        && b[5..10].iter().all(u8::is_ascii_digit)
        && matches!(
            &formatted[0..2],
            "UL" | "NP" | "BL" | "BC" | "UC" | "SL" | "SC" | "PC"
        )
}

/// Extracts canonical hyphenated PlayStation serials (e.g. `ULJS-00186`, `NPJH-50568`, `BLJS-10238`)
/// from arbitrary filenames, READMEs, or metadata strings.
pub(crate) fn extract_disc_ids_from_text(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = BTreeSet::new();
    let mut i = 0usize;
    while i + 9 <= bytes.len() {
        let prefix_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if prefix_ok && bytes[i..i + 4].iter().all(u8::is_ascii_alphabetic) {
            let pfx = String::from_utf8_lossy(&bytes[i..i + 4]).to_ascii_uppercase();
            if matches!(
                pfx.as_str(),
                "ULJS"
                    | "ULJM"
                    | "ULUS"
                    | "ULES"
                    | "NPJH"
                    | "NPJB"
                    | "NPUH"
                    | "NPEH"
                    | "BLJS"
                    | "BLJM"
                    | "BLUS"
                    | "BLES"
                    | "BCJS"
                    | "PCSG"
                    | "PCSE"
                    | "PCSB"
            ) {
                let (digits_start, end) = if i + 10 <= bytes.len()
                    && (bytes[i + 4] == b'-' || bytes[i + 4] == b'_' || bytes[i + 4] == b' ')
                {
                    (i + 5, i + 10)
                } else {
                    (i + 4, i + 9)
                };
                if end <= bytes.len()
                    && bytes[digits_start..end].iter().all(u8::is_ascii_digit)
                    && (end == bytes.len() || !bytes[end].is_ascii_alphanumeric())
                {
                    let digits = std::str::from_utf8(&bytes[digits_start..end]).unwrap_or("");
                    out.insert(format!("{pfx}-{digits}"));
                    i = end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out.into_iter().collect()
}

fn infer_series_ids_from_keywords(text: &str) -> Vec<String> {
    let low = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut add = |id: &str| {
        if !out.iter().any(|s| s == id) {
            out.push(id.to_string());
        }
    };

    if low.contains("toradora") || low.contains("taiga-aisaka") {
        add("ULJS-00186");
    }
    if low.contains("oreimo") || low.contains("ore no imouto") || low.contains("imouto") {
        if low.contains("happy end") || low.contains("happyend") {
            add("BLJS-10238");
        } else if low.contains("tsuzuku")
            || low.contains("oreimo2")
            || low.contains("oreimo 2")
            || low.contains("portable 2")
            || low.contains("portable2")
            || low.contains("disc 2")
            || low.contains("disc2")
        {
            add("NPJH-50568");
        } else {
            add("ULJS-00358");
        }
    }
    if low.contains("haruhi") {
        if low.contains("tsuisou") || low.contains("reminiscence") {
            add("ULJS-00371");
        } else if low.contains("yakusoku") || low.contains("promise") {
            add("ULJS-00124");
        }
    }
    if low.contains("haganai") || low.contains("tomodachi ga sukunai") {
        add("ULJS-00459");
    }
    if low.contains("ookami kakushi") || low.contains("okami kakushi") {
        add("ULJM-05413");
    }
    if low.contains("anohana") || low.contains("ano hi mita hana") {
        add("ULJM-06115");
    }
    if low.contains("toaru") && low.contains("ensemble") {
        add("NPJH-50700");
    }
    if low.contains("henneko") || low.contains("hentai ouji") {
        add("ULJM-06305");
    }
    out
}

fn titles_for_series(series_ids: &[String]) -> Vec<String> {
    series_ids
        .iter()
        .filter_map(|id| lookup_known_game(id).map(|g| g.title.to_string()))
        .collect()
}

fn credit_doc_priority(filename: &str) -> u8 {
    let low = filename.to_ascii_lowercase();
    if low.contains("readme") {
        0
    } else if low.contains("credit") {
        1
    } else if low.contains("license") || low.contains("licence") || low.contains("rules") {
        2
    } else if low.contains("file_id.diz") {
        3
    } else {
        4
    }
}

fn build_attribution(
    source_filename: &str,
    corpus: &[String],
    credit_docs: Vec<PatchCreditDoc>,
) -> PatchAttribution {
    let combined = format!(
        "{}\n{}",
        source_filename,
        corpus
            .iter()
            .take(8)
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join("\n")
    );
    let (language, language_code) = detect_language(&combined);
    let version = detect_version(source_filename)
        .or_else(|| credit_docs.iter().find_map(|d| detect_version(&d.content)));
    let authors = credit_docs
        .iter()
        .find_map(|d| extract_author_line(&d.content));

    let credits_summary = credit_docs.first().map(|doc| {
        let lines: Vec<&str> = doc
            .content
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.chars().all(|c| c == '=' || c == '-' || c == '*'))
            .take(4)
            .collect();
        let joined = lines.join(" · ");
        if joined.chars().count() > 220 {
            let prefix: String = joined.chars().take(219).collect();
            format!("{}…", prefix.trim_end())
        } else {
            joined
        }
    });

    PatchAttribution {
        language: language.to_string(),
        language_code: language_code.to_string(),
        version,
        authors,
        credits_summary,
        credit_docs,
    }
}

fn detect_language(text: &str) -> (&'static str, &'static str) {
    let low = text.to_ascii_lowercase();
    if low.contains("english")
        || low.contains("_en")
        || low.contains("-en")
        || low.contains("[en]")
        || low.contains("(en)")
        || low.contains("eng")
    {
        ("English", "EN")
    } else if low.contains("spanish")
        || low.contains("español")
        || low.contains("espanol")
        || low.contains("[es]")
    {
        ("Español", "ES")
    } else if low.contains("french")
        || low.contains("français")
        || low.contains("francais")
        || low.contains("[fr]")
    {
        ("Français", "FR")
    } else if low.contains("german") || low.contains("deutsch") || low.contains("[de]") {
        ("Deutsch", "DE")
    } else if low.contains("portuguese")
        || low.contains("português")
        || low.contains("pt-br")
        || low.contains("[pt]")
    {
        ("Português", "PT")
    } else if low.contains("russian") || low.contains("русский") || low.contains("[ru]") {
        ("Русский", "RU")
    } else if low.contains("chinese")
        || low.contains("中文")
        || low.contains("汉化")
        || low.contains("漢化")
    {
        ("中文", "ZH")
    } else if low.contains("korean") || low.contains("한국어") || low.contains("한글") {
        ("한국어", "KO")
    } else if low.contains("italian") || low.contains("italiano") || low.contains("[it]") {
        ("Italiano", "IT")
    } else {
        ("English", "EN")
    }
}

fn detect_version(text: &str) -> Option<String> {
    // Strip common archive / patch filename extensions before scanning for `v1.10` tokens.
    let mut cleaned = text.to_string();
    for ext in [
        ".tar.gz", ".xdelta3", ".xdelta", ".vcdiff", ".patch", ".delta", ".zip", ".tgz", ".tar",
        ".7z", ".rar", ".ppf", ".bps", ".ups", ".ips", ".json", ".xd",
    ] {
        if cleaned.to_ascii_lowercase().ends_with(ext) {
            let new_len = cleaned.len() - ext.len();
            cleaned.truncate(new_len);
        }
    }
    for token in cleaned
        .split(|c: char| c.is_whitespace() || matches!(c, '_' | '-' | '(' | ')' | '[' | ']' | ','))
    {
        let t = token.trim_matches(|c: char| c == '.' || c == ':');
        if let Some(rest) = t.strip_prefix('v').or_else(|| t.strip_prefix('V')) {
            if !rest.is_empty()
                && rest.len() <= 12
                && rest.as_bytes()[0].is_ascii_digit()
                && rest.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.')
            {
                // Trim trailing non-version extension segments if any remain (e.g. "1.10.txt")
                let ver = rest.split('.').take_while(|seg| {
                    !seg.is_empty()
                        && seg.as_bytes()[0].is_ascii_digit()
                        && seg.bytes().all(|b| b.is_ascii_alphanumeric())
                });
                let joined: Vec<&str> = ver.collect();
                if !joined.is_empty() {
                    return Some(format!("v{}", joined.join(".")));
                }
            }
        }
    }
    None
}

fn extract_author_line(text: &str) -> Option<String> {
    // Check BPS-style `<author>...</author>` XML tag first.
    if let Some(start) = text.find("<author>") {
        let rest = &text[start + "<author>".len()..];
        if let Some(end) = rest.find("</author>") {
            let val = rest[..end].trim();
            if !val.is_empty() {
                return Some(val.to_string());
            }
        }
    }
    for line in text.lines().take(60) {
        let trimmed = line.trim();
        let low = trimmed.to_ascii_lowercase();
        for prefix in [
            "translated by:",
            "translated by ",
            "translation by:",
            "translation by ",
            "translation:",
            "author:",
            "authors:",
            "team:",
            "group:",
            "credits:",
            "by:",
        ] {
            if low.starts_with(prefix) {
                let val = trimmed[prefix.len()..].trim();
                if !val.is_empty() && val.chars().count() <= 96 {
                    return Some(val.to_string());
                }
            }
        }
    }
    None
}

fn decode_doc_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let units: Vec<u16> = bytes[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

fn read_prefix<R: Read>(r: &mut R, buf: &mut [u8]) -> Result<usize> {
    let mut n = 0usize;
    while n < buf.len() {
        let read = r.read(&mut buf[n..])?;
        if read == 0 {
            break;
        }
        n += read;
    }
    Ok(n)
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0)
}

/// Checks whether a library game entry's discs cover a target disc ID (hyphen-insensitive).
#[allow(dead_code)]
pub(crate) fn game_has_disc_id(game: &GameLibraryEntry, disc_id: &str) -> bool {
    let norm = normalize_disc_id(disc_id);
    game.discs
        .iter()
        .any(|d| normalize_disc_id(&d.disc_id) == norm)
}
