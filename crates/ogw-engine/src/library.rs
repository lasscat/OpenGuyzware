use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_vfs::{
    format_disc_id, inspect_disc_metadata, is_extracted_umd_dir, normalize_disc_id,
    AudioMiddleware, DiscMetadata, EngineGeneration, PortraitBackend,
};
use serde::{Deserialize, Serialize};

use crate::fingerprint::{EngineError, Result};
use crate::patches::{remove_installed_patch_files, InstalledLanguagePatch};
use crate::profile::{canonical_series_save_id, lookup_known_game};
use crate::save::default_user_data_dir;

/// Single mounted disc path belonging to a logical [`GameLibraryEntry`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LibraryDiscEntry {
    /// 1-based disc index (`1` for Disc 1, `2` for Disc 2, etc.).
    pub disc_number: u8,
    /// Canonical hyphenated PSP disc serial (e.g. `"NPJH-50568"`).
    pub disc_id: String,
    /// Path to the `.iso` file or extracted UMD directory on disk.
    pub path: PathBuf,
    /// Optional disc-specific title from `PARAM.SFO` / `envpsp.dat`.
    #[serde(default)]
    pub title: Option<String>,
}

/// Logical Game Library card persisted in `library.json`.
///
/// Multi-disc titles (e.g. *Oreimo Tsuzuku* Disc 1 `NPJH-50568` + Disc 2 `NPJH-50569`)
/// are automatically paired under a single card keyed by `logical_series_id`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GameLibraryEntry {
    /// Canonical logical series key (e.g. `"NPJH-50568"`, `"ULJS-00186"`).
    pub logical_series_id: String,
    /// Display title read from `PSP_GAME/PARAM.SFO` `TITLE` (with known-game fallback).
    pub title: String,
    /// Detected Guyzware engine generation.
    pub generation: EngineGeneration,
    /// Detected CRI audio middleware.
    pub audio_middleware: AudioMiddleware,
    /// Detected character animation backend (Live2D vs MotionPortrait).
    pub portrait_backend: PortraitBackend,
    /// Expected total discs declared on the disc (`1` or `2`).
    #[serde(default = "default_disc_total")]
    pub disc_total: u8,
    /// Ordered disc entries (sorted by `disc_number` ascending).
    #[serde(default)]
    pub discs: Vec<LibraryDiscEntry>,
    /// Cached extracted `PSP_GAME/ICON0.PNG` path on disk (for fast launcher loading).
    #[serde(default)]
    pub icon0_cache_path: Option<PathBuf>,
    /// Cached extracted `PSP_GAME/PIC1.PNG` path on disk (for launcher hero backdrop).
    #[serde(default)]
    pub pic1_cache_path: Option<PathBuf>,
    /// Per-game loose-file mod / fan-translation override directories.
    #[serde(default)]
    pub override_dirs: Vec<PathBuf>,
    /// Managed non-destructive community language patches installed via drag-and-drop or picker.
    #[serde(default)]
    pub language_patches: Vec<InstalledLanguagePatch>,
    /// Optional per-game custom `.ttf` / `.otf` / `.ttc` font file path.
    #[serde(default)]
    pub custom_font_path: Option<PathBuf>,
    /// Unix timestamp when this game was last launched.
    #[serde(default)]
    pub last_played_unix: Option<u64>,
    /// Unix timestamp when this game was first added to the library.
    #[serde(default)]
    pub added_at_unix: u64,
}

fn default_disc_total() -> u8 {
    1
}

impl GameLibraryEntry {
    /// Returns the primary launch disc path (preferring Disc 1 if present).
    pub fn primary_disc_path(&self) -> Option<&PathBuf> {
        self.discs
            .iter()
            .find(|d| d.disc_number == 1)
            .or_else(|| self.discs.first())
            .map(|d| &d.path)
    }

    /// Returns Disc 2's path if paired on this library card.
    pub fn disc2_path(&self) -> Option<&PathBuf> {
        if self.discs.len() < 2 {
            return None;
        }
        self.discs
            .iter()
            .find(|d| d.disc_number == 2)
            .or_else(|| self.discs.get(1))
            .map(|d| &d.path)
    }

    /// Returns all paired disc paths in disc-number order.
    pub fn ordered_disc_paths(&self) -> Vec<PathBuf> {
        self.discs.iter().map(|d| d.path.clone()).collect()
    }

    /// Returns `true` when at least one backing `.iso` or UMD folder currently exists on disk.
    pub fn has_available_disc(&self) -> bool {
        self.discs.iter().any(|d| d.path.exists())
    }

    /// Returns `true` when two or more discs are paired under this card.
    pub fn is_multi_disc(&self) -> bool {
        self.discs.len() > 1
    }

    /// Returns all currently enabled community language patches on this game card.
    pub fn active_language_patches(&self) -> Vec<&InstalledLanguagePatch> {
        self.language_patches
            .iter()
            .filter(|p| p.enabled && p.overlay_dir.is_dir())
            .collect()
    }

    /// Returns a compact active language badge code (e.g. `"EN"`, `"ES"`) when at least one
    /// managed language patch is currently enabled on this game card.
    pub fn active_language_badge(&self) -> Option<String> {
        let active = self.active_language_patches();
        if active.is_empty() {
            return None;
        }
        let mut codes: Vec<&str> = active.iter().map(|p| p.language_code.as_str()).collect();
        codes.dedup();
        Some(codes.join("+"))
    }

    /// Combines enabled community language patch overlays (in install order) with any manual
    /// loose-file override directories (higher precedence so user tweaks can layer cleanly on top).
    pub fn effective_override_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        for patch in &self.language_patches {
            if patch.enabled
                && patch.overlay_dir.is_dir()
                && !dirs.iter().any(|p| p == &patch.overlay_dir)
            {
                dirs.push(patch.overlay_dir.clone());
            }
        }
        for dir in &self.override_dirs {
            if !dirs.iter().any(|p| p == dir) {
                dirs.push(dir.clone());
            }
        }
        dirs
    }
}

/// Summary produced by [`GameLibrary::scan_directory`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LibraryScanReport {
    pub scanned_candidates: usize,
    pub added_or_updated_discs: usize,
    pub paired_games_count: usize,
    pub covers_extracted: usize,
    pub errors: Vec<String>,
}

/// Persistent Game Library backed by `library.json` (used by `ogw-desktop` and `ogw-android`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GameLibrary {
    pub schema_version: u32,
    /// Remembered folders scanned by the user for `.iso` files and extracted UMD directories.
    pub scan_roots: Vec<PathBuf>,
    /// Logical game cards (multi-disc releases automatically merged via `logical_series_id`).
    pub games: Vec<GameLibraryEntry>,
}

impl Default for GameLibrary {
    fn default() -> Self {
        Self {
            schema_version: 1,
            scan_roots: Vec::new(),
            games: Vec::new(),
        }
    }
}

impl GameLibrary {
    /// Default persistent `library.json` path under the platform user data directory.
    pub fn default_library_path() -> PathBuf {
        default_user_data_dir()
            .join("OpenGuyzware")
            .join("library.json")
    }

    /// Default cache directory for extracted PSP `ICON0.PNG` and `PIC1.PNG` cover art.
    pub fn default_cover_cache_dir() -> PathBuf {
        default_user_data_dir().join("OpenGuyzware").join("covers")
    }

    /// Loads `library.json` from `path`, returning `Err` on parse or I/O failure.
    pub fn load(path: impl AsRef<Path>) -> Result<Self> {
        let json = std::fs::read_to_string(path)?;
        let lib: Self = serde_json::from_str(&json)?;
        Ok(lib)
    }

    /// Loads `library.json` from `path` or returns an empty `GameLibrary` if missing/corrupt.
    pub fn load_or_default(path: impl AsRef<Path>) -> Self {
        if !path.as_ref().is_file() {
            return Self::default();
        }
        Self::load(path).unwrap_or_default()
    }

    /// Atomically persists `library.json` to `path` (`.json.tmp` + rename).
    pub fn save(&self, path: impl AsRef<Path>) -> Result<()> {
        let p = path.as_ref();
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_string_pretty(self)?;
        let tmp = p.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, p)?;
        Ok(())
    }

    /// Looks up a game entry by `logical_series_id` (case/hyphen-insensitive).
    pub fn find_game(&self, series_id: &str) -> Option<&GameLibraryEntry> {
        let norm = normalize_disc_id(series_id);
        self.games
            .iter()
            .find(|g| normalize_disc_id(&g.logical_series_id) == norm)
    }

    /// Mutable lookup by `logical_series_id` (case/hyphen-insensitive).
    pub fn find_game_mut(&mut self, series_id: &str) -> Option<&mut GameLibraryEntry> {
        let norm = normalize_disc_id(series_id);
        self.games
            .iter_mut()
            .find(|g| normalize_disc_id(&g.logical_series_id) == norm)
    }

    /// Inspects a single `.iso` file or extracted UMD directory, reads its real `PARAM.SFO` title
    /// and `ICON0.PNG` / `PIC1.PNG` cover art, caches cover PNGs in `cover_cache_dir` (when provided),
    /// and automatically pairs multi-disc releases under one logical [`GameLibraryEntry`] via
    /// `logical_series_id`.
    pub fn add_disc(
        &mut self,
        disc_path: impl AsRef<Path>,
        cover_cache_dir: Option<&Path>,
    ) -> Result<(GameLibraryEntry, bool)> {
        let path_buf = disc_path.as_ref().to_path_buf();
        let meta = inspect_disc_metadata(&path_buf, cover_cache_dir.is_some())?;
        let series_id = resolve_library_series_id(&meta);
        self.upsert_disc_from_metadata(&series_id, &path_buf, &meta, cover_cache_dir)
    }

    /// Explicitly attaches an additional disc (e.g. Disc 2 chosen via file picker) to an existing
    /// library card `target_series_id`, or automatically pairs it if it belongs to that series.
    pub fn attach_disc_to_game(
        &mut self,
        target_series_id: &str,
        disc_path: impl AsRef<Path>,
        cover_cache_dir: Option<&Path>,
    ) -> Result<GameLibraryEntry> {
        let path_buf = disc_path.as_ref().to_path_buf();
        let meta = inspect_disc_metadata(&path_buf, cover_cache_dir.is_some())?;
        let detected_series = resolve_library_series_id(&meta);
        let series_id = if self.find_game(target_series_id).is_some() {
            format_disc_id(target_series_id)
        } else {
            detected_series
        };
        let (entry, _) =
            self.upsert_disc_from_metadata(&series_id, &path_buf, &meta, cover_cache_dir)?;
        Ok(entry)
    }

    fn upsert_disc_from_metadata(
        &mut self,
        series_id: &str,
        disc_path: &Path,
        meta: &DiscMetadata,
        cover_cache_dir: Option<&Path>,
    ) -> Result<(GameLibraryEntry, bool)> {
        let canonical_series = format_disc_id(series_id);
        let (icon0_path, pic1_path, extracted_any) =
            cache_cover_art_files(&canonical_series, meta, cover_cache_dir)?;

        let best_title = choose_display_title(&canonical_series, meta, disc_path);
        let disc_entry = LibraryDiscEntry {
            disc_number: meta.disc_number.max(1),
            disc_id: format_disc_id(&meta.disc_id),
            path: disc_path.to_path_buf(),
            title: meta.title.clone(),
        };

        let norm_series = normalize_disc_id(&canonical_series);
        if let Some(existing) = self
            .games
            .iter_mut()
            .find(|g| normalize_disc_id(&g.logical_series_id) == norm_series)
        {
            // Merge disc entry (replace matching disc_id or disc_number, or append)
            let norm_disc = normalize_disc_id(&disc_entry.disc_id);
            if let Some(slot) = existing
                .discs
                .iter_mut()
                .find(|d| normalize_disc_id(&d.disc_id) == norm_disc || d.path == disc_entry.path)
            {
                *slot = disc_entry;
            } else {
                existing.discs.push(disc_entry);
            }
            existing.discs.sort_by(|a, b| {
                a.disc_number
                    .cmp(&b.disc_number)
                    .then(a.disc_id.cmp(&b.disc_id))
            });
            existing.disc_total = existing
                .disc_total
                .max(meta.disc_total)
                .max(existing.discs.len().min(16) as u8);

            // Prefer Disc 1's title / metadata when pairing Disc 1 onto a Disc-2-first card
            if meta.disc_number == 1 && !best_title.is_empty() {
                existing.title = best_title;
            }
            if existing.generation == EngineGeneration::Unknown
                && meta.generation != EngineGeneration::Unknown
            {
                existing.generation = meta.generation;
            }
            if existing.audio_middleware == AudioMiddleware::Unknown
                && meta.audio_middleware != AudioMiddleware::Unknown
            {
                existing.audio_middleware = meta.audio_middleware;
            }
            if existing.portrait_backend == PortraitBackend::Unknown
                && meta.portrait_backend != PortraitBackend::Unknown
            {
                existing.portrait_backend = meta.portrait_backend;
            }
            if icon0_path.is_some()
                && (existing.icon0_cache_path.is_none() || meta.disc_number == 1)
            {
                existing.icon0_cache_path = icon0_path;
            }
            if pic1_path.is_some() && (existing.pic1_cache_path.is_none() || meta.disc_number == 1)
            {
                existing.pic1_cache_path = pic1_path;
            }
            return Ok((existing.clone(), extracted_any));
        }

        let entry = GameLibraryEntry {
            logical_series_id: canonical_series,
            title: best_title,
            generation: meta.generation,
            audio_middleware: meta.audio_middleware,
            portrait_backend: meta.portrait_backend,
            disc_total: meta.disc_total.max(1),
            discs: vec![disc_entry],
            icon0_cache_path: icon0_path,
            pic1_cache_path: pic1_path,
            override_dirs: Vec::new(),
            language_patches: Vec::new(),
            custom_font_path: None,
            last_played_unix: None,
            added_at_unix: now_unix(),
        };
        self.games.push(entry.clone());
        Ok((entry, extracted_any))
    }

    /// Recursively scans `root_dir` (up to depth 3) for `.iso` files and extracted UMD directories,
    /// extracting `PARAM.SFO` titles + `ICON0.PNG` / `PIC1.PNG` cover art and automatically pairing
    /// multi-disc releases under one logical library card via `logical_series_id`.
    pub fn scan_directory(
        &mut self,
        root_dir: impl AsRef<Path>,
        cover_cache_dir: Option<&Path>,
    ) -> LibraryScanReport {
        let root = root_dir.as_ref();
        let mut report = LibraryScanReport::default();
        if !root.exists() {
            report
                .errors
                .push(format!("scan directory does not exist: {}", root.display()));
            return report;
        }

        if root.is_dir() && !self.scan_roots.iter().any(|p| p == root) {
            self.scan_roots.push(root.to_path_buf());
        }

        let mut candidates = Vec::new();
        collect_disc_candidates(root, 0, 3, &mut candidates);
        candidates.sort();
        report.scanned_candidates = candidates.len();

        for cand in candidates {
            match self.add_disc(&cand, cover_cache_dir) {
                Ok((_, extracted_cover)) => {
                    report.added_or_updated_discs += 1;
                    if extracted_cover {
                        report.covers_extracted += 1;
                    }
                }
                Err(err) => {
                    report.errors.push(format!("{}: {err}", cand.display()));
                }
            }
        }
        self.sort_by_recent_then_title();
        report.paired_games_count = self.games.len();
        report
    }

    /// Adds a persistent loose-file mod / translation override directory to a game card.
    pub fn add_override_dir(&mut self, series_id: &str, dir: PathBuf) -> Result<()> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;
        if !game.override_dirs.iter().any(|p| p == &dir) {
            game.override_dirs.push(dir);
        }
        Ok(())
    }

    /// Removes a mod / translation override directory from a game card by index.
    pub fn remove_override_dir(&mut self, series_id: &str, index: usize) -> Result<()> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;
        if index < game.override_dirs.len() {
            game.override_dirs.remove(index);
        }
        Ok(())
    }

    /// Registers (or updates) a managed community language patch on `series_id`.
    ///
    /// When the installed patch is enabled, any competing language patch targeting overlapping
    /// discs is automatically toggled off so switching patches stays effortless while keeping
    /// complementary Disc 1 + Disc 2 patches active together.
    pub fn upsert_language_patch(
        &mut self,
        series_id: &str,
        patch: InstalledLanguagePatch,
    ) -> Result<()> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;

        if patch.enabled {
            disable_overlapping_patches(
                &mut game.language_patches,
                &patch.id,
                &patch.target_disc_ids,
            );
        }

        if let Some(existing) = game.language_patches.iter_mut().find(|p| p.id == patch.id) {
            *existing = patch;
        } else {
            game.language_patches.push(patch);
        }
        Ok(())
    }

    /// Enables or disables a managed community language patch (instant Original ↔ Translated toggle).
    pub fn set_language_patch_enabled(
        &mut self,
        series_id: &str,
        patch_id: &str,
        enabled: bool,
    ) -> Result<()> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;
        let target_discs = game
            .language_patches
            .iter()
            .find(|p| p.id == patch_id)
            .map(|p| p.target_disc_ids.clone())
            .ok_or_else(|| EngineError::Runtime(format!("language patch {patch_id} not found")))?;

        if enabled {
            disable_overlapping_patches(&mut game.language_patches, patch_id, &target_discs);
        }
        if let Some(slot) = game.language_patches.iter_mut().find(|p| p.id == patch_id) {
            slot.enabled = enabled;
        }
        Ok(())
    }

    /// Removes a managed community language patch from `series_id`, optionally deleting its
    /// managed overlay & credits folder on disk (never touches the user's clean ISO).
    pub fn remove_language_patch(
        &mut self,
        series_id: &str,
        patch_id: &str,
        delete_files: bool,
    ) -> Result<bool> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;
        let Some(pos) = game.language_patches.iter().position(|p| p.id == patch_id) else {
            return Ok(false);
        };
        let removed = game.language_patches.remove(pos);
        if delete_files {
            remove_installed_patch_files(&removed)?;
        }
        Ok(true)
    }

    /// Sets or clears a per-game custom `.ttf` / `.otf` / `.ttc` font path.
    pub fn set_custom_font(&mut self, series_id: &str, font: Option<PathBuf>) -> Result<()> {
        let game = self
            .find_game_mut(series_id)
            .ok_or_else(|| EngineError::Runtime(format!("game {series_id} not in library")))?;
        game.custom_font_path = font;
        Ok(())
    }

    /// Updates `last_played_unix` for a game card to the current timestamp and re-sorts.
    pub fn mark_played(&mut self, series_id: &str) {
        if let Some(game) = self.find_game_mut(series_id) {
            game.last_played_unix = Some(now_unix());
        }
        self.sort_by_recent_then_title();
    }

    /// Removes a logical game card from the library.
    pub fn remove_game(&mut self, series_id: &str) -> bool {
        let norm = normalize_disc_id(series_id);
        let before = self.games.len();
        self.games
            .retain(|g| normalize_disc_id(&g.logical_series_id) != norm);
        self.games.len() != before
    }

    /// Sorts library cards by most recently played first, then alphabetically by title.
    pub fn sort_by_recent_then_title(&mut self) {
        self.games.sort_by(|a, b| {
            b.last_played_unix
                .cmp(&a.last_played_unix)
                .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
                .then_with(|| a.logical_series_id.cmp(&b.logical_series_id))
        });
    }
}

fn disable_overlapping_patches(
    patches: &mut [InstalledLanguagePatch],
    keep_id: &str,
    new_discs: &[String],
) {
    for other in patches.iter_mut() {
        if other.id == keep_id || !other.enabled {
            continue;
        }
        let overlaps = new_discs.is_empty()
            || other.target_disc_ids.is_empty()
            || new_discs.iter().any(|nd| {
                let n1 = normalize_disc_id(nd);
                other
                    .target_disc_ids
                    .iter()
                    .any(|od| normalize_disc_id(od) == n1)
            });
        if overlaps {
            other.enabled = false;
        }
    }
}

fn resolve_library_series_id(meta: &DiscMetadata) -> String {
    if let Some(first_partner) = meta.partner_disc_ids.first() {
        if !first_partner.is_empty() {
            return canonical_series_save_id(first_partner);
        }
    }
    canonical_series_save_id(&meta.logical_series_id)
}

fn choose_display_title(series_id: &str, meta: &DiscMetadata, disc_path: &Path) -> String {
    if let Some(ref sfo_title) = meta.title {
        let trimmed = sfo_title.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    if let Some(known) = lookup_known_game(&meta.disc_id).or_else(|| lookup_known_game(series_id)) {
        return known.title.to_string();
    }
    disc_path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| series_id.to_string())
}

fn cache_cover_art_files(
    series_id: &str,
    meta: &DiscMetadata,
    cover_cache_dir: Option<&Path>,
) -> Result<(Option<PathBuf>, Option<PathBuf>, bool)> {
    let Some(cache_dir) = cover_cache_dir else {
        return Ok((None, None, false));
    };
    let safe_id: String = series_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let mut icon0_path = None;
    let mut pic1_path = None;
    let mut extracted_any = false;

    if let Some(ref png_bytes) = meta.cover_art.icon0_png {
        std::fs::create_dir_all(cache_dir)?;
        let out = cache_dir.join(format!("{safe_id}_icon0.png"));
        std::fs::write(&out, png_bytes)?;
        icon0_path = Some(out);
        extracted_any = true;
    }
    if let Some(ref png_bytes) = meta.cover_art.pic1_png {
        std::fs::create_dir_all(cache_dir)?;
        let out = cache_dir.join(format!("{safe_id}_pic1.png"));
        std::fs::write(&out, png_bytes)?;
        pic1_path = Some(out);
        extracted_any = true;
    }

    Ok((icon0_path, pic1_path, extracted_any))
}

fn collect_disc_candidates(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    if dir.is_file() {
        if is_iso_file(dir) {
            out.push(dir.to_path_buf());
        }
        return;
    }
    if !dir.is_dir() {
        return;
    }
    if is_extracted_umd_dir(dir) {
        out.push(dir.to_path_buf());
        return;
    }
    if depth >= max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.')
            || name_str.eq_ignore_ascii_case("PSP_GAME")
            || name_str.eq_ignore_ascii_case("PS3_GAME")
            || name_str.eq_ignore_ascii_case("PS3_UPDATE")
        {
            continue;
        }
        if path.is_file() {
            if is_iso_file(&path) {
                out.push(path);
            }
        } else if path.is_dir() {
            collect_disc_candidates(&path, depth + 1, max_depth, out);
        }
    }
}

fn is_iso_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("iso"))
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_gfx::{decode_png_rgba, encode_png_rgba};
    use ogw_vfs::build_synthetic_gpda;

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_sfo(disc_id: &str, title: &str, disc_num: u32, disc_total: u32) -> Vec<u8> {
        let mut keys = Vec::new();
        let mut data = Vec::new();
        let mut index = Vec::new();

        fn add_str(
            keys: &mut Vec<u8>,
            data: &mut Vec<u8>,
            index: &mut Vec<(u16, u16, u32, u32, u32)>,
            k: &str,
            v: &str,
        ) {
            let ko = keys.len() as u16;
            keys.extend_from_slice(k.as_bytes());
            keys.push(0);
            let doff = data.len() as u32;
            let raw = v.as_bytes();
            let dlen = (raw.len() + 1) as u32;
            let dmax = dlen.div_ceil(4) * 4;
            data.extend_from_slice(raw);
            data.resize(data.len() + (dmax as usize - raw.len()), 0);
            index.push((ko, 0x0204u16, dlen, dmax, doff));
        }

        fn add_u32(
            keys: &mut Vec<u8>,
            data: &mut Vec<u8>,
            index: &mut Vec<(u16, u16, u32, u32, u32)>,
            k: &str,
            v: u32,
        ) {
            let ko = keys.len() as u16;
            keys.extend_from_slice(k.as_bytes());
            keys.push(0);
            let doff = data.len() as u32;
            data.extend_from_slice(&v.to_le_bytes());
            index.push((ko, 0x0404u16, 4, 4, doff));
        }

        add_str(&mut keys, &mut data, &mut index, "DISC_ID", disc_id);
        add_u32(&mut keys, &mut data, &mut index, "DISC_NUMBER", disc_num);
        add_u32(&mut keys, &mut data, &mut index, "DISC_TOTAL", disc_total);
        add_str(&mut keys, &mut data, &mut index, "TITLE", title);
        while keys.len() % 4 != 0 {
            keys.push(0);
        }

        let k_start = 20u32 + index.len() as u32 * 16;
        let d_start = k_start + keys.len() as u32;
        let mut out = Vec::new();
        out.extend_from_slice(b"\x00PSF");
        out.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        out.extend_from_slice(&k_start.to_le_bytes());
        out.extend_from_slice(&d_start.to_le_bytes());
        out.extend_from_slice(&(index.len() as u32).to_le_bytes());
        for (ko, fmt, dlen, dmax, doff) in index {
            out.extend_from_slice(&ko.to_le_bytes());
            out.extend_from_slice(&fmt.to_le_bytes());
            out.extend_from_slice(&dlen.to_le_bytes());
            out.extend_from_slice(&dmax.to_le_bytes());
            out.extend_from_slice(&doff.to_le_bytes());
        }
        out.extend_from_slice(&keys);
        out.extend_from_slice(&data);
        out
    }

    fn build_synthetic_umd_disc(
        root: &Path,
        disc_id: &str,
        title: &str,
        disc_num: u8,
        disc_total: u8,
        multi_disc_envpsp: bool,
        icon_rgb: [u8; 3],
    ) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            format!("{disc_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        let no_dash = disc_id.replace('-', "");
        std::fs::write(
            root.join("PSP_GAME/PARAM.SFO"),
            build_sfo(&no_dash, title, u32::from(disc_num), u32::from(disc_total)),
        )
        .unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        if multi_disc_envpsp {
            let flags = if disc_num == 1 { [1u8, 0] } else { [0, 1] };
            let mut env = Vec::new();
            env.extend_from_slice(&1u16.to_le_bytes());
            env.extend_from_slice(&flags);
            for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
                env.extend_from_slice(&utf16_prefixed(s));
            }
            env.extend_from_slice(&5u32.to_le_bytes());
            for s in ["NPJH50568", "NPJH50569", &no_dash, title, "Save", "Detail"] {
                env.extend_from_slice(&utf16_prefixed(s));
            }
            env.extend_from_slice(&7u32.to_le_bytes());
            std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();
        }

        let sm = "res.dat 0 4096 0 0 0 \r\n";
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let first_dat = build_synthetic_gpda(&[("seekmap", &sm_gpda)]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        let mut icon_rgba = vec![0u8; 8 * 4 * 4];
        for px in icon_rgba.as_chunks_mut::<4>().0 {
            px[0] = icon_rgb[0];
            px[1] = icon_rgb[1];
            px[2] = icon_rgb[2];
            px[3] = 255;
        }
        let icon_png = encode_png_rgba(8, 4, &icon_rgba).unwrap();
        let pic1_png = encode_png_rgba(16, 9, &vec![200u8; 16 * 9 * 4]).unwrap();
        std::fs::write(root.join("PSP_GAME/ICON0.PNG"), &icon_png).unwrap();
        std::fs::write(root.join("PSP_GAME/PIC1.PNG"), &pic1_png).unwrap();
    }

    #[test]
    fn scans_library_extracts_covers_auto_pairs_multidisc_and_persists_json() {
        let base = std::env::temp_dir().join(format!(
            "ogw_library_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let scan_dir = base.join("roms_extracted");
        let cover_dir = base.join("covers");
        let lib_json = base.join("library.json");

        // Build Oreimo Tsuzuku Disc 2 + Disc 1 (deliberately Disc 2 alphabetically first!)
        // plus single-disc Toradora! Portable!
        build_synthetic_umd_disc(
            &scan_dir.join("01_oreimo2_disc2"),
            "NPJH-50569",
            "Oreimo Tsuzuku (Disc 2)",
            2,
            2,
            true,
            [255, 80, 120],
        );
        build_synthetic_umd_disc(
            &scan_dir.join("02_oreimo2_disc1"),
            "NPJH-50568",
            "Oreimo Tsuzuku",
            1,
            2,
            true,
            [80, 180, 255],
        );
        build_synthetic_umd_disc(
            &scan_dir.join("03_toradora"),
            "ULJS-00186",
            "Toradora! Portable!",
            1,
            1,
            false,
            [255, 170, 40],
        );

        let mut lib = GameLibrary::default();
        let report = lib.scan_directory(&scan_dir, Some(&cover_dir));
        assert_eq!(report.scanned_candidates, 3);
        assert_eq!(report.added_or_updated_discs, 3);
        assert_eq!(report.paired_games_count, 2);
        assert!(report.errors.is_empty(), "errors: {:?}", report.errors);

        // Verify Oreimo Tsuzuku Disc 1 + Disc 2 auto-paired under logical_series_id NPJH-50568
        let oreimo2 = lib.find_game("NPJH-50568").unwrap();
        assert!(oreimo2.is_multi_disc());
        assert_eq!(oreimo2.discs.len(), 2);
        assert_eq!(oreimo2.discs[0].disc_id, "NPJH-50568");
        assert_eq!(oreimo2.discs[0].disc_number, 1);
        assert_eq!(oreimo2.discs[1].disc_id, "NPJH-50569");
        assert_eq!(oreimo2.discs[1].disc_number, 2);
        assert_eq!(oreimo2.title, "Oreimo Tsuzuku");

        // Verify ICON0.PNG and PIC1.PNG were extracted and decode cleanly
        let icon_path = oreimo2.icon0_cache_path.as_ref().unwrap();
        let pic1_path = oreimo2.pic1_cache_path.as_ref().unwrap();
        assert!(icon_path.is_file());
        assert!(pic1_path.is_file());
        let icon_img = decode_png_rgba(&std::fs::read(icon_path).unwrap()).unwrap();
        assert_eq!((icon_img.width, icon_img.height), (8, 4));
        assert_eq!(&icon_img.rgba[0..4], &[80, 180, 255, 255]); // Disc 1 cover art won

        // Verify per-game overrides, custom font, and last_played persistence
        let mod_dir = base.join("my_translation");
        let font_file = base.join("NotoSans.otf");
        lib.add_override_dir("NPJH-50568", mod_dir.clone()).unwrap();
        lib.set_custom_font("NPJH-50568", Some(font_file.clone()))
            .unwrap();
        lib.mark_played("ULJS-00186");
        lib.save(&lib_json).unwrap();

        let reloaded = GameLibrary::load(&lib_json).unwrap();
        assert_eq!(reloaded, lib);
        // Most recently played (Toradora) sorts first
        assert_eq!(reloaded.games[0].logical_series_id, "ULJS-00186");
        assert!(reloaded.games[0].last_played_unix.is_some());
        let r_o2 = reloaded.find_game("NPJH50568").unwrap();
        assert_eq!(r_o2.override_dirs, vec![mod_dir]);
        assert_eq!(r_o2.custom_font_path.as_ref(), Some(&font_file));

        let _ = std::fs::remove_dir_all(&base);
    }
}
