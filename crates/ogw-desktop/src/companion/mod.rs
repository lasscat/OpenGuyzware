//! Unified companion emulator architecture supporting PPSSPP (PSP), RPCS3 (PS3 / Gen 3.0),
//! and Vita3K (PS Vita) for side-by-side verification, co-advance sync, bug-flag comparisons,
//! and paired scene teleports.

pub mod ppsspp;
pub mod rpcs3;
pub mod transport;
pub mod vita3k;

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText};
use ogw_engine::PlayerAction;
use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};

pub use ppsspp::sync_dialogue_snapshot;
pub use ppsspp::{should_auto_complete_dialogue, SyncDialogueSnapshot};

use self::ppsspp::{PpssppButton, PpssppClient, PpssppConnectionState, PpssppEvent};
use self::rpcs3::{
    detect_rpcs3_binary, detect_rpcs3_data_dir, normalize_ps3_title_id,
    resolve_rpcs3_launch_target, Rpcs3Client, Rpcs3KeyMap, Rpcs3SessionConfig,
};
use self::transport::{normalize_title_id, sanitize_component, CompanionKey};
use self::vita3k::{
    detect_vita3k_binary, detect_vita3k_paths, normalize_vita_title_id, Vita3kClient, Vita3kKeyMap,
    Vita3kSessionConfig,
};

const COMPANION_BOOKMARKS_ROOT_DIR: &str = "diagnostics/companion-bookmarks";
const LEGACY_PPSSPP_BOOKMARKS_ROOT_DIR: &str = "diagnostics/ppsspp-bookmarks";
const DEFAULT_PPSSPP_PORT: u16 = 10256;
const AUTO_REFRESH_DELAY: Duration = Duration::from_millis(220);
const DEFAULT_AUTO_COMPLETE_DELAY_MS: u32 = 90;
const MIN_AUTO_COMPLETE_DELAY_MS: u32 = 40;
const MAX_AUTO_COMPLETE_DELAY_MS: u32 = 500;
const MIN_BUTTON_RELEASE_GAP_MS: u64 = 50;
const FRAME_MS: u64 = 17;

// ---------------------------------------------------------------------------
// Core Backend-Agnostic Types
// ---------------------------------------------------------------------------

/// Supported external companion emulator backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum CompanionBackendKind {
    #[default]
    Ppsspp,
    Rpcs3,
    Vita3k,
}

impl CompanionBackendKind {
    pub const ALL: [Self; 3] = [Self::Ppsspp, Self::Rpcs3, Self::Vita3k];

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Ppsspp => "PPSSPP",
            Self::Rpcs3 => "RPCS3",
            Self::Vita3k => "Vita3K",
        }
    }

    #[allow(dead_code)]
    pub const fn header_label(self) -> &'static str {
        match self {
            Self::Ppsspp => "PPSSPP",
            Self::Rpcs3 => "RPCS3",
            Self::Vita3k => "VITA3K",
        }
    }

    #[allow(dead_code)]
    pub const fn platform_label(self) -> &'static str {
        match self {
            Self::Ppsspp => "PSP",
            Self::Rpcs3 => "PS3",
            Self::Vita3k => "Vita",
        }
    }

    pub const fn selector_label(self) -> &'static str {
        match self {
            Self::Ppsspp => "PPSSPP (PSP)",
            Self::Rpcs3 => "RPCS3 (PS3)",
            Self::Vita3k => "Vita3K (Vita)",
        }
    }

    #[allow(dead_code)]
    pub const fn slug(self) -> &'static str {
        match self {
            Self::Ppsspp => "ppsspp",
            Self::Rpcs3 => "rpcs3",
            Self::Vita3k => "vita3k",
        }
    }

    #[allow(dead_code)]
    pub const fn supports_native_savestate(self) -> bool {
        matches!(self, Self::Ppsspp | Self::Rpcs3)
    }

    #[allow(dead_code)]
    pub const fn supports_slot_controls(self) -> bool {
        matches!(self, Self::Ppsspp)
    }
}

/// Platform-neutral PlayStation controller buttons shared across all companion backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CompanionButton {
    Circle,
    Cross,
    Triangle,
    Square,
    Up,
    Down,
    Left,
    Right,
    Start,
    Select,
    LTrigger,
    RTrigger,
}

impl CompanionButton {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Circle => "○",
            Self::Cross => "×",
            Self::Triangle => "△",
            Self::Square => "□",
            Self::Up => "↑",
            Self::Down => "↓",
            Self::Left => "←",
            Self::Right => "→",
            Self::Start => "Start",
            Self::Select => "Select",
            Self::LTrigger => "L",
            Self::RTrigger => "R",
        }
    }

    pub const fn to_ppsspp(self) -> PpssppButton {
        match self {
            Self::Circle => PpssppButton::Circle,
            Self::Cross => PpssppButton::Cross,
            Self::Triangle => PpssppButton::Triangle,
            Self::Square => PpssppButton::Square,
            Self::Up => PpssppButton::Up,
            Self::Down => PpssppButton::Down,
            Self::Left => PpssppButton::Left,
            Self::Right => PpssppButton::Right,
            Self::Start => PpssppButton::Start,
            Self::Select => PpssppButton::Select,
            Self::LTrigger => PpssppButton::LTrigger,
            Self::RTrigger => PpssppButton::RTrigger,
        }
    }
}

/// Primary confirm/advance button convention (Japanese VNs default to Circle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CompanionConfirmButton {
    #[default]
    Circle,
    Cross,
}

impl CompanionConfirmButton {
    pub const fn confirm_button(self) -> CompanionButton {
        match self {
            Self::Circle => CompanionButton::Circle,
            Self::Cross => CompanionButton::Cross,
        }
    }

    pub const fn cancel_button(self) -> CompanionButton {
        match self {
            Self::Circle => CompanionButton::Cross,
            Self::Cross => CompanionButton::Circle,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Circle => "○ Circle",
            Self::Cross => "× Cross",
        }
    }
}

/// Captured and decoded companion emulator framebuffer screenshot.
#[derive(Debug, Clone)]
pub struct CompanionFrame {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub captured_at: Instant,
    pub emulator: CompanionBackendKind,
}

/// High-level connection state shared across all companion backends.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum CompanionConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected {
        emulator_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    Error(String),
}

/// Events emitted by any companion backend worker thread.
#[derive(Debug, Clone)]
#[allow(dead_code)]
pub enum CompanionEvent {
    Connected {
        emulator_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    MetadataUpdated {
        emulator_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    Disconnected,
    Error(String),
    Screenshot(CompanionFrame),
    InputAck,
    StateSaved {
        path: Option<PathBuf>,
        slot: Option<u32>,
        message: String,
    },
    StateLoaded {
        path: Option<PathBuf>,
        slot: Option<u32>,
        message: String,
    },
    GameReset,
}

/// Controls which player inputs are mirrored to the active companion emulator.
#[derive(Debug, Clone)]
pub struct CompanionSyncConfig {
    pub sync_enabled: bool,
    pub confirm_button: CompanionConfirmButton,
    pub press_duration_frames: u32,
    pub sync_navigation: bool,
    pub sync_cancel: bool,
    pub sync_backlog: bool,
    pub auto_refresh_frame: bool,
    pub auto_complete_text: bool,
    pub auto_complete_delay_ms: u32,
}

impl Default for CompanionSyncConfig {
    fn default() -> Self {
        Self {
            sync_enabled: false,
            confirm_button: CompanionConfirmButton::Circle,
            press_duration_frames: 4,
            sync_navigation: true,
            sync_cancel: true,
            sync_backlog: false,
            auto_refresh_frame: true,
            auto_complete_text: true,
            auto_complete_delay_ms: DEFAULT_AUTO_COMPLETE_DELAY_MS,
        }
    }
}

/// Maps an OpenGuyzware [`PlayerAction`] to a [`CompanionButton`] according to `cfg`.
pub fn map_player_action_to_companion(
    action: PlayerAction,
    cfg: &CompanionSyncConfig,
) -> Option<CompanionButton> {
    match action {
        PlayerAction::Advance => Some(cfg.confirm_button.confirm_button()),
        PlayerAction::CancelOrHideUi => cfg.sync_cancel.then(|| cfg.confirm_button.cancel_button()),
        PlayerAction::NavigateUp => cfg.sync_navigation.then_some(CompanionButton::Up),
        PlayerAction::NavigateDown => cfg.sync_navigation.then_some(CompanionButton::Down),
        PlayerAction::NavigateLeft => cfg.sync_navigation.then_some(CompanionButton::Left),
        PlayerAction::NavigateRight => cfg.sync_navigation.then_some(CompanionButton::Right),
        PlayerAction::ToggleBacklog => cfg.sync_backlog.then_some(CompanionButton::LTrigger),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Automatic Backend Selection
// ---------------------------------------------------------------------------

fn is_vita_title_id(norm_id: &str) -> bool {
    if norm_id.len() < 4 {
        return false;
    }
    let prefix = &norm_id[..4];
    matches!(
        prefix,
        "PCSA"
            | "PCSB"
            | "PCSC"
            | "PCSD"
            | "PCSE"
            | "PCSF"
            | "PCSG"
            | "PCSH"
            | "PCSI"
            | "VLJM"
            | "VLJS"
            | "VLES"
            | "VLUS"
            | "VCJS"
            | "VCAS"
            | "VCES"
            | "VCUS"
    )
}

fn is_ps3_title_id(norm_id: &str) -> bool {
    if norm_id.len() < 4 {
        return false;
    }
    let prefix = &norm_id[..4];
    matches!(
        prefix,
        "BLJM"
            | "BLJS"
            | "BLUS"
            | "BLES"
            | "BLAS"
            | "BCJS"
            | "BCUS"
            | "BCES"
            | "NPJB"
            | "NPUB"
            | "NPEB"
            | "NPHB"
            | "NPJA"
            | "NPUA"
            | "NPEA"
    )
}

/// Infers the most appropriate companion emulator backend for a loaded title.
pub fn detect_default_backend(
    generation: EngineGeneration,
    is_ps3: bool,
    disc_id: Option<&str>,
    source_path: Option<&Path>,
) -> CompanionBackendKind {
    if is_ps3 || generation == EngineGeneration::Gen3_0 {
        return CompanionBackendKind::Rpcs3;
    }
    if let Some(id) = disc_id {
        let norm = normalize_title_id(id);
        if is_vita_title_id(&norm) {
            return CompanionBackendKind::Vita3k;
        }
        if is_ps3_title_id(&norm) {
            return CompanionBackendKind::Rpcs3;
        }
    }
    if let Some(src) = source_path {
        if src
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("vpk"))
        {
            return CompanionBackendKind::Vita3k;
        }
        if src.is_dir() {
            if src.join("sce_sys").join("param.sfo").is_file()
                || src.join("sce_sys").join("PARAM.SFO").is_file()
            {
                return CompanionBackendKind::Vita3k;
            }
            if src
                .join("PS3_GAME")
                .join("USRDIR")
                .join("EBOOT.BIN")
                .is_file()
                || src.join("PS3_GAME").join("PARAM.SFO").is_file()
            {
                return CompanionBackendKind::Rpcs3;
            }
        }
    }
    CompanionBackendKind::Ppsspp
}

// ---------------------------------------------------------------------------
// Unified Paired Teleport Bookmark Store (with Legacy PPSSPP Compatibility)
// ---------------------------------------------------------------------------

/// A paired OpenGuyzware + companion emulator scene bookmark stored with relative filenames only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanionTeleportBookmark {
    pub id: String,
    pub label: String,
    pub disc_id: String,
    #[serde(default)]
    pub backend: CompanionBackendKind,
    pub script_id: usize,
    pub script_stem: String,
    pub pc: usize,
    #[serde(default, alias = "ppsspp_state_file")]
    pub state_file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub savedata_dir: Option<String>,
    pub engine_save_file: String,
    pub created_at_unix_secs: u64,
}

/// Manages paired teleport bookmarks under `diagnostics/companion-bookmarks/<disc_id>/`
/// while transparently reading legacy `diagnostics/ppsspp-bookmarks/<disc_id>/` entries.
#[derive(Debug, Clone)]
pub struct CompanionTeleportStore {
    base_dir: PathBuf,
    legacy_dir: PathBuf,
    loaded_disc_id: Option<String>,
    bookmarks: Vec<CompanionTeleportBookmark>,
    bookmark_source_dirs: HashMap<String, PathBuf>,
    bookmark_has_companion: HashMap<String, bool>,
    legacy_ids: HashMap<String, bool>,
}

impl Default for CompanionTeleportStore {
    fn default() -> Self {
        Self::new(
            PathBuf::from(COMPANION_BOOKMARKS_ROOT_DIR),
            PathBuf::from(LEGACY_PPSSPP_BOOKMARKS_ROOT_DIR),
        )
    }
}

impl CompanionTeleportStore {
    pub fn new(base_dir: PathBuf, legacy_dir: PathBuf) -> Self {
        Self {
            base_dir,
            legacy_dir,
            loaded_disc_id: None,
            bookmarks: Vec::new(),
            bookmark_source_dirs: HashMap::new(),
            bookmark_has_companion: HashMap::new(),
            legacy_ids: HashMap::new(),
        }
    }

    fn compute_has_companion(source_dir: &Path, bm: &CompanionTeleportBookmark) -> bool {
        let has_state =
            !bm.state_file.trim().is_empty() && source_dir.join(&bm.state_file).is_file();
        let has_savedata = bm
            .savedata_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .is_some_and(|rel| source_dir.join(rel).is_dir());
        has_state || has_savedata
    }

    pub fn has_companion_file(&self, bookmark: &CompanionTeleportBookmark) -> bool {
        self.bookmark_has_companion
            .get(&bookmark.id)
            .copied()
            .unwrap_or(false)
    }

    pub fn refresh_companion_exists_for_path(&mut self, saved_path: Option<&Path>) {
        let Some(target) = saved_path else {
            return;
        };
        let target_canon = std::fs::canonicalize(target).ok();
        let target_name = target.file_name();
        let paths_match = |candidate: &Path| -> bool {
            if candidate == target {
                return true;
            }
            if let Some(ref tc) = target_canon {
                if std::fs::canonicalize(candidate)
                    .ok()
                    .is_some_and(|cc| cc == *tc)
                {
                    return true;
                }
            }
            target_name.is_some() && candidate.file_name() == target_name
        };
        for bm in &self.bookmarks {
            let dir = self.source_dir_for(bm);
            let matches_state =
                !bm.state_file.trim().is_empty() && paths_match(&dir.join(&bm.state_file));
            let matches_savedata = bm
                .savedata_dir
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .is_some_and(|rel| paths_match(&dir.join(rel)));
            if matches_state || matches_savedata {
                let exists = Self::compute_has_companion(&dir, bm);
                self.bookmark_has_companion.insert(bm.id.clone(), exists);
            }
        }
    }

    pub fn disc_dir(&self, disc_id: &str) -> PathBuf {
        self.base_dir.join(sanitize_component(disc_id))
    }

    pub fn legacy_disc_dir(&self, disc_id: &str) -> PathBuf {
        self.legacy_dir.join(sanitize_component(disc_id))
    }

    pub fn bookmarks_path(&self, disc_id: &str) -> PathBuf {
        self.disc_dir(disc_id).join("bookmarks.json")
    }

    fn legacy_bookmarks_path(&self, disc_id: &str) -> PathBuf {
        self.legacy_disc_dir(disc_id).join("bookmarks.json")
    }

    pub fn quick_state_path(&self, disc_id: &str, backend: CompanionBackendKind) -> PathBuf {
        let dir = self.disc_dir(disc_id);
        match backend {
            CompanionBackendKind::Ppsspp => dir.join("quicksave.ppst"),
            CompanionBackendKind::Rpcs3 => dir.join("quicksave.SAVESTAT"),
            CompanionBackendKind::Vita3k => dir.join("quicksave_savedata"),
        }
    }

    /// Resolves an existing quick-save path, checking the legacy PPSSPP directory as fallback.
    pub fn resolve_existing_quick_state_path(
        &self,
        disc_id: &str,
        backend: CompanionBackendKind,
    ) -> Option<PathBuf> {
        let primary = self.quick_state_path(disc_id, backend);
        match backend {
            CompanionBackendKind::Vita3k => primary.is_dir().then_some(primary),
            CompanionBackendKind::Rpcs3 => primary.is_file().then_some(primary),
            CompanionBackendKind::Ppsspp => {
                if primary.is_file() {
                    Some(primary)
                } else {
                    let legacy = self.legacy_disc_dir(disc_id).join("quicksave.ppst");
                    legacy.is_file().then_some(legacy)
                }
            }
        }
    }

    fn source_dir_for(&self, bookmark: &CompanionTeleportBookmark) -> PathBuf {
        self.bookmark_source_dirs
            .get(&bookmark.id)
            .cloned()
            .unwrap_or_else(|| self.disc_dir(&bookmark.disc_id))
    }

    pub fn resolve_state_path(&self, bookmark: &CompanionTeleportBookmark) -> Option<PathBuf> {
        if bookmark.state_file.trim().is_empty() {
            return None;
        }
        Some(self.source_dir_for(bookmark).join(&bookmark.state_file))
    }

    pub fn resolve_savedata_path(&self, bookmark: &CompanionTeleportBookmark) -> Option<PathBuf> {
        bookmark
            .savedata_dir
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .map(|rel| self.source_dir_for(bookmark).join(rel))
    }

    pub fn resolve_engine_save_path(&self, bookmark: &CompanionTeleportBookmark) -> PathBuf {
        self.source_dir_for(bookmark)
            .join(&bookmark.engine_save_file)
    }

    pub fn loaded_disc_id(&self) -> Option<&str> {
        self.loaded_disc_id.as_deref()
    }

    pub fn bookmarks(&self) -> &[CompanionTeleportBookmark] {
        &self.bookmarks
    }

    pub fn load_for_disc(&mut self, disc_id: &str) {
        let primary_dir = self.disc_dir(disc_id);
        let legacy_dir = self.legacy_disc_dir(disc_id);
        let primary = fs::read(self.bookmarks_path(disc_id))
            .ok()
            .and_then(|b| serde_json::from_slice::<Vec<CompanionTeleportBookmark>>(&b).ok())
            .unwrap_or_default();
        let legacy = if legacy_dir != primary_dir {
            fs::read(self.legacy_bookmarks_path(disc_id))
                .ok()
                .and_then(|b| serde_json::from_slice::<Vec<CompanionTeleportBookmark>>(&b).ok())
                .unwrap_or_default()
        } else {
            Vec::new()
        };

        let mut merged = Vec::new();
        let mut source_dirs = HashMap::new();
        let mut has_companion = HashMap::new();
        let mut legacy_ids = HashMap::new();
        for bm in primary {
            has_companion.insert(
                bm.id.clone(),
                Self::compute_has_companion(&primary_dir, &bm),
            );
            source_dirs.insert(bm.id.clone(), primary_dir.clone());
            merged.push(bm);
        }
        for bm in legacy {
            let duplicate = merged.iter().any(|existing| {
                existing.id == bm.id
                    || (existing.backend == bm.backend
                        && existing.script_stem.eq_ignore_ascii_case(&bm.script_stem))
            });
            if !duplicate {
                has_companion.insert(bm.id.clone(), Self::compute_has_companion(&legacy_dir, &bm));
                source_dirs.insert(bm.id.clone(), legacy_dir.clone());
                legacy_ids.insert(bm.id.clone(), true);
                merged.push(bm);
            }
        }

        self.bookmarks = merged;
        self.bookmark_source_dirs = source_dirs;
        self.bookmark_has_companion = has_companion;
        self.legacy_ids = legacy_ids;
        self.loaded_disc_id = Some(disc_id.to_string());
    }

    fn ensure_loaded(&mut self, disc_id: &str) {
        if self.loaded_disc_id.as_deref() != Some(disc_id) {
            self.load_for_disc(disc_id);
        }
    }

    pub fn find_for_script(
        &self,
        disc_id: &str,
        script_stem: &str,
    ) -> Option<&CompanionTeleportBookmark> {
        self.bookmarks
            .iter()
            .find(|b| b.disc_id == disc_id && b.script_stem.eq_ignore_ascii_case(script_stem))
    }

    pub fn save_bookmark(
        &mut self,
        disc_id: &str,
        backend: CompanionBackendKind,
        script_id: usize,
        script_stem: &str,
        pc: usize,
        engine_snapshot_json: &[u8],
    ) -> Result<(CompanionTeleportBookmark, PathBuf, PathBuf), String> {
        self.ensure_loaded(disc_id);
        let dir = self.disc_dir(disc_id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create bookmark dir {}: {e}", dir.display()))?;

        let safe_stem = sanitize_component(script_stem);
        let (state_file, savedata_dir, companion_target_path) = match backend {
            CompanionBackendKind::Ppsspp => {
                let f = format!("{safe_stem}.ppst");
                let p = dir.join(&f);
                (f, None, p)
            }
            CompanionBackendKind::Rpcs3 => {
                let f = format!("{safe_stem}.SAVESTAT");
                let p = dir.join(&f);
                (f, None, p)
            }
            CompanionBackendKind::Vita3k => {
                let d = format!("{safe_stem}_savedata");
                let p = dir.join(&d);
                (String::new(), Some(d), p)
            }
        };
        let engine_save_file = format!("{safe_stem}.ogw.json");
        let engine_save_path = dir.join(&engine_save_file);

        fs::write(&engine_save_path, engine_snapshot_json)
            .map_err(|e| format!("failed to write engine bookmark snapshot: {e}"))?;

        let created_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let bookmark = CompanionTeleportBookmark {
            id: format!("{safe_stem}_pc{pc}"),
            label: format!("{script_stem} @ PC {pc}"),
            disc_id: disc_id.to_string(),
            backend,
            script_id,
            script_stem: script_stem.to_string(),
            pc,
            state_file,
            savedata_dir,
            engine_save_file,
            created_at_unix_secs,
        };

        let mut removed_ids = Vec::new();
        self.bookmarks.retain(|b| {
            let remove = b.script_stem.eq_ignore_ascii_case(script_stem) || b.id == bookmark.id;
            if remove {
                removed_ids.push(b.id.clone());
            }
            !remove
        });
        for id in removed_ids {
            self.bookmark_source_dirs.remove(&id);
            self.bookmark_has_companion.remove(&id);
            self.legacy_ids.remove(&id);
        }
        let exists = Self::compute_has_companion(&dir, &bookmark);
        self.bookmark_has_companion
            .insert(bookmark.id.clone(), exists);
        self.bookmark_source_dirs
            .insert(bookmark.id.clone(), dir.clone());
        self.bookmarks.push(bookmark.clone());
        self.persist_primary(disc_id)?;
        Ok((bookmark, engine_save_path, companion_target_path))
    }

    pub fn delete_bookmark(&mut self, disc_id: &str, id: &str) {
        self.ensure_loaded(disc_id);
        let mut removed = Vec::new();
        let mut touched_legacy = false;
        self.bookmarks.retain(|b| {
            if b.disc_id == disc_id && b.id == id {
                removed.push(b.clone());
                false
            } else {
                true
            }
        });
        for bm in removed {
            if let Some(state_path) = self.resolve_state_path(&bm) {
                let _ = fs::remove_file(state_path);
            }
            if let Some(save_dir) = self.resolve_savedata_path(&bm) {
                let _ = fs::remove_dir_all(save_dir);
            }
            let _ = fs::remove_file(self.resolve_engine_save_path(&bm));
            if self.legacy_ids.remove(&bm.id).unwrap_or(false) {
                touched_legacy = true;
            }
            self.bookmark_source_dirs.remove(&bm.id);
            self.bookmark_has_companion.remove(&bm.id);
        }
        let _ = self.persist_primary(disc_id);
        if touched_legacy {
            let _ = self.persist_legacy(disc_id);
        }
    }

    fn persist_primary(&self, disc_id: &str) -> Result<(), String> {
        let dir = self.disc_dir(disc_id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create bookmark dir {}: {e}", dir.display()))?;
        let primary: Vec<&CompanionTeleportBookmark> = self
            .bookmarks
            .iter()
            .filter(|b| {
                b.disc_id == disc_id && !self.legacy_ids.get(&b.id).copied().unwrap_or(false)
            })
            .collect();
        let json = serde_json::to_vec_pretty(&primary)
            .map_err(|e| format!("failed to serialize bookmarks.json: {e}"))?;
        fs::write(self.bookmarks_path(disc_id), json)
            .map_err(|e| format!("failed to write bookmarks.json: {e}"))
    }

    fn persist_legacy(&self, disc_id: &str) -> Result<(), String> {
        let legacy: Vec<&CompanionTeleportBookmark> = self
            .bookmarks
            .iter()
            .filter(|b| {
                b.disc_id == disc_id && self.legacy_ids.get(&b.id).copied().unwrap_or(false)
            })
            .collect();
        let path = self.legacy_bookmarks_path(disc_id);
        if legacy.is_empty() {
            let _ = fs::remove_file(path);
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&legacy)
            .map_err(|e| format!("failed to serialize legacy bookmarks.json: {e}"))?;
        fs::write(path, json).map_err(|e| format!("failed to write legacy bookmarks.json: {e}"))
    }
}

// ---------------------------------------------------------------------------
// Shared Co-Advance Text-Sync State Machine
// ---------------------------------------------------------------------------

fn press_hold_duration_ms(press_duration_frames: u32) -> u64 {
    u64::from(press_duration_frames.clamp(1, 20)) * FRAME_MS
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingAutoComplete {
    dialogue_key: (usize, usize),
    button: CompanionButton,
    due_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueuedButtonPress {
    button: CompanionButton,
    due_at: Instant,
}

/// Actions emitted by controls in the unified companion side-by-side sync window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum CompanionUiAction {
    StepBoth,
    NudgeEngineAdvance,
    OpenFlagBugWithComparison,
    OpenReports,
    PinPairedTeleport,
    LoadPairedTeleport {
        bookmark: CompanionTeleportBookmark,
        engine_save_path: PathBuf,
        state_path: Option<PathBuf>,
        savedata_dir: Option<PathBuf>,
    },
    SyncQuickSave,
    SyncQuickLoad,
}

/// Persistent desktop UI state for the pluggable companion emulator panel.
#[allow(dead_code)]
pub struct CompanionUiState {
    pub panel_open: bool,
    active_backend: CompanionBackendKind,
    manual_backend_override: bool,
    detected_backend_hint: Option<CompanionBackendKind>,

    // PPSSPP settings
    pub ppsspp_host: String,
    pub ppsspp_port_text: String,
    pub ppsspp_binary_path: String,

    // RPCS3 settings
    pub rpcs3_binary_path: String,
    pub rpcs3_data_dir: String,
    pub rpcs3_config_path: String,
    pub rpcs3_screenshot_key: String,
    pub rpcs3_no_gui: bool,

    // Vita3K settings
    pub vita3k_binary_path: String,
    pub vita3k_config_path: String,
    pub vita3k_use_sdl_frontend: bool,
    pub vita3k_screenshot_key: String,

    // Shared sync & preview state
    pub config: CompanionSyncConfig,
    pub teleport_store: CompanionTeleportStore,
    pub last_frame: Option<CompanionFrame>,
    pub preview_texture: Option<(egui::TextureId, wgpu::Texture, [u32; 2])>,
    pub last_status: String,
    pub pending_auto_refresh_at: Option<Instant>,
    pub pending_flag_capture: bool,
    preview_dirty: bool,

    // Backend clients
    ppsspp_client: PpssppClient,
    rpcs3_client: Rpcs3Client,
    vita3k_client: Vita3kClient,
    ppsspp_child: Option<Child>,

    // Pacing & auto-complete queues
    last_button_sent_at: Option<Instant>,
    queued_presses: VecDeque<QueuedButtonPress>,
    pending_auto_complete: Option<PendingAutoComplete>,
    awaiting_post_wait_dialogue: bool,
    pending_engine_reveal_for: Option<(usize, usize)>,
}

impl Default for CompanionUiState {
    fn default() -> Self {
        Self::new()
    }
}

#[allow(dead_code)]
impl CompanionUiState {
    pub fn new() -> Self {
        let ppsspp_bin = ppsspp::detect_ppsspp_binary();
        let rpcs3_bin = rpcs3::detect_rpcs3_binary();
        let rpcs3_data = detect_rpcs3_data_dir(rpcs3_bin.as_deref());
        let vita3k_bin = vita3k::detect_vita3k_binary();
        let vita3k_paths = detect_vita3k_paths(vita3k_bin.as_deref(), None);
        let vita3k_cfg = if vita3k_paths.config_file.is_file() {
            vita3k_paths.config_file.display().to_string()
        } else {
            String::new()
        };

        Self {
            panel_open: false,
            active_backend: CompanionBackendKind::Ppsspp,
            manual_backend_override: false,
            detected_backend_hint: None,
            ppsspp_host: "127.0.0.1".into(),
            ppsspp_port_text: DEFAULT_PPSSPP_PORT.to_string(),
            ppsspp_binary_path: ppsspp_bin
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            rpcs3_binary_path: rpcs3_bin
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            rpcs3_data_dir: rpcs3_data
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            rpcs3_config_path: String::new(),
            rpcs3_screenshot_key: "F12".into(),
            rpcs3_no_gui: true,
            vita3k_binary_path: vita3k_bin
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            vita3k_config_path: vita3k_cfg,
            vita3k_use_sdl_frontend: true,
            vita3k_screenshot_key: String::new(),
            config: CompanionSyncConfig::default(),
            teleport_store: CompanionTeleportStore::default(),
            last_frame: None,
            preview_texture: None,
            last_status: "Disconnected".into(),
            pending_auto_refresh_at: None,
            pending_flag_capture: false,
            preview_dirty: false,
            ppsspp_client: PpssppClient::new(),
            rpcs3_client: Rpcs3Client::new(),
            vita3k_client: Vita3kClient::new(),
            ppsspp_child: None,
            last_button_sent_at: None,
            queued_presses: VecDeque::new(),
            pending_auto_complete: None,
            awaiting_post_wait_dialogue: false,
            pending_engine_reveal_for: None,
        }
    }

    pub fn active_backend(&self) -> CompanionBackendKind {
        self.active_backend
    }

    pub fn active_backend_label(&self) -> &'static str {
        self.active_backend.display_name()
    }

    pub fn detected_backend_hint(&self) -> Option<CompanionBackendKind> {
        self.detected_backend_hint
    }

    pub fn is_manual_backend_override(&self) -> bool {
        self.manual_backend_override
    }

    pub fn set_backend(&mut self, kind: CompanionBackendKind, manual: bool) {
        if kind != self.active_backend {
            self.disconnect();
            self.active_backend = kind;
            self.last_status = format!("Selected {} backend", kind.display_name());
        }
        self.manual_backend_override = manual;
    }

    pub fn auto_select_backend_for_game(
        &mut self,
        generation: EngineGeneration,
        is_ps3: bool,
        disc_id: Option<&str>,
        source_path: Option<&Path>,
    ) -> CompanionBackendKind {
        let detected = detect_default_backend(generation, is_ps3, disc_id, source_path);
        self.detected_backend_hint = Some(detected);
        if !self.manual_backend_override && detected != self.active_backend {
            self.set_backend(detected, false);
        }
        self.active_backend
    }

    pub fn is_connected(&self) -> bool {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => self.ppsspp_client.is_connected(),
            CompanionBackendKind::Rpcs3 => self.rpcs3_client.is_connected(),
            CompanionBackendKind::Vita3k => self.vita3k_client.is_connected(),
        }
    }

    pub fn is_connecting(&self) -> bool {
        matches!(
            self.connection_state(),
            CompanionConnectionState::Connecting
        )
    }

    pub fn connection_state(&self) -> CompanionConnectionState {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => match self.ppsspp_client.state() {
                PpssppConnectionState::Disconnected => CompanionConnectionState::Disconnected,
                PpssppConnectionState::Connecting => CompanionConnectionState::Connecting,
                PpssppConnectionState::Connected {
                    ppsspp_version,
                    game_id,
                    game_title,
                } => CompanionConnectionState::Connected {
                    emulator_version: ppsspp_version.clone(),
                    game_id: game_id.clone(),
                    game_title: game_title.clone(),
                },
                PpssppConnectionState::Error(msg) => CompanionConnectionState::Error(msg.clone()),
            },
            CompanionBackendKind::Rpcs3 => self.rpcs3_client.state().clone(),
            CompanionBackendKind::Vita3k => self.vita3k_client.state().clone(),
        }
    }

    pub fn latest_frame_png(&self) -> Option<&[u8]> {
        self.last_frame.as_ref().map(|f| f.png_bytes.as_slice())
    }

    pub fn latest_frame_emulator(&self) -> Option<CompanionBackendKind> {
        self.last_frame.as_ref().map(|f| f.emulator)
    }

    pub fn parsed_ppsspp_port(&self) -> u16 {
        self.ppsspp_port_text
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_PPSSPP_PORT)
    }

    pub fn load_bookmarks_for_disc(&mut self, disc_id: &str) {
        self.teleport_store.load_for_disc(disc_id);
    }

    pub fn request_screenshot(&self) {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => self.ppsspp_client.request_screenshot(),
            CompanionBackendKind::Rpcs3 => self.rpcs3_client.request_screenshot(),
            CompanionBackendKind::Vita3k => self.vita3k_client.request_screenshot(),
        }
    }

    pub fn save_state_to_bundle(&self, bundle_dir: &Path, _disc_id: Option<&str>) {
        if !self.is_connected() {
            return;
        }
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                self.ppsspp_client
                    .save_state_to_path(bundle_dir.join("ppsspp_state.ppst"));
            }
            CompanionBackendKind::Rpcs3 => {
                self.rpcs3_client
                    .save_state_to_path(bundle_dir.join("rpcs3_state.SAVESTAT"));
            }
            CompanionBackendKind::Vita3k => {
                self.vita3k_client
                    .backup_savedata_to_dir(bundle_dir.join("vita3k_savedata"));
            }
        }
    }

    pub fn restore_state_from_bundle(
        &mut self,
        bundle_dir: &Path,
        _disc_id: Option<&str>,
        _source_path: Option<&Path>,
    ) -> bool {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                let p = bundle_dir.join("ppsspp_state.ppst");
                if self.ppsspp_client.is_connected() && p.is_file() {
                    self.clear_pending_text_sync();
                    self.ppsspp_client.load_state_from_path(p);
                    self.schedule_post_load_refresh();
                    self.last_status = "Restoring PPSSPP state from report bundle...".into();
                    return true;
                }
            }
            CompanionBackendKind::Rpcs3 => {
                let p = bundle_dir.join("rpcs3_state.SAVESTAT");
                if p.is_file() {
                    self.clear_pending_text_sync();
                    self.rpcs3_client.load_state_from_path(p);
                    self.schedule_post_load_refresh();
                    self.last_status = "Restoring RPCS3 savestate from report bundle...".into();
                    return true;
                }
            }
            CompanionBackendKind::Vita3k => {
                let d = bundle_dir.join("vita3k_savedata");
                if d.is_dir() {
                    self.clear_pending_text_sync();
                    self.vita3k_client.restore_savedata_and_relaunch(d);
                    self.schedule_post_load_refresh();
                    self.last_status = "Restoring Vita3K savedata from report bundle...".into();
                    return true;
                }
            }
        }
        false
    }

    pub fn connect_ppsspp(&mut self, host: String, port: u16) {
        self.set_backend(CompanionBackendKind::Ppsspp, self.manual_backend_override);
        self.ppsspp_host = host.clone();
        self.ppsspp_port_text = port.to_string();
        self.last_status = format!("Connecting to {host}:{port}...");
        self.ppsspp_client.connect(host, port);
    }

    pub fn launch_and_connect(&mut self, source_path: Option<&Path>, disc_id: Option<&str>) {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                let port = self.parsed_ppsspp_port();
                let bin = PathBuf::from(self.ppsspp_binary_path.trim());
                match ppsspp::launch_ppsspp(&bin, source_path, port) {
                    Ok(child) => {
                        self.ppsspp_child = Some(child);
                        self.last_status = format!("Launched PPSSPP, connecting on port {port}...");
                        self.ppsspp_client
                            .connect_with_retry(self.ppsspp_host.clone(), port, 15);
                    }
                    Err(err) => {
                        self.last_status = format!("Launch failed: {err}");
                    }
                }
            }
            CompanionBackendKind::Rpcs3 => {
                let cfg = self.build_rpcs3_session_config(source_path, disc_id);
                self.last_status = "Launching RPCS3...".into();
                self.rpcs3_client.launch_and_attach(cfg);
            }
            CompanionBackendKind::Vita3k => {
                let cfg = self.build_vita3k_session_config(disc_id);
                self.last_status = "Launching Vita3K...".into();
                self.vita3k_client.launch_and_attach(cfg);
            }
        }
    }

    pub fn attach_running(&mut self, source_path: Option<&Path>, disc_id: Option<&str>) {
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                let port = self.parsed_ppsspp_port();
                self.last_status = format!("Connecting to {}:{}...", self.ppsspp_host, port);
                self.ppsspp_client.connect(self.ppsspp_host.clone(), port);
            }
            CompanionBackendKind::Rpcs3 => {
                let cfg = self.build_rpcs3_session_config(source_path, disc_id);
                self.last_status = "Attaching to running RPCS3...".into();
                self.rpcs3_client.attach_running(cfg);
            }
            CompanionBackendKind::Vita3k => {
                let cfg = self.build_vita3k_session_config(disc_id);
                self.last_status = "Attaching to running Vita3K...".into();
                self.vita3k_client.attach_running(cfg);
            }
        }
    }

    pub fn disconnect(&mut self) {
        self.clear_pending_text_sync();
        self.pending_auto_refresh_at = None;
        self.ppsspp_client.disconnect();
        self.rpcs3_client.disconnect();
        self.vita3k_client.disconnect();
        self.last_status = "Disconnected".into();
    }

    fn build_rpcs3_session_config(
        &self,
        source_path: Option<&Path>,
        disc_id: Option<&str>,
    ) -> Rpcs3SessionConfig {
        let bin = Some(self.rpcs3_binary_path.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(detect_rpcs3_binary);
        let data_dir = Some(self.rpcs3_data_dir.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(|| detect_rpcs3_data_dir(bin.as_deref()));
        let config_path = Some(self.rpcs3_config_path.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let key_map = data_dir
            .as_deref()
            .map(Rpcs3KeyMap::load_from_data_dir)
            .unwrap_or_default();
        let target = resolve_rpcs3_launch_target(source_path, disc_id, data_dir.as_deref());
        let screenshot_key =
            CompanionKey::parse_name(&self.rpcs3_screenshot_key).unwrap_or(CompanionKey::F12);
        Rpcs3SessionConfig {
            binary_path: bin,
            data_dir,
            config_path,
            target,
            disc_id: disc_id.map(normalize_ps3_title_id),
            screenshot_key,
            key_map,
            no_gui: self.rpcs3_no_gui,
            ..Default::default()
        }
    }

    fn build_vita3k_session_config(&self, disc_id: Option<&str>) -> Vita3kSessionConfig {
        let bin = Some(self.vita3k_binary_path.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .or_else(detect_vita3k_binary);
        let cfg_override = Some(self.vita3k_config_path.trim())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let paths = detect_vita3k_paths(bin.as_deref(), cfg_override.as_deref());
        let key_map = Vita3kKeyMap::load_from_config(&paths.config_file);
        let screenshot_key = CompanionKey::parse_name(&self.vita3k_screenshot_key);
        Vita3kSessionConfig {
            binary_path: bin,
            paths: Some(paths),
            title_id: disc_id.map(normalize_vita_title_id),
            use_sdl_frontend: self.vita3k_use_sdl_frontend,
            screenshot_key,
            key_map,
            ..Default::default()
        }
    }

    fn schedule_post_load_refresh(&mut self) {
        if self.panel_open && self.config.auto_refresh_frame {
            self.pending_auto_refresh_at = Some(Instant::now() + AUTO_REFRESH_DELAY);
        }
    }

    pub fn save_paired_bookmark(
        &mut self,
        disc_id: &str,
        script_id: usize,
        script_stem: &str,
        pc: usize,
        engine_save_json: &[u8],
    ) -> Result<PathBuf, String> {
        let backend = self.active_backend;
        let (bookmark, _eng_path, target_path) = self.teleport_store.save_bookmark(
            disc_id,
            backend,
            script_id,
            script_stem,
            pc,
            engine_save_json,
        )?;
        if self.is_connected() {
            match backend {
                CompanionBackendKind::Ppsspp => {
                    self.ppsspp_client.save_state_to_path(target_path.clone());
                    self.last_status = format!("Pinned paired teleport '{}'", bookmark.label);
                }
                CompanionBackendKind::Rpcs3 => {
                    self.rpcs3_client.save_state_to_path(target_path.clone());
                    self.last_status = format!("Pinned RPCS3 teleport '{}'", bookmark.label);
                }
                CompanionBackendKind::Vita3k => {
                    self.vita3k_client
                        .backup_savedata_to_dir(target_path.clone());
                    self.last_status =
                        format!("Pinned Vita3K savedata bookmark '{}'", bookmark.label);
                }
            }
        } else {
            self.last_status = format!(
                "Pinned engine bookmark '{}' (connect {} to capture state)",
                bookmark.label,
                backend.display_name()
            );
        }
        Ok(target_path)
    }

    pub fn teleport_for_script(
        &mut self,
        disc_id: &str,
        script_stem: &str,
        source_path: Option<&Path>,
    ) -> bool {
        self.teleport_store.ensure_loaded(disc_id);
        let Some(bookmark) = self
            .teleport_store
            .find_for_script(disc_id, script_stem)
            .cloned()
        else {
            return false;
        };
        self.teleport_to_bookmark(&bookmark, source_path)
    }

    pub fn teleport_to_bookmark(
        &mut self,
        bookmark: &CompanionTeleportBookmark,
        _source_path: Option<&Path>,
    ) -> bool {
        if bookmark.backend != self.active_backend || !self.is_connected() {
            return false;
        }
        match bookmark.backend {
            CompanionBackendKind::Ppsspp => {
                let Some(path) = self.teleport_store.resolve_state_path(bookmark) else {
                    return false;
                };
                if !path.is_file() {
                    return false;
                }
                self.clear_pending_text_sync();
                self.ppsspp_client.load_state_from_path(path);
                self.schedule_post_load_refresh();
                self.last_status = format!("Teleporting PPSSPP to '{}'...", bookmark.label);
                true
            }
            CompanionBackendKind::Rpcs3 => {
                let Some(path) = self.teleport_store.resolve_state_path(bookmark) else {
                    return false;
                };
                if !path.is_file() {
                    return false;
                }
                self.clear_pending_text_sync();
                self.rpcs3_client.load_state_from_path(path);
                self.schedule_post_load_refresh();
                self.last_status = format!("Teleporting RPCS3 to '{}'...", bookmark.label);
                true
            }
            CompanionBackendKind::Vita3k => {
                let Some(dir) = self.teleport_store.resolve_savedata_path(bookmark) else {
                    return false;
                };
                if !dir.is_dir() {
                    return false;
                }
                self.clear_pending_text_sync();
                self.vita3k_client.restore_savedata_and_relaunch(dir);
                self.schedule_post_load_refresh();
                self.last_status = format!(
                    "Restoring Vita3K savedata & relaunching '{}'...",
                    bookmark.label
                );
                true
            }
        }
    }

    pub fn delete_bookmark(&mut self, disc_id: &str, id: &str) {
        self.teleport_store.delete_bookmark(disc_id, id);
    }

    pub fn sync_quick_save(&mut self, disc_id: &str) {
        if !self.config.sync_enabled || !self.is_connected() {
            return;
        }
        let path = self
            .teleport_store
            .quick_state_path(disc_id, self.active_backend);
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                self.ppsspp_client.save_state_to_path(path);
                self.last_status = format!("Saving PPSSPP quick state for {disc_id}...");
            }
            CompanionBackendKind::Rpcs3 => {
                self.rpcs3_client.save_state_to_path(path);
                self.last_status = format!("Saving RPCS3 quick state for {disc_id}...");
            }
            CompanionBackendKind::Vita3k => {
                self.vita3k_client.backup_savedata_to_dir(path);
                self.last_status = format!("Backing up Vita3K quick savedata for {disc_id}...");
            }
        }
    }

    pub fn sync_quick_load(&mut self, disc_id: &str, _source_path: Option<&Path>) {
        if !self.config.sync_enabled || !self.is_connected() {
            return;
        }
        let Some(path) = self
            .teleport_store
            .resolve_existing_quick_state_path(disc_id, self.active_backend)
        else {
            self.last_status = format!(
                "No {} quick state found for {disc_id}",
                self.active_backend.display_name()
            );
            return;
        };
        self.clear_pending_text_sync();
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                self.ppsspp_client.load_state_from_path(path);
                self.schedule_post_load_refresh();
                self.last_status = format!("Loading PPSSPP quick state for {disc_id}...");
            }
            CompanionBackendKind::Rpcs3 => {
                self.rpcs3_client.load_state_from_path(path);
                self.schedule_post_load_refresh();
                self.last_status = format!("Loading RPCS3 quick state for {disc_id}...");
            }
            CompanionBackendKind::Vita3k => {
                self.vita3k_client.restore_savedata_and_relaunch(path);
                self.schedule_post_load_refresh();
                self.last_status =
                    format!("Restoring Vita3K quick savedata & relaunching for {disc_id}...");
            }
        }
    }

    pub fn clear_pending_text_sync(&mut self) {
        self.queued_presses.clear();
        self.pending_auto_complete = None;
        self.awaiting_post_wait_dialogue = false;
        self.pending_engine_reveal_for = None;
    }

    pub fn has_pending_text_sync(&self) -> bool {
        !self.queued_presses.is_empty()
            || self.pending_auto_complete.is_some()
            || self.awaiting_post_wait_dialogue
    }

    pub fn take_pending_engine_reveal(&mut self) -> Option<(usize, usize)> {
        self.pending_engine_reveal_for.take()
    }

    fn auto_complete_wait_duration(&self) -> Duration {
        let hold = press_hold_duration_ms(self.config.press_duration_frames);
        let gap = u64::from(
            self.config
                .auto_complete_delay_ms
                .clamp(MIN_AUTO_COMPLETE_DELAY_MS, MAX_AUTO_COMPLETE_DELAY_MS),
        );
        Duration::from_millis(hold + gap)
    }

    fn min_button_spacing(&self) -> Duration {
        let hold = press_hold_duration_ms(self.config.press_duration_frames);
        Duration::from_millis(hold + MIN_BUTTON_RELEASE_GAP_MS)
    }

    fn next_button_slot_at(&self, now: Instant, min_gap: Duration) -> Instant {
        let latest_anchor = self
            .queued_presses
            .back()
            .map(|q| q.due_at)
            .or(self.last_button_sent_at);
        match latest_anchor {
            Some(t) => now.max(t + min_gap),
            None => now,
        }
    }

    fn send_button_now(&mut self, button: CompanionButton, now: Instant) {
        let frames = self.config.press_duration_frames.clamp(1, 20);
        let hold_ms = press_hold_duration_ms(frames);
        match self.active_backend {
            CompanionBackendKind::Ppsspp => {
                self.ppsspp_client
                    .send_button_press(button.to_ppsspp(), frames);
            }
            CompanionBackendKind::Rpcs3 => {
                self.rpcs3_client.press_button(button, hold_ms);
            }
            CompanionBackendKind::Vita3k => {
                self.vita3k_client.press_button(button, hold_ms);
            }
        }
        self.last_button_sent_at = Some(now);
        if self.panel_open && self.config.auto_refresh_frame {
            let refresh_at = now + AUTO_REFRESH_DELAY;
            self.pending_auto_refresh_at = Some(match self.pending_auto_refresh_at {
                Some(existing) if existing > refresh_at => existing,
                _ => refresh_at,
            });
        }
    }

    fn enqueue_or_send_button_at(&mut self, button: CompanionButton, now: Instant) {
        let spacing = self.min_button_spacing();
        let due = self.next_button_slot_at(now, spacing);
        if due <= now && self.queued_presses.is_empty() {
            self.send_button_now(button, now);
        } else {
            self.queued_presses.push_back(QueuedButtonPress {
                button,
                due_at: due,
            });
        }
    }

    fn schedule_auto_complete_for_at(
        &mut self,
        snap: SyncDialogueSnapshot,
        button: CompanionButton,
        base_time: Instant,
    ) {
        let Some(dialogue_key) = snap.dialogue_key else {
            return;
        };
        let wait = self.auto_complete_wait_duration();
        let due_at = base_time + wait;
        let elapsed_ms = wait.as_millis() as u64;
        if !should_auto_complete_dialogue(snap, elapsed_ms) {
            return;
        }
        self.pending_auto_complete = Some(PendingAutoComplete {
            dialogue_key,
            button,
            due_at,
        });
        if self.panel_open && self.config.auto_refresh_frame {
            let refresh_at = due_at + AUTO_REFRESH_DELAY;
            self.pending_auto_refresh_at = Some(match self.pending_auto_refresh_at {
                Some(existing) if existing > refresh_at => existing,
                _ => refresh_at,
            });
        }
    }

    fn flush_due_presses_at(&mut self, now: Instant) {
        if !self.is_connected() {
            self.clear_pending_text_sync();
            return;
        }
        if let Some(&front) = self.queued_presses.front() {
            if now >= front.due_at {
                self.queued_presses.pop_front();
                self.send_button_now(front.button, now);
                return;
            }
        }
        if self.queued_presses.is_empty() {
            if let Some(pending) = self.pending_auto_complete {
                if now >= pending.due_at {
                    self.pending_auto_complete = None;
                    self.send_button_now(pending.button, now);
                    self.pending_engine_reveal_for = Some(pending.dialogue_key);
                }
            }
        }
    }

    pub fn on_synced_advance(
        &mut self,
        before: SyncDialogueSnapshot,
        after: SyncDialogueSnapshot,
        force_when_sync_disabled: bool,
    ) {
        self.on_synced_advance_at(before, after, force_when_sync_disabled, Instant::now());
    }

    fn on_synced_advance_at(
        &mut self,
        before: SyncDialogueSnapshot,
        after: SyncDialogueSnapshot,
        force_when_sync_disabled: bool,
        now: Instant,
    ) {
        if !self.is_connected() || (!force_when_sync_disabled && !self.config.sync_enabled) {
            self.clear_pending_text_sync();
            return;
        }

        let confirm = self.config.confirm_button.confirm_button();
        let pending_ac = self.pending_auto_complete.take();
        self.pending_engine_reveal_for = None;

        let same_dialogue = before.is_dialogue
            && after.is_dialogue
            && before.dialogue_key.is_some()
            && before.dialogue_key == after.dialogue_key;

        if let Some(pending) = pending_ac {
            let was_for_before = before.dialogue_key == Some(pending.dialogue_key);
            if same_dialogue && was_for_before {
                // Confirm press below finishes scrolling on both sides.
            } else if was_for_before && before.typewriter_complete && !same_dialogue {
                let spacing = self.min_button_spacing();
                let desired = now.max(pending.due_at);
                let due = self.next_button_slot_at(desired, spacing);
                if due <= now && self.queued_presses.is_empty() {
                    self.send_button_now(pending.button, now);
                } else {
                    self.queued_presses.push_back(QueuedButtonPress {
                        button: pending.button,
                        due_at: due,
                    });
                }
            }
        }

        self.enqueue_or_send_button_at(confirm, now);

        if self.config.auto_complete_text {
            let entered_new_dialogue = after.in_game
                && after.is_dialogue
                && after.dialogue_key.is_some()
                && after.dialogue_key != before.dialogue_key;
            if entered_new_dialogue {
                self.awaiting_post_wait_dialogue = false;
                let base_time = self
                    .queued_presses
                    .back()
                    .map(|q| q.due_at)
                    .or(self.last_button_sent_at)
                    .unwrap_or(now);
                self.schedule_auto_complete_for_at(after, confirm, base_time);
            } else {
                self.awaiting_post_wait_dialogue = after.in_game && after.is_wait;
            }
        } else {
            self.awaiting_post_wait_dialogue = false;
        }
    }

    pub fn on_engine_tick(&mut self, prev: SyncDialogueSnapshot, curr: SyncDialogueSnapshot) {
        self.on_engine_tick_at(prev, curr, Instant::now());
    }

    fn on_engine_tick_at(
        &mut self,
        prev: SyncDialogueSnapshot,
        curr: SyncDialogueSnapshot,
        now: Instant,
    ) {
        if !self.is_connected() {
            self.clear_pending_text_sync();
            return;
        }
        if let Some(pending) = self.pending_auto_complete {
            if !curr.in_game || !curr.is_dialogue || curr.dialogue_key != Some(pending.dialogue_key)
            {
                self.pending_auto_complete = None;
                self.pending_engine_reveal_for = None;
            }
        }
        if !self.awaiting_post_wait_dialogue {
            return;
        }
        if curr.in_game && curr.is_wait {
            return;
        }
        self.awaiting_post_wait_dialogue = false;
        if self.config.auto_complete_text
            && curr.in_game
            && curr.is_dialogue
            && curr.dialogue_key.is_some()
            && curr.dialogue_key != prev.dialogue_key
        {
            let confirm = self.config.confirm_button.confirm_button();
            let base_time = self
                .queued_presses
                .back()
                .map(|q| q.due_at)
                .map_or(now, |t| now.max(t));
            self.schedule_auto_complete_for_at(curr, confirm, base_time);
        }
    }

    pub fn mirror_player_action(&mut self, action: PlayerAction) {
        if !self.config.sync_enabled || !self.is_connected() {
            return;
        }
        if let Some(button) = map_player_action_to_companion(action, &self.config) {
            self.pending_auto_complete = None;
            self.awaiting_post_wait_dialogue = false;
            self.pending_engine_reveal_for = None;
            self.enqueue_or_send_button_at(button, Instant::now());
        }
    }

    pub fn mirror_advance(&mut self) {
        if !self.config.sync_enabled || !self.is_connected() {
            return;
        }
        self.mirror_button(self.config.confirm_button.confirm_button());
    }

    pub fn mirror_button(&mut self, btn: CompanionButton) {
        self.clear_pending_text_sync();
        self.send_button_now(btn, Instant::now());
    }

    pub fn poll_and_update(&mut self) {
        if let Some(ref mut child) = self.ppsspp_child {
            if let Ok(Some(_)) = child.try_wait() {
                self.ppsspp_child = None;
            }
        }

        let events: Vec<CompanionEvent> = match self.active_backend {
            CompanionBackendKind::Ppsspp => self
                .ppsspp_client
                .poll()
                .into_iter()
                .map(map_ppsspp_event)
                .collect(),
            CompanionBackendKind::Rpcs3 => self.rpcs3_client.poll_events(),
            CompanionBackendKind::Vita3k => self.vita3k_client.poll_events(),
        };

        let backend_name = self.active_backend.display_name();
        for event in events {
            match event {
                CompanionEvent::Connected { .. } => {
                    self.last_status = format!("Connected to {backend_name}");
                }
                CompanionEvent::MetadataUpdated {
                    emulator_version,
                    game_id,
                    game_title,
                } => {
                    let mut parts = Vec::new();
                    if let Some(v) = emulator_version {
                        parts.push(format!("{backend_name} {v}"));
                    } else {
                        parts.push(format!("Connected ({backend_name})"));
                    }
                    if let Some(id) = game_id {
                        parts.push(id);
                    }
                    if let Some(title) = game_title {
                        parts.push(title);
                    }
                    self.last_status = parts.join(" • ");
                }
                CompanionEvent::Disconnected => {
                    self.last_status = "Disconnected".into();
                    self.pending_auto_refresh_at = None;
                    self.clear_pending_text_sync();
                }
                CompanionEvent::Error(msg) => {
                    self.last_status = format!("Error: {msg}");
                }
                CompanionEvent::Screenshot(frame) => {
                    self.last_status = format!(
                        "Captured {} {}×{} frame",
                        frame.emulator.display_name(),
                        frame.width,
                        frame.height
                    );
                    self.last_frame = Some(frame);
                    self.preview_dirty = true;
                }
                CompanionEvent::InputAck => {}
                CompanionEvent::StateSaved { path, message, .. } => {
                    self.teleport_store
                        .refresh_companion_exists_for_path(path.as_deref());
                    self.last_status = message;
                }
                CompanionEvent::StateLoaded { message, .. } => {
                    self.last_status = message;
                    self.clear_pending_text_sync();
                    self.schedule_post_load_refresh();
                }
                CompanionEvent::GameReset => {
                    self.last_status = format!("{backend_name} game reset");
                    self.clear_pending_text_sync();
                    self.schedule_post_load_refresh();
                }
            }
        }

        let now = Instant::now();
        self.flush_due_presses_at(now);

        if let Some(due) = self.pending_auto_refresh_at {
            if now >= due {
                self.pending_auto_refresh_at = None;
                if self.is_connected() && self.panel_open && self.config.auto_refresh_frame {
                    self.request_screenshot();
                }
            }
        }
    }
}

fn map_ppsspp_event(evt: PpssppEvent) -> CompanionEvent {
    match evt {
        PpssppEvent::Connected {
            ppsspp_version,
            game_id,
            game_title,
        } => CompanionEvent::Connected {
            emulator_version: ppsspp_version,
            game_id,
            game_title,
        },
        PpssppEvent::MetadataUpdated {
            ppsspp_version,
            game_id,
            game_title,
        } => CompanionEvent::MetadataUpdated {
            emulator_version: ppsspp_version,
            game_id,
            game_title,
        },
        PpssppEvent::Disconnected => CompanionEvent::Disconnected,
        PpssppEvent::Error(msg) => CompanionEvent::Error(msg),
        PpssppEvent::Screenshot(frame) => CompanionEvent::Screenshot(CompanionFrame {
            png_bytes: frame.png_bytes,
            width: frame.width,
            height: frame.height,
            rgba: frame.rgba,
            captured_at: frame.captured_at,
            emulator: CompanionBackendKind::Ppsspp,
        }),
        PpssppEvent::InputAck => CompanionEvent::InputAck,
        PpssppEvent::StateSaved {
            path,
            slot,
            message,
        } => CompanionEvent::StateSaved {
            path,
            slot,
            message,
        },
        PpssppEvent::StateLoaded {
            path,
            slot,
            message,
        } => CompanionEvent::StateLoaded {
            path,
            slot,
            message,
        },
        PpssppEvent::GameReset => CompanionEvent::GameReset,
    }
}

// ---------------------------------------------------------------------------
// Unified Egui Side-by-Side Comparison Panel
// ---------------------------------------------------------------------------

/// Renders the resizable unified companion emulator side-by-side sync window.
pub fn render_companion_panel<F>(
    ctx: &egui::Context,
    state: &mut CompanionUiState,
    current_source_path: Option<&Path>,
    current_disc_id: Option<&str>,
    mut upload_rgba: F,
) -> Option<CompanionUiAction>
where
    F: FnMut(
        u32,
        u32,
        &[u8],
        Option<(egui::TextureId, wgpu::Texture, [u32; 2])>,
    ) -> (wgpu::Texture, egui::TextureId),
{
    if !state.panel_open {
        return None;
    }

    if let Some(disc_id) = current_disc_id {
        if state.teleport_store.loaded_disc_id() != Some(disc_id) {
            state.load_bookmarks_for_disc(disc_id);
        }
    }

    if state.preview_dirty || (state.preview_texture.is_none() && state.last_frame.is_some()) {
        if let Some(ref frame) = state.last_frame {
            let existing = state.preview_texture.take();
            let (texture, tex_id) = upload_rgba(frame.width, frame.height, &frame.rgba, existing);
            state.preview_texture = Some((tex_id, texture, [frame.width, frame.height]));
        }
        state.preview_dirty = false;
    }

    let is_connected = state.is_connected();
    let is_connecting = state.is_connecting();
    if is_connected
        || is_connecting
        || state.pending_auto_refresh_at.is_some()
        || state.has_pending_text_sync()
    {
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    let mut open = state.panel_open;
    let mut action = None;

    egui::Window::new("Companion Side-by-Side Sync")
        .open(&mut open)
        .resizable(true)
        .collapsible(true)
        .default_width(440.0)
        .min_width(340.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    // Backend Selector
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("Backend:").strong());
                        let mut picked = None;
                        for kind in CompanionBackendKind::ALL {
                            if ui
                                .selectable_label(
                                    state.active_backend == kind,
                                    kind.selector_label(),
                                )
                                .clicked()
                            {
                                picked = Some(kind);
                            }
                        }
                        if let Some(kind) = picked {
                            state.set_backend(kind, true);
                        }
                    });
                    if let Some(hint) = state.detected_backend_hint {
                        let suffix = if state.manual_backend_override && hint != state.active_backend
                        {
                            " (manual override)"
                        } else {
                            ""
                        };
                        ui.label(
                            RichText::new(format!(
                                "Detected platform target: {}{suffix}",
                                hint.selector_label()
                            ))
                            .weak()
                            .size(11.0),
                        );
                    }

                    ui.separator();

                    // Connection Status Header
                    let conn_state = state.connection_state();
                    let (dot_color, state_label) = match &conn_state {
                        CompanionConnectionState::Connected { .. } => {
                            (Color32::from_rgb(76, 196, 112), "Connected")
                        }
                        CompanionConnectionState::Connecting => {
                            (Color32::from_rgb(232, 184, 64), "Connecting")
                        }
                        CompanionConnectionState::Error(_) => {
                            (Color32::from_rgb(220, 88, 88), "Error")
                        }
                        CompanionConnectionState::Disconnected => {
                            (Color32::from_rgb(148, 154, 168), "Disconnected")
                        }
                    };
                    ui.horizontal(|ui| {
                        ui.colored_label(dot_color, "●");
                        ui.label(
                            RichText::new(format!(
                                "{} — {state_label}",
                                state.active_backend.display_name()
                            ))
                            .strong(),
                        );
                        if let CompanionConnectionState::Connected {
                            emulator_version,
                            game_id,
                            game_title,
                        } = &conn_state
                        {
                            let mut meta = Vec::new();
                            if let Some(v) = emulator_version {
                                meta.push(v.clone());
                            }
                            if let Some(id) = game_id {
                                meta.push(id.clone());
                            }
                            if let Some(t) = game_title {
                                meta.push(t.clone());
                            }
                            if !meta.is_empty() {
                                ui.label(RichText::new(meta.join(" • ")).weak().size(11.5));
                            }
                        }
                    });
                    if !state.last_status.is_empty() {
                        ui.label(RichText::new(&state.last_status).weak().size(11.5));
                    }

                    ui.separator();

                    // Backend-Specific Connection & Launch Settings
                    match state.active_backend {
                        CompanionBackendKind::Ppsspp => {
                            render_ppsspp_controls(ui, state, current_source_path, is_connected, is_connecting);
                        }
                        CompanionBackendKind::Rpcs3 => {
                            render_rpcs3_controls(
                                ui,
                                state,
                                current_source_path,
                                current_disc_id,
                                is_connected,
                                is_connecting,
                            );
                        }
                        CompanionBackendKind::Vita3k => {
                            render_vita3k_controls(
                                ui,
                                state,
                                current_source_path,
                                current_disc_id,
                                is_connected,
                                is_connecting,
                            );
                        }
                    }

                    ui.separator();

                    // Shared Input Sync Settings
                    let backend_name = state.active_backend.display_name();
                    ui.checkbox(
                        &mut state.config.sync_enabled,
                        RichText::new("Sync Inputs (Co-Advance)").strong(),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Confirm Button:");
                        for mode in [CompanionConfirmButton::Circle, CompanionConfirmButton::Cross]
                        {
                            if ui
                                .selectable_label(
                                    state.config.confirm_button == mode,
                                    mode.label(),
                                )
                                .clicked()
                            {
                                state.config.confirm_button = mode;
                            }
                        }
                        ui.add_space(6.0);
                        ui.label("Hold Frames:");
                        ui.add(
                            egui::DragValue::new(&mut state.config.press_duration_frames)
                                .range(1..=20)
                                .speed(0.2),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.checkbox(&mut state.config.sync_navigation, "Sync D-Pad");
                        ui.checkbox(&mut state.config.sync_cancel, "Sync Cancel");
                        ui.checkbox(&mut state.config.sync_backlog, "Sync Backlog (L)");
                        ui.checkbox(&mut state.config.auto_refresh_frame, "Auto-Refresh Preview");
                    });
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .checkbox(
                                &mut state.config.auto_complete_text,
                                format!("Auto-Fill {backend_name} Text"),
                            )
                            .changed()
                            && !state.config.auto_complete_text
                        {
                            state.clear_pending_text_sync();
                        }
                        ui.add_enabled_ui(state.config.auto_complete_text, |ui| {
                            ui.label("Fill Delay:");
                            ui.add(
                                egui::DragValue::new(&mut state.config.auto_complete_delay_ms)
                                    .range(MIN_AUTO_COMPLETE_DELAY_MS..=MAX_AUTO_COMPLETE_DELAY_MS)
                                    .speed(5.0)
                                    .suffix(" ms"),
                            );
                        });
                    });

                    ui.separator();

                    // Side-by-Side Comparison Actions
                    ui.label(RichText::new("Side-by-Side Actions").strong());
                    let step_btn = egui::Button::new(
                        RichText::new("Step Both (Advance)").strong().size(14.0),
                    )
                    .min_size(egui::vec2(ui.available_width(), 32.0));
                    if ui.add(step_btn).clicked() {
                        action = Some(CompanionUiAction::StepBoth);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Nudge Engine").clicked() {
                            action = Some(CompanionUiAction::NudgeEngineAdvance);
                        }
                        if ui
                            .add_enabled(
                                is_connected,
                                egui::Button::new(format!("Grab {backend_name} Frame")),
                            )
                            .clicked()
                        {
                            state.request_screenshot();
                        }
                        if ui.button("Flag Comparison Bug (Shift+F11)").clicked() {
                            state.pending_flag_capture = true;
                            action = Some(CompanionUiAction::OpenFlagBugWithComparison);
                        }
                        if ui.button("View Reports").clicked() {
                            action = Some(CompanionUiAction::OpenReports);
                        }
                    });

                    ui.separator();

                    // Teleports & Save States
                    egui::CollapsingHeader::new(RichText::new("Teleports & States").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            if ui
                                .add_enabled(
                                    current_disc_id.is_some(),
                                    egui::Button::new("Pin Current Scene Teleport"),
                                )
                                .clicked()
                            {
                                action = Some(CompanionUiAction::PinPairedTeleport);
                            }

                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        current_disc_id.is_some(),
                                        egui::Button::new("Sync Q.Save (F5)"),
                                    )
                                    .clicked()
                                {
                                    action = Some(CompanionUiAction::SyncQuickSave);
                                }
                                if ui
                                    .add_enabled(
                                        current_disc_id.is_some(),
                                        egui::Button::new("Sync Q.Load (F9)"),
                                    )
                                    .clicked()
                                {
                                    action = Some(CompanionUiAction::SyncQuickLoad);
                                }
                                if state.active_backend == CompanionBackendKind::Ppsspp
                                    && ui
                                        .add_enabled(
                                            is_connected,
                                            egui::Button::new("Reset PPSSPP"),
                                        )
                                        .clicked()
                                {
                                    state.clear_pending_text_sync();
                                    state.ppsspp_client.reset_game();
                                    state.last_status = "Resetting PPSSPP...".into();
                                }
                            });

                            if state.active_backend == CompanionBackendKind::Ppsspp {
                                ui.add_enabled_ui(is_connected, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(RichText::new("Slots:").weak().size(11.5));
                                        for slot in 1..=5u32 {
                                            if ui.small_button(format!("S{slot}")).clicked() {
                                                state.ppsspp_client.save_state_slot(slot);
                                            }
                                            if ui.small_button(format!("L{slot}")).clicked() {
                                                state.clear_pending_text_sync();
                                                state.ppsspp_client.load_state_slot(slot);
                                                state.schedule_post_load_refresh();
                                            }
                                        }
                                    });
                                });
                            }

                            if let Some(disc_id) = current_disc_id {
                                let bookmarks: Vec<CompanionTeleportBookmark> = state
                                    .teleport_store
                                    .bookmarks()
                                    .iter()
                                    .filter(|b| b.disc_id == disc_id)
                                    .cloned()
                                    .collect();
                                if bookmarks.is_empty() {
                                    ui.label(
                                        RichText::new("No pinned teleports for this disc yet.")
                                            .weak()
                                            .size(11.0),
                                    );
                                } else {
                                    let mut delete_id = None;
                                    for bm in bookmarks {
                                        let eng_path =
                                            state.teleport_store.resolve_engine_save_path(&bm);
                                        let state_path =
                                            state.teleport_store.resolve_state_path(&bm);
                                        let savedata_dir =
                                            state.teleport_store.resolve_savedata_path(&bm);
                                        let has_companion =
                                            state.teleport_store.has_companion_file(&bm);
                                        ui.horizontal(|ui| {
                                            let badge = format!("[{}]", bm.backend.display_name());
                                            ui.label(RichText::new(badge).weak().size(10.5));
                                            let text = if has_companion {
                                                bm.label.clone()
                                            } else {
                                                format!("{} (engine only)", bm.label)
                                            };
                                            ui.label(RichText::new(text).size(11.5));
                                            if ui.small_button("Teleport Both").clicked() {
                                                action =
                                                    Some(CompanionUiAction::LoadPairedTeleport {
                                                        bookmark: bm.clone(),
                                                        engine_save_path: eng_path,
                                                        state_path,
                                                        savedata_dir,
                                                    });
                                            }
                                            if ui.small_button("×").clicked() {
                                                delete_id = Some(bm.id);
                                            }
                                        });
                                    }
                                    if let Some(id) = delete_id {
                                        state.delete_bookmark(disc_id, &id);
                                    }
                                }
                            } else {
                                ui.label(
                                    RichText::new("Load a game to view paired teleports.")
                                        .weak()
                                        .size(11.0),
                                );
                            }
                        });

                    ui.separator();

                    // Virtual Pad
                    ui.label(RichText::new(format!("Nudge {backend_name} Only")).strong());
                    ui.add_enabled_ui(is_connected, |ui| {
                        ui.horizontal(|ui| {
                            for btn in [
                                CompanionButton::Up,
                                CompanionButton::Down,
                                CompanionButton::Left,
                                CompanionButton::Right,
                            ] {
                                if ui
                                    .add(
                                        egui::Button::new(btn.label())
                                            .min_size(egui::vec2(34.0, 24.0)),
                                    )
                                    .clicked()
                                {
                                    state.mirror_button(btn);
                                }
                            }
                            ui.separator();
                            for btn in [
                                CompanionButton::Circle,
                                CompanionButton::Cross,
                                CompanionButton::Triangle,
                                CompanionButton::Square,
                            ] {
                                if ui
                                    .add(
                                        egui::Button::new(btn.label())
                                            .min_size(egui::vec2(34.0, 24.0)),
                                    )
                                    .clicked()
                                {
                                    state.mirror_button(btn);
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            for btn in [
                                CompanionButton::LTrigger,
                                CompanionButton::RTrigger,
                                CompanionButton::Start,
                                CompanionButton::Select,
                            ] {
                                if ui
                                    .add(
                                        egui::Button::new(btn.label())
                                            .min_size(egui::vec2(52.0, 22.0)),
                                    )
                                    .clicked()
                                {
                                    state.mirror_button(btn);
                                }
                            }
                        });
                    });

                    ui.separator();

                    // Live Frame Preview
                    let frame_emu_name = state
                        .last_frame
                        .as_ref()
                        .map_or(backend_name, |f| f.emulator.display_name());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("Live {frame_emu_name} Frame Preview")).strong(),
                        );
                        if let Some(ref frame) = state.last_frame {
                            let age = frame.captured_at.elapsed().as_secs_f32();
                            ui.label(
                                RichText::new(format!(
                                    "{}×{} • {age:.1}s ago",
                                    frame.width, frame.height
                                ))
                                .weak()
                                .size(11.5),
                            );
                        }
                    });
                    if let Some((tex_id, _, [w, h])) = state.preview_texture.as_ref() {
                        let avail_w = ui.available_width().max(160.0);
                        let aspect = if *h > 0 {
                            (*w as f32) / (*h as f32)
                        } else {
                            16.0 / 9.0
                        };
                        let disp_h = (avail_w / aspect).max(90.0);
                        let size = egui::vec2(avail_w, disp_h);
                        let sized = egui::load::SizedTexture::new(*tex_id, size);
                        ui.add(egui::Image::from_texture(sized).fit_to_exact_size(size));
                    } else {
                        let avail_w = ui.available_width().max(160.0);
                        let size = egui::vec2(avail_w, avail_w * 9.0 / 16.0);
                        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        ui.painter()
                            .rect_filled(rect, 4.0, Color32::from_rgb(24, 26, 32));
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            format!(
                                "No {backend_name} frame captured yet.\nConnect & click \"Grab {backend_name} Frame\"."
                            ),
                            egui::FontId::proportional(12.0),
                            Color32::from_rgb(168, 174, 188),
                        );
                    }
                });
        });

    state.panel_open = open;
    action
}

fn render_ppsspp_controls(
    ui: &mut egui::Ui,
    state: &mut CompanionUiState,
    current_source_path: Option<&Path>,
    is_connected: bool,
    is_connecting: bool,
) {
    ui.horizontal(|ui| {
        ui.label("Host");
        ui.add(
            egui::TextEdit::singleline(&mut state.ppsspp_host)
                .desired_width(130.0)
                .hint_text("127.0.0.1"),
        );
        ui.label("Port");
        ui.add(
            egui::TextEdit::singleline(&mut state.ppsspp_port_text)
                .desired_width(64.0)
                .hint_text("10256"),
        );
        if is_connected || is_connecting {
            if ui.button("Disconnect").clicked() {
                state.disconnect();
            }
        } else if ui.button("Connect").clicked() {
            let port = state.parsed_ppsspp_port();
            state.connect_ppsspp(state.ppsspp_host.clone(), port);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Binary");
        ui.add(
            egui::TextEdit::singleline(&mut state.ppsspp_binary_path)
                .desired_width((ui.available_width() - 165.0).max(80.0))
                .hint_text("Path to PPSSPP executable"),
        );
        if ui.button("Browse...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Locate PPSSPP Executable")
                .pick_file()
            {
                state.ppsspp_binary_path = path.display().to_string();
            }
        }
        if ui.button("Launch PPSSPP").clicked() {
            state.launch_and_connect(current_source_path, None);
        }
    });
}

fn render_rpcs3_controls(
    ui: &mut egui::Ui,
    state: &mut CompanionUiState,
    current_source_path: Option<&Path>,
    current_disc_id: Option<&str>,
    is_connected: bool,
    is_connecting: bool,
) {
    ui.horizontal(|ui| {
        ui.label("Binary");
        ui.add(
            egui::TextEdit::singleline(&mut state.rpcs3_binary_path)
                .desired_width((ui.available_width() - 95.0).max(80.0))
                .hint_text("Path to RPCS3 executable"),
        );
        if ui.button("Browse...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Locate RPCS3 Executable")
                .pick_file()
            {
                state.rpcs3_binary_path = path.display().to_string();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Data Dir");
        ui.add(
            egui::TextEdit::singleline(&mut state.rpcs3_data_dir)
                .desired_width((ui.available_width() - 95.0).max(80.0))
                .hint_text("RPCS3 config/dev_hdd0 folder"),
        );
        if ui.button("Browse...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Locate RPCS3 Data Directory")
                .pick_folder()
            {
                state.rpcs3_data_dir = path.display().to_string();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Shot Key");
        ui.add(
            egui::TextEdit::singleline(&mut state.rpcs3_screenshot_key)
                .desired_width(56.0)
                .hint_text("F12"),
        );
        ui.checkbox(&mut state.rpcs3_no_gui, "--no-gui");
        if is_connected || is_connecting {
            if ui.button("Disconnect").clicked() {
                state.disconnect();
            }
        } else {
            if ui.button("Attach").clicked() {
                state.attach_running(current_source_path, current_disc_id);
            }
            if ui.button("Launch RPCS3").clicked() {
                state.launch_and_connect(current_source_path, current_disc_id);
            }
        }
    });
}

fn render_vita3k_controls(
    ui: &mut egui::Ui,
    state: &mut CompanionUiState,
    current_source_path: Option<&Path>,
    current_disc_id: Option<&str>,
    is_connected: bool,
    is_connecting: bool,
) {
    ui.horizontal(|ui| {
        ui.label("Binary");
        ui.add(
            egui::TextEdit::singleline(&mut state.vita3k_binary_path)
                .desired_width((ui.available_width() - 95.0).max(80.0))
                .hint_text("Path to Vita3K executable"),
        );
        if ui.button("Browse...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Locate Vita3K Executable")
                .pick_file()
            {
                state.vita3k_binary_path = path.display().to_string();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("config.yml");
        ui.add(
            egui::TextEdit::singleline(&mut state.vita3k_config_path)
                .desired_width((ui.available_width() - 95.0).max(80.0))
                .hint_text("Optional Vita3K config.yml"),
        );
        if ui.button("Browse...").clicked() {
            if let Some(path) = rfd::FileDialog::new()
                .set_title("Locate Vita3K config.yml")
                .pick_file()
            {
                state.vita3k_config_path = path.display().to_string();
            }
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.vita3k_use_sdl_frontend, "--frontend sdl");
        ui.label("Shot Key");
        ui.add(
            egui::TextEdit::singleline(&mut state.vita3k_screenshot_key)
                .desired_width(56.0)
                .hint_text("opt."),
        );
        if is_connected || is_connecting {
            if ui.button("Disconnect").clicked() {
                state.disconnect();
            }
        } else {
            if ui.button("Attach").clicked() {
                state.attach_running(current_source_path, current_disc_id);
            }
            if ui.button("Launch Vita3K").clicked() {
                state.launch_and_connect(current_source_path, current_disc_id);
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ogw_companion_mod_test_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn detect_default_backend_covers_psp_ps3_and_vita() {
        // PSP generations
        assert_eq!(
            detect_default_backend(EngineGeneration::Gen1_0, false, Some("ULJM-05298"), None),
            CompanionBackendKind::Ppsspp
        );
        assert_eq!(
            detect_default_backend(EngineGeneration::Gen2_0, false, Some("ULJS-00357"), None),
            CompanionBackendKind::Ppsspp
        );
        assert_eq!(
            detect_default_backend(EngineGeneration::Gen2_2, false, Some("NPJH-50800"), None),
            CompanionBackendKind::Ppsspp
        );

        // PS3 Gen 3.0 / is_ps3 / PS3 title IDs
        assert_eq!(
            detect_default_backend(EngineGeneration::Gen3_0, false, None, None),
            CompanionBackendKind::Rpcs3
        );
        assert_eq!(
            detect_default_backend(EngineGeneration::Unknown, true, None, None),
            CompanionBackendKind::Rpcs3
        );
        assert_eq!(
            detect_default_backend(EngineGeneration::Unknown, false, Some("BLJS-10238"), None),
            CompanionBackendKind::Rpcs3
        );
        assert_eq!(
            detect_default_backend(EngineGeneration::Unknown, false, Some("NPJB-00412"), None),
            CompanionBackendKind::Rpcs3
        );

        // Vita title ID / .vpk / sce_sys/param.sfo
        assert_eq!(
            detect_default_backend(EngineGeneration::Unknown, false, Some("PCSG-00123"), None),
            CompanionBackendKind::Vita3k
        );
        assert_eq!(
            detect_default_backend(
                EngineGeneration::Unknown,
                false,
                None,
                Some(Path::new("/roms/sample.vpk"))
            ),
            CompanionBackendKind::Vita3k
        );
        let root = temp_dir("vita_dir");
        fs::create_dir_all(root.join("sce_sys")).unwrap();
        fs::write(root.join("sce_sys/param.sfo"), b"SFO").unwrap();
        assert_eq!(
            detect_default_backend(EngineGeneration::Unknown, false, None, Some(&root)),
            CompanionBackendKind::Vita3k
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn teleport_store_round_trip_and_legacy_ppsspp_compat() {
        let root = temp_dir("store");
        let primary = root.join("companion-bookmarks");
        let legacy = root.join("ppsspp-bookmarks");

        // Seed a legacy PPSSPP bookmark JSON with `ppsspp_state_file` and `quicksave.ppst`.
        let legacy_disc = legacy.join("ULJM05298");
        fs::create_dir_all(&legacy_disc).unwrap();
        fs::write(legacy_disc.join("quicksave.ppst"), b"LEGACYQS").unwrap();
        fs::write(legacy_disc.join("PROLOGUE.ppst"), b"LEGACYPPST").unwrap();
        fs::write(legacy_disc.join("PROLOGUE.ogw.json"), br#"{"pc":12}"#).unwrap();
        fs::write(
            legacy_disc.join("bookmarks.json"),
            r#"[{
                "id": "PROLOGUE_pc12",
                "label": "PROLOGUE @ PC 12",
                "disc_id": "ULJM05298",
                "script_id": 0,
                "script_stem": "PROLOGUE",
                "pc": 12,
                "ppsspp_state_file": "PROLOGUE.ppst",
                "engine_save_file": "PROLOGUE.ogw.json",
                "created_at_unix_secs": 100
            }]"#,
        )
        .unwrap();

        let mut store = CompanionTeleportStore::new(primary.clone(), legacy.clone());
        store.load_for_disc("ULJM05298");

        // Legacy bookmark deserializes with backend=Ppsspp and resolves to legacy directory.
        let leg = store
            .find_for_script("ULJM05298", "prologue")
            .expect("legacy bookmark should load");
        assert_eq!(leg.backend, CompanionBackendKind::Ppsspp);
        assert_eq!(leg.state_file, "PROLOGUE.ppst");
        assert_eq!(
            store.resolve_state_path(leg).unwrap(),
            legacy_disc.join("PROLOGUE.ppst")
        );
        assert_eq!(
            store.resolve_existing_quick_state_path("ULJM05298", CompanionBackendKind::Ppsspp),
            Some(legacy_disc.join("quicksave.ppst"))
        );

        // Save new RPCS3 & Vita3K bookmarks into primary store.
        let (rpcs3_bm, _, rpcs3_state) = store
            .save_bookmark(
                "BLJS10238",
                CompanionBackendKind::Rpcs3,
                3,
                "CH01",
                88,
                br#"{"pc":88}"#,
            )
            .unwrap();
        assert_eq!(rpcs3_bm.backend, CompanionBackendKind::Rpcs3);
        assert_eq!(rpcs3_bm.state_file, "CH01.SAVESTAT");
        assert!(rpcs3_state.ends_with(Path::new("BLJS10238/CH01.SAVESTAT")));

        let (vita_bm, _, vita_dir) = store
            .save_bookmark(
                "PCSG00123",
                CompanionBackendKind::Vita3k,
                5,
                "SCENE02",
                14,
                br#"{"pc":14}"#,
            )
            .unwrap();
        assert_eq!(vita_bm.backend, CompanionBackendKind::Vita3k);
        assert_eq!(vita_bm.state_file, "");
        assert_eq!(vita_bm.savedata_dir.as_deref(), Some("SCENE02_savedata"));
        assert!(vita_dir.ends_with(Path::new("PCSG00123/SCENE02_savedata")));

        let mut reloaded = CompanionTeleportStore::new(primary, legacy);
        reloaded.load_for_disc("BLJS10238");
        assert_eq!(
            reloaded
                .find_for_script("BLJS10238", "CH01")
                .unwrap()
                .backend,
            CompanionBackendKind::Rpcs3
        );
        reloaded.load_for_disc("PCSG00123");
        assert_eq!(
            reloaded
                .find_for_script("PCSG00123", "SCENE02")
                .unwrap()
                .savedata_dir
                .as_deref(),
            Some("SCENE02_savedata")
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn refresh_companion_exists_handles_symlinked_paths() {
        let root = std::env::temp_dir().join(format!(
            "ogw_companion_refresh_symlink_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let primary = root.join("primary");
        let legacy = root.join("legacy");
        let _ = fs::create_dir_all(&primary);

        let mut store = CompanionTeleportStore::new(primary.clone(), legacy);
        let (bm, _, state_path) = store
            .save_bookmark(
                "ULJS00358",
                CompanionBackendKind::Ppsspp,
                1,
                "CH01",
                10,
                b"state",
            )
            .unwrap();
        assert!(!store.has_companion_file(&bm));

        #[cfg(unix)]
        let alt_path = {
            let link_dir = root.join("primary_link");
            std::os::unix::fs::symlink(&primary, &link_dir).unwrap();
            link_dir.join("ULJS00358/CH01.ppst")
        };
        #[cfg(not(unix))]
        let alt_path = PathBuf::from("other/dir/CH01.ppst");

        fs::write(&state_path, b"created").unwrap();
        store.refresh_companion_exists_for_path(Some(&alt_path));
        assert!(store.has_companion_file(&bm));

        fs::remove_file(&state_path).unwrap();
        store.refresh_companion_exists_for_path(Some(&alt_path));
        assert!(!store.has_companion_file(&bm));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn ui_state_auto_selects_and_respects_manual_override() {
        let mut ui = CompanionUiState::new();
        assert_eq!(ui.active_backend(), CompanionBackendKind::Ppsspp);

        assert_eq!(
            ui.auto_select_backend_for_game(
                EngineGeneration::Gen3_0,
                false,
                Some("BLJS-10238"),
                None
            ),
            CompanionBackendKind::Rpcs3
        );
        assert_eq!(ui.active_backend_label(), "RPCS3");

        // Manual override prevents subsequent auto-selection from switching away.
        ui.set_backend(CompanionBackendKind::Vita3k, true);
        assert!(ui.is_manual_backend_override());
        assert_eq!(
            ui.auto_select_backend_for_game(
                EngineGeneration::Gen2_2,
                false,
                Some("NPJH-50800"),
                None
            ),
            CompanionBackendKind::Vita3k
        );
        assert_eq!(
            ui.detected_backend_hint(),
            Some(CompanionBackendKind::Ppsspp)
        );

        // Clearing manual override restores auto-selection.
        ui.set_backend(CompanionBackendKind::Ppsspp, false);
        assert_eq!(
            ui.auto_select_backend_for_game(
                EngineGeneration::Unknown,
                false,
                Some("PCSG-00123"),
                None
            ),
            CompanionBackendKind::Vita3k
        );
    }
}
