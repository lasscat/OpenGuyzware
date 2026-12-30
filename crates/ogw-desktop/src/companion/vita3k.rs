//! Vita3K (PlayStation Vita) companion emulator backend.
//!
//! Uses non-intrusive OS window transport (window capture primary, optional
//! hotkey + recursive `screenshots/` fallback), Vita3K `config.yml` discovery
//! (`vita_fs_path` and legacy `pref-path`), SDL keyboard binding parsing, and
//! `ux0/user/*/savedata/<TITLE_ID>/` snapshot backup/restore.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use ogw_gfx::decode_png_rgba;

use super::transport::{
    copy_dir_recursive, find_any_in_path, is_valid_png, normalize_title_id, parse_simple_yaml_kv,
    restore_dir_snapshot, wait_for_new_png_in_dir, CompanionKey, CompanionTransport,
    OsWindowTransport,
};
use super::{
    CompanionBackendKind, CompanionButton, CompanionConnectionState, CompanionEvent, CompanionFrame,
};

const PROCESS_NAMES: &[&str] = &["Vita3K", "vita3k", "Vita3K.exe"];
const DEFAULT_SCREENSHOT_TIMEOUT: Duration = Duration::from_millis(1200);
const ALIVE_CHECK_INTERVAL: Duration = Duration::from_millis(600);

// ---------------------------------------------------------------------------
// Discovery & Path Resolution
// ---------------------------------------------------------------------------

/// Resolved Vita3K configuration and virtual filesystem directories.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vita3kPaths {
    pub config_dir: PathBuf,
    pub config_file: PathBuf,
    pub fs_root: PathBuf,
    pub screenshots_dir: PathBuf,
}

/// Attempts to locate an installed Vita3K executable on the current platform.
pub fn detect_vita3k_binary() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("OGW_VITA3K_BIN") {
        let trimmed = override_path.trim();
        if !trimmed.is_empty() {
            let p = PathBuf::from(trimmed);
            if p.is_file() {
                return Some(p);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut candidates = vec![PathBuf::from(
            "/Applications/Vita3K.app/Contents/MacOS/Vita3K",
        )];
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join("Applications/Vita3K.app/Contents/MacOS/Vita3K"));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/Vita3K"));
        candidates.push(PathBuf::from("/usr/local/bin/Vita3K"));
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
        find_any_in_path(&["Vita3K", "vita3k"])
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(found) = find_any_in_path(&["Vita3K", "vita3k"]) {
            return Some(found);
        }
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            let local_bin = h.join(".local/bin/Vita3K");
            if local_bin.is_file() {
                return Some(local_bin);
            }
            if let Some(appimage) = find_appimage_in_dir(&h.join("Applications"), "vita3k") {
                return Some(appimage);
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(found) = find_any_in_path(&["Vita3K.exe"]) {
            return Some(found);
        }
        for env_key in ["LOCALAPPDATA", "ProgramFiles"] {
            if let Ok(base) = std::env::var(env_key) {
                let candidate = PathBuf::from(base).join("Vita3K").join("Vita3K.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        find_any_in_path(&["Vita3K", "vita3k"])
    }
}

#[cfg(target_os = "linux")]
fn find_appimage_in_dir(dir: &Path, prefix_lower: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(dir).ok()?;
    let mut matches: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                    let lower = n.to_ascii_lowercase();
                    lower.starts_with(prefix_lower) && lower.ends_with(".appimage")
                })
        })
        .collect();
    matches.sort();
    matches.pop()
}

/// Parses Vita3K's `config.yml` for the virtual filesystem root, supporting both
/// current `vita_fs_path` and legacy `pref-path` / `pref_path`.
pub fn parse_vita3k_fs_path(yaml: &str) -> Option<PathBuf> {
    let mut legacy = None;
    for (key, value) in parse_simple_yaml_kv(yaml) {
        let leaf = key
            .rsplit('.')
            .next()
            .unwrap_or(&key)
            .trim()
            .to_ascii_lowercase();
        let trimmed = value.trim();
        if trimmed.is_empty() {
            continue;
        }
        if leaf == "vita_fs_path" || leaf == "vita-fs-path" {
            return Some(PathBuf::from(trimmed));
        }
        if (leaf == "pref-path" || leaf == "pref_path") && legacy.is_none() {
            legacy = Some(PathBuf::from(trimmed));
        }
    }
    legacy
}

/// Resolves Vita3K's config dir, `config.yml`, virtual filesystem root (`ux0/` parent),
/// and screenshots directory across portable installs and OS standard locations.
pub fn detect_vita3k_paths(
    binary_hint: Option<&Path>,
    config_override: Option<&Path>,
) -> Vita3kPaths {
    let (config_dir, config_file, default_fs_root) = if let Some(cfg) = config_override {
        let dir = cfg
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| PathBuf::from("."));
        (dir.clone(), cfg.to_path_buf(), dir)
    } else if let Some(portable) = binary_hint
        .and_then(Path::parent)
        .map(|p| p.join("portable"))
        .filter(|p| p.is_dir())
    {
        let cfg = portable.join("config.yml");
        (portable.clone(), cfg, portable)
    } else {
        os_default_vita3k_dirs()
    };

    let fs_root = fs::read_to_string(&config_file)
        .ok()
        .and_then(|yaml| parse_vita3k_fs_path(&yaml))
        .unwrap_or(default_fs_root);
    let screenshots_dir = fs_root.join("screenshots");

    Vita3kPaths {
        config_dir,
        config_file,
        fs_root,
        screenshots_dir,
    }
}

fn os_default_vita3k_dirs() -> (PathBuf, PathBuf, PathBuf) {
    #[cfg(target_os = "macos")]
    {
        let base = std::env::var("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/Vita3K"))
            .unwrap_or_else(|_| PathBuf::from("Vita3K"));
        let cfg = base.join("config.yml");
        (base.clone(), cfg, base)
    }

    #[cfg(target_os = "linux")]
    {
        let config_dir = std::env::var("XDG_CONFIG_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| PathBuf::from(v).join("Vita3K"))
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".config/Vita3K"))
            })
            .unwrap_or_else(|| PathBuf::from("Vita3K"));
        let data_dir = std::env::var("XDG_DATA_HOME")
            .ok()
            .filter(|v| !v.trim().is_empty())
            .map(|v| PathBuf::from(v).join("Vita3K/Vita3K"))
            .or_else(|| {
                std::env::var("HOME")
                    .ok()
                    .map(|h| PathBuf::from(h).join(".local/share/Vita3K/Vita3K"))
            })
            .unwrap_or_else(|| config_dir.clone());
        let cfg = config_dir.join("config.yml");
        let fs_root = if data_dir.is_dir() {
            data_dir
        } else {
            config_dir.clone()
        };
        (config_dir, cfg, fs_root)
    }

    #[cfg(target_os = "windows")]
    {
        let base = std::env::var("APPDATA")
            .map(|a| PathBuf::from(a).join("Vita3K"))
            .unwrap_or_else(|_| PathBuf::from("Vita3K"));
        let cfg = base.join("config.yml");
        (base.clone(), cfg, base)
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        let base = PathBuf::from("Vita3K");
        let cfg = base.join("config.yml");
        (base.clone(), cfg, base)
    }
}

// ---------------------------------------------------------------------------
// Launch & Title ID
// ---------------------------------------------------------------------------

/// Strips hyphens/whitespace and uppercases a PS Vita Title ID (e.g. `"PCSG-00123"` -> `"PCSG00123"`).
pub fn normalize_vita_title_id(disc_id: &str) -> String {
    normalize_title_id(disc_id)
}

/// Builds command-line arguments for launching Vita3K directly into an installed title.
pub fn build_vita3k_launch_args(
    title_id: Option<&str>,
    config_path: Option<&Path>,
    use_sdl_frontend: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if use_sdl_frontend {
        args.push("--frontend".into());
        args.push("sdl".into());
    }
    if let Some(cfg) = config_path {
        if !cfg.as_os_str().is_empty() {
            args.push("-c".into());
            args.push(cfg.to_string_lossy().into_owned());
        }
    }
    if let Some(id) = title_id {
        let norm = normalize_vita_title_id(id);
        if !norm.is_empty() {
            args.push("-r".into());
            args.push(norm);
        }
    }
    args
}

/// Spawns Vita3K with the given CLI arguments.
pub fn launch_vita3k(binary: &Path, args: &[String]) -> Result<Child, String> {
    if binary.as_os_str().is_empty() {
        return Err("Vita3K executable path is empty".into());
    }
    if !binary.is_file() {
        return Err(format!("Vita3K executable not found: {}", binary.display()));
    }
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to launch Vita3K ({}): {e}", binary.display()))
}

// ---------------------------------------------------------------------------
// Input Binding Discovery (`config.yml`)
// ---------------------------------------------------------------------------

/// Keyboard mapping from the 12 [`CompanionButton`]s to Vita3K SDL keyboard bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Vita3kKeyMap {
    bindings: HashMap<CompanionButton, CompanionKey>,
}

impl Default for Vita3kKeyMap {
    fn default() -> Self {
        Self::default_map()
    }
}

impl Vita3kKeyMap {
    /// Verified Vita3K SDL default keyboard bindings.
    pub fn default_map() -> Self {
        let mut bindings = HashMap::with_capacity(12);
        bindings.insert(CompanionButton::Cross, CompanionKey::KeyX);
        bindings.insert(CompanionButton::Circle, CompanionKey::KeyC);
        bindings.insert(CompanionButton::Square, CompanionKey::KeyZ);
        bindings.insert(CompanionButton::Triangle, CompanionKey::KeyV);
        bindings.insert(CompanionButton::Up, CompanionKey::Up);
        bindings.insert(CompanionButton::Down, CompanionKey::Down);
        bindings.insert(CompanionButton::Left, CompanionKey::Left);
        bindings.insert(CompanionButton::Right, CompanionKey::Right);
        bindings.insert(CompanionButton::Start, CompanionKey::Return);
        bindings.insert(CompanionButton::Select, CompanionKey::RShift);
        bindings.insert(CompanionButton::LTrigger, CompanionKey::KeyQ);
        bindings.insert(CompanionButton::RTrigger, CompanionKey::KeyE);
        Self { bindings }
    }

    pub fn key_for(&self, button: CompanionButton) -> CompanionKey {
        self.bindings
            .get(&button)
            .copied()
            .unwrap_or(CompanionKey::KeyX)
    }

    pub fn set_key(&mut self, button: CompanionButton, key: CompanionKey) {
        self.bindings.insert(button, key);
    }

    /// Loads `keyboard-button-*` overrides from a Vita3K `config.yml`, falling back to defaults.
    pub fn load_from_config(config_file: &Path) -> Self {
        fs::read_to_string(config_file)
            .map(|yaml| parse_vita3k_keyboard_bindings(&yaml))
            .unwrap_or_default()
    }
}

/// Parses `keyboard-button-*` entries from Vita3K's `config.yml`, falling back to defaults.
pub fn parse_vita3k_keyboard_bindings(yaml: &str) -> Vita3kKeyMap {
    let mut map = Vita3kKeyMap::default_map();
    for (full_key, raw_val) in parse_simple_yaml_kv(yaml) {
        let leaf = full_key
            .rsplit('.')
            .next()
            .unwrap_or(&full_key)
            .trim()
            .to_ascii_lowercase()
            .replace('_', "-");
        let button = match leaf.as_str() {
            "keyboard-button-cross" => CompanionButton::Cross,
            "keyboard-button-circle" => CompanionButton::Circle,
            "keyboard-button-square" => CompanionButton::Square,
            "keyboard-button-triangle" => CompanionButton::Triangle,
            "keyboard-button-up" => CompanionButton::Up,
            "keyboard-button-down" => CompanionButton::Down,
            "keyboard-button-left" => CompanionButton::Left,
            "keyboard-button-right" => CompanionButton::Right,
            "keyboard-button-start" => CompanionButton::Start,
            "keyboard-button-select" => CompanionButton::Select,
            "keyboard-button-l1" => CompanionButton::LTrigger,
            "keyboard-button-r1" => CompanionButton::RTrigger,
            _ => continue,
        };
        if let Some(key) = CompanionKey::parse_name(&raw_val) {
            map.set_key(button, key);
        }
    }
    map
}

// ---------------------------------------------------------------------------
// Save-Data Snapshot Helpers (Vita3K has no upstream native savestates)
// ---------------------------------------------------------------------------

/// Copies `<fs_root>/ux0/user/*/savedata/<TITLE_ID>/` into `<dest_dir>/<user_id>/<TITLE_ID>/`.
pub fn backup_vita3k_savedata(
    fs_root: &Path,
    disc_id: &str,
    dest_dir: &Path,
) -> Result<usize, String> {
    let norm = normalize_vita_title_id(disc_id);
    if norm.is_empty() {
        return Err("PS Vita title ID is empty; cannot locate Vita3K savedata".into());
    }
    let users_dir = fs_root.join("ux0").join("user");
    if !users_dir.is_dir() {
        return Err(format!(
            "Vita3K user directory not found: {}",
            users_dir.display()
        ));
    }
    let mut total_files = 0usize;
    let users = fs::read_dir(&users_dir)
        .map_err(|e| format!("failed to read {}: {e}", users_dir.display()))?;
    for user_entry in users.flatten() {
        let user_path = user_entry.path();
        if !user_path.is_dir() {
            continue;
        }
        let savedata_root = user_path.join("savedata");
        if !savedata_root.is_dir() {
            continue;
        }
        let user_id = user_entry.file_name();
        let Ok(title_dirs) = fs::read_dir(&savedata_root) else {
            continue;
        };
        for title_entry in title_dirs.flatten() {
            let title_path = title_entry.path();
            if !title_path.is_dir() {
                continue;
            }
            let title_name = title_entry.file_name();
            if !title_name.to_string_lossy().eq_ignore_ascii_case(&norm) {
                continue;
            }
            let dst = dest_dir.join(&user_id).join(&title_name);
            total_files += copy_dir_recursive(&title_path, &dst)?;
        }
    }
    Ok(total_files)
}

/// Restores `<snapshot_dir>/<user_id>/<TITLE_ID>/` back into
/// `<fs_root>/ux0/user/<user_id>/savedata/<TITLE_ID>/`.
pub fn restore_vita3k_savedata(snapshot_dir: &Path, fs_root: &Path) -> Result<usize, String> {
    if !snapshot_dir.is_dir() {
        return Err(format!(
            "Vita3K savedata snapshot directory not found: {}",
            snapshot_dir.display()
        ));
    }
    let mut total_files = 0usize;
    let users = fs::read_dir(snapshot_dir)
        .map_err(|e| format!("failed to read {}: {e}", snapshot_dir.display()))?;
    for user_entry in users.flatten() {
        let user_path = user_entry.path();
        if !user_path.is_dir() {
            continue;
        }
        let user_id = user_entry.file_name();
        let Ok(title_dirs) = fs::read_dir(&user_path) else {
            continue;
        };
        for title_entry in title_dirs.flatten() {
            let title_path = title_entry.path();
            if !title_path.is_dir() {
                continue;
            }
            let title_name = title_entry.file_name();
            let target = fs_root
                .join("ux0")
                .join("user")
                .join(&user_id)
                .join("savedata")
                .join(&title_name);
            total_files += restore_dir_snapshot(&title_path, &target)?;
        }
    }
    Ok(total_files)
}

// ---------------------------------------------------------------------------
// Non-Blocking Worker Client (`Vita3kClient`)
// ---------------------------------------------------------------------------

/// Session parameters used to launch or attach to Vita3K.
#[derive(Debug, Clone)]
pub struct Vita3kSessionConfig {
    pub binary_path: Option<PathBuf>,
    pub paths: Option<Vita3kPaths>,
    pub title_id: Option<String>,
    pub use_sdl_frontend: bool,
    pub screenshot_key: Option<CompanionKey>,
    pub screenshot_wait_timeout: Duration,
    pub key_map: Vita3kKeyMap,
}

impl Default for Vita3kSessionConfig {
    fn default() -> Self {
        Self {
            binary_path: None,
            paths: None,
            title_id: None,
            use_sdl_frontend: true,
            screenshot_key: None,
            screenshot_wait_timeout: DEFAULT_SCREENSHOT_TIMEOUT,
            key_map: Vita3kKeyMap::default_map(),
        }
    }
}

enum WorkerCmd {
    PressButton {
        button: CompanionButton,
        hold_ms: u64,
    },
    RequestScreenshot,
    BackupSavedata {
        dest_dir: PathBuf,
    },
    Shutdown,
}

/// Non-blocking companion client driving Vita3K via OS window transport and savedata snapshots.
pub struct Vita3kClient {
    state: CompanionConnectionState,
    connected_flag: Arc<AtomicBool>,
    shutdown_flag: Option<Arc<AtomicBool>>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    evt_rx: Option<Receiver<CompanionEvent>>,
    worker: Option<JoinHandle<()>>,
    child: Option<Child>,
    active_cfg: Option<Vita3kSessionConfig>,
}

impl Default for Vita3kClient {
    fn default() -> Self {
        Self::new()
    }
}

impl Vita3kClient {
    pub fn new() -> Self {
        Self {
            state: CompanionConnectionState::Disconnected,
            connected_flag: Arc::new(AtomicBool::new(false)),
            shutdown_flag: None,
            cmd_tx: None,
            evt_rx: None,
            worker: None,
            child: None,
            active_cfg: None,
        }
    }

    pub fn state(&self) -> &CompanionConnectionState {
        &self.state
    }

    pub fn is_connected(&self) -> bool {
        self.connected_flag.load(Ordering::Acquire)
    }

    /// Launches Vita3K using `cfg` and attaches an OS window transport worker to the spawned PID.
    pub fn launch_and_attach(&mut self, cfg: Vita3kSessionConfig) {
        self.launch_internal(cfg, None);
    }

    fn launch_internal(&mut self, cfg: Vita3kSessionConfig, loaded_notice: Option<String>) {
        self.disconnect();
        let Some(ref bin) = cfg.binary_path else {
            self.state =
                CompanionConnectionState::Error("Vita3K executable path is not configured".into());
            return;
        };
        let cfg_file = cfg
            .paths
            .as_ref()
            .map(|p| p.config_file.as_path())
            .filter(|p| p.is_file());
        let args =
            build_vita3k_launch_args(cfg.title_id.as_deref(), cfg_file, cfg.use_sdl_frontend);
        match launch_vita3k(bin, &args) {
            Ok(child) => {
                let pid = child.id();
                self.child = Some(child);
                let title_hint = cfg.title_id.as_deref().map(normalize_vita_title_id);
                let transport = Box::new(OsWindowTransport::new(
                    PROCESS_NAMES.iter().map(|s| (*s).to_string()).collect(),
                    Some(pid),
                    title_hint.filter(|s| !s.is_empty()),
                ));
                self.start_worker(cfg, transport, loaded_notice);
            }
            Err(err) => {
                self.state = CompanionConnectionState::Error(err);
            }
        }
    }

    /// Attaches to an already-running Vita3K window using the default OS window transport.
    pub fn attach_running(&mut self, cfg: Vita3kSessionConfig) {
        let title_hint = cfg.title_id.as_deref().map(normalize_vita_title_id);
        let transport = Box::new(OsWindowTransport::new(
            PROCESS_NAMES.iter().map(|s| (*s).to_string()).collect(),
            None,
            title_hint.filter(|s| !s.is_empty()),
        ));
        self.connect_with_transport(cfg, transport);
    }

    /// Connects the background worker using a caller-supplied [`CompanionTransport`] (used by tests).
    pub fn connect_with_transport(
        &mut self,
        cfg: Vita3kSessionConfig,
        transport: Box<dyn CompanionTransport>,
    ) {
        self.disconnect();
        self.start_worker(cfg, transport, None);
    }

    fn start_worker(
        &mut self,
        cfg: Vita3kSessionConfig,
        transport: Box<dyn CompanionTransport>,
        initial_loaded_msg: Option<String>,
    ) {
        let shutdown = Arc::new(AtomicBool::new(false));
        let connected = Arc::clone(&self.connected_flag);
        connected.store(false, Ordering::Release);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let worker_shutdown = Arc::clone(&shutdown);

        self.active_cfg = Some(cfg.clone());
        self.state = CompanionConnectionState::Connecting;
        self.shutdown_flag = Some(shutdown);
        self.cmd_tx = Some(cmd_tx);
        self.evt_rx = Some(evt_rx);
        self.worker = Some(thread::spawn(move || {
            run_vita3k_worker(
                cfg,
                transport,
                initial_loaded_msg,
                worker_shutdown,
                connected,
                cmd_rx,
                evt_tx,
            );
        }));
    }

    pub fn disconnect(&mut self) {
        if let Some(flag) = self.shutdown_flag.take() {
            flag.store(true, Ordering::Release);
        }
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(WorkerCmd::Shutdown);
        }
        if let Some(handle) = self.worker.take() {
            let _ = thread::Builder::new()
                .name("ogw-vita3k-reaper".to_string())
                .spawn(move || {
                    let _ = handle.join();
                });
        }
        self.connected_flag.store(false, Ordering::Release);
        self.evt_rx = None;
        self.state = CompanionConnectionState::Disconnected;
    }

    pub fn press_button(&self, button: CompanionButton, hold_ms: u64) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::PressButton {
                button,
                hold_ms: hold_ms.clamp(10, 500),
            });
        }
    }

    pub fn request_screenshot(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::RequestScreenshot);
        }
    }

    pub fn backup_savedata_to_dir(&self, dest: PathBuf) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::BackupSavedata { dest_dir: dest });
        }
    }

    pub fn restore_savedata_and_relaunch(&mut self, src: PathBuf) {
        let Some(cfg) = self.active_cfg.clone() else {
            self.state = CompanionConnectionState::Error(
                "Vita3K session is not configured; cannot restore savedata".into(),
            );
            return;
        };
        let Some(ref paths) = cfg.paths else {
            self.state = CompanionConnectionState::Error(
                "Vita3K paths are not configured; cannot restore savedata".into(),
            );
            return;
        };
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        match restore_vita3k_savedata(&src, &paths.fs_root) {
            Ok(count) => {
                let notice = format!("Restored Vita3K savedata ({count} files) & relaunched");
                if cfg.binary_path.is_some() {
                    self.launch_internal(cfg, Some(notice));
                } else {
                    self.state = CompanionConnectionState::Error(
                        "Vita3K savedata restored, but binary path is not configured for relaunch"
                            .into(),
                    );
                }
            }
            Err(err) => {
                self.state = CompanionConnectionState::Error(err);
            }
        }
    }

    pub fn poll_events(&mut self) -> Vec<CompanionEvent> {
        if let Some(ref mut child) = self.child {
            if let Ok(Some(_)) = child.try_wait() {
                self.child = None;
            }
        }
        let mut events = Vec::new();
        if let Some(ref rx) = self.evt_rx {
            while let Ok(evt) = rx.try_recv() {
                match &evt {
                    CompanionEvent::Connected {
                        emulator_version,
                        game_id,
                        game_title,
                    }
                    | CompanionEvent::MetadataUpdated {
                        emulator_version,
                        game_id,
                        game_title,
                    } => {
                        self.state = CompanionConnectionState::Connected {
                            emulator_version: emulator_version.clone(),
                            game_id: game_id.clone(),
                            game_title: game_title.clone(),
                        };
                    }
                    CompanionEvent::Disconnected => {
                        self.connected_flag.store(false, Ordering::Release);
                        self.state = CompanionConnectionState::Disconnected;
                    }
                    CompanionEvent::Error(msg) => {
                        if !self.is_connected() {
                            self.state = CompanionConnectionState::Error(msg.clone());
                        }
                    }
                    CompanionEvent::Screenshot(_)
                    | CompanionEvent::InputAck
                    | CompanionEvent::StateSaved { .. }
                    | CompanionEvent::StateLoaded { .. }
                    | CompanionEvent::GameReset => {}
                }
                events.push(evt);
            }
        }
        events
    }
}

impl Drop for Vita3kClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn run_vita3k_worker(
    cfg: Vita3kSessionConfig,
    mut transport: Box<dyn CompanionTransport>,
    initial_loaded_msg: Option<String>,
    shutdown: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    cmd_rx: Receiver<WorkerCmd>,
    evt_tx: Sender<CompanionEvent>,
) {
    let norm_title = cfg
        .title_id
        .as_deref()
        .map(normalize_vita_title_id)
        .filter(|s| !s.is_empty());

    if !transport.is_window_alive() {
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline && !shutdown.load(Ordering::Acquire) {
            if transport.is_window_alive() {
                break;
            }
            thread::sleep(Duration::from_millis(120));
        }
    }
    if shutdown.load(Ordering::Acquire) {
        let _ = evt_tx.send(CompanionEvent::Disconnected);
        return;
    }
    if !transport.is_window_alive() {
        let _ = evt_tx.send(CompanionEvent::Error(format!(
            "Vita3K window/process not detected ({})",
            transport.describe()
        )));
        return;
    }

    connected.store(true, Ordering::Release);
    let _ = evt_tx.send(CompanionEvent::Connected {
        emulator_version: Some("Vita3K".into()),
        game_id: norm_title.clone(),
        game_title: None,
    });
    if let Some(message) = initial_loaded_msg {
        let _ = evt_tx.send(CompanionEvent::StateLoaded {
            path: None,
            slot: None,
            message,
        });
    }

    let mut last_alive_check = Instant::now();
    loop {
        if shutdown.load(Ordering::Acquire) {
            break;
        }
        match cmd_rx.recv_timeout(Duration::from_millis(50)) {
            Ok(WorkerCmd::Shutdown) => break,
            Ok(WorkerCmd::PressButton { button, hold_ms }) => {
                let key = cfg.key_map.key_for(button);
                match transport.send_key_tap(key, hold_ms) {
                    Ok(()) => {
                        let _ = evt_tx.send(CompanionEvent::InputAck);
                    }
                    Err(err) => {
                        let _ = evt_tx.send(CompanionEvent::Error(err));
                    }
                }
            }
            Ok(WorkerCmd::RequestScreenshot) => {
                match capture_vita3k_frame(&cfg, transport.as_mut()) {
                    Ok(frame) => {
                        let _ = evt_tx.send(CompanionEvent::Screenshot(frame));
                    }
                    Err(err) => {
                        let _ = evt_tx.send(CompanionEvent::Error(err));
                    }
                }
            }
            Ok(WorkerCmd::BackupSavedata { dest_dir }) => {
                let res = match (&cfg.paths, &cfg.title_id) {
                    (Some(paths), Some(title_id)) => {
                        backup_vita3k_savedata(&paths.fs_root, title_id, &dest_dir)
                    }
                    _ => Err("Vita3K paths or title ID missing for savedata backup".into()),
                };
                match res {
                    Ok(count) => {
                        let _ = evt_tx.send(CompanionEvent::StateSaved {
                            path: Some(dest_dir),
                            slot: None,
                            message: format!("Backed up Vita3K savedata ({count} files)"),
                        });
                    }
                    Err(err) => {
                        let _ = evt_tx.send(CompanionEvent::Error(err));
                    }
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        if last_alive_check.elapsed() >= ALIVE_CHECK_INTERVAL {
            last_alive_check = Instant::now();
            if !transport.is_window_alive() {
                break;
            }
        }
    }

    connected.store(false, Ordering::Release);
    let _ = evt_tx.send(CompanionEvent::Disconnected);
}

fn capture_vita3k_frame(
    cfg: &Vita3kSessionConfig,
    transport: &mut dyn CompanionTransport,
) -> Result<CompanionFrame, String> {
    let raw_png = match transport.capture_window_png() {
        Ok(bytes) => bytes,
        Err(win_err) => {
            if let (Some(key), Some(paths)) = (cfg.screenshot_key, cfg.paths.as_ref()) {
                let since = SystemTime::now();
                transport
                    .send_key_tap(key, 40)
                    .map_err(|e| format!("Vita3K capture failed ({win_err}; hotkey: {e})"))?;
                wait_for_new_png_in_dir(
                    &paths.screenshots_dir,
                    true,
                    since,
                    cfg.screenshot_wait_timeout,
                )
                .map_err(|e| format!("Vita3K capture failed ({win_err}; watcher: {e})"))?
            } else {
                return Err(win_err);
            }
        }
    };
    if !is_valid_png(&raw_png) {
        return Err("Vita3K screenshot payload is not a valid PNG".into());
    }
    let decoded =
        decode_png_rgba(&raw_png).map_err(|e| format!("failed to decode Vita3K PNG: {e}"))?;
    Ok(CompanionFrame {
        png_bytes: raw_png,
        width: decoded.width,
        height: decoded.height,
        rgba: decoded.rgba,
        captured_at: Instant::now(),
        emulator: CompanionBackendKind::Vita3k,
    })
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion::transport::MockCompanionTransport;
    use ogw_gfx::encode_png_rgba;
    use std::time::UNIX_EPOCH;

    fn temp_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "ogw_vita3k_test_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn title_id_and_launch_args() {
        assert_eq!(normalize_vita_title_id("PCSG-00123"), "PCSG00123");
        assert_eq!(normalize_vita_title_id(" pcse 00456 "), "PCSE00456");

        let args =
            build_vita3k_launch_args(Some("PCSG-00123"), Some(Path::new("/tmp/config.yml")), true);
        assert_eq!(
            args,
            vec![
                "--frontend",
                "sdl",
                "-c",
                "/tmp/config.yml",
                "-r",
                "PCSG00123"
            ]
        );

        let args_no_sdl = build_vita3k_launch_args(Some("PCSG00123"), None, false);
        assert_eq!(args_no_sdl, vec!["-r", "PCSG00123"]);
    }

    #[test]
    fn config_yml_supports_both_vita_fs_path_and_legacy_pref_path() {
        let root = temp_dir("paths");

        let cfg_modern = root.join("modern.yml");
        fs::write(&cfg_modern, "vita_fs_path: \"/custom/vita_fs\"\n").unwrap();
        let paths_modern = detect_vita3k_paths(None, Some(&cfg_modern));
        assert_eq!(paths_modern.fs_root, PathBuf::from("/custom/vita_fs"));
        assert_eq!(
            paths_modern.screenshots_dir,
            PathBuf::from("/custom/vita_fs/screenshots")
        );

        let cfg_legacy = root.join("legacy.yml");
        fs::write(&cfg_legacy, "pref-path: '/legacy/vita_root'\n").unwrap();
        let paths_legacy = detect_vita3k_paths(None, Some(&cfg_legacy));
        assert_eq!(paths_legacy.fs_root, PathBuf::from("/legacy/vita_root"));

        let cfg_both = root.join("both.yml");
        fs::write(&cfg_both, "pref-path: /old/path\nvita_fs_path: /new/path\n").unwrap();
        assert_eq!(
            detect_vita3k_paths(None, Some(&cfg_both)).fs_root,
            PathBuf::from("/new/path")
        );

        // Portable folder beside binary is honored.
        let portable_dir = root.join("portable");
        fs::create_dir_all(&portable_dir).unwrap();
        let bin = root.join("Vita3K");
        fs::write(&bin, b"").unwrap();
        let portable_paths = detect_vita3k_paths(Some(&bin), None);
        assert_eq!(portable_paths.config_dir, portable_dir);
        assert_eq!(portable_paths.fs_root, portable_dir);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_vita3k_keyboard_bindings_parses_sdl_names() {
        let yaml = r#"
keyboard-button-cross: KeyA
keyboard-button-circle: KeyB
keyboard-button-square: KeyS
keyboard-button-triangle: KeyT
keyboard-button-up: ArrowUp
keyboard-button-down: Down
keyboard-button-left: Left
keyboard-button-right: Right
keyboard-button-start: Return
keyboard-button-select: RightShift
keyboard-button-l1: KeyQ
keyboard-button-r1: KeyE
"#;
        let map = parse_vita3k_keyboard_bindings(yaml);
        assert_eq!(map.key_for(CompanionButton::Cross), CompanionKey::KeyA);
        assert_eq!(map.key_for(CompanionButton::Circle), CompanionKey::KeyB);
        assert_eq!(map.key_for(CompanionButton::Square), CompanionKey::KeyS);
        assert_eq!(map.key_for(CompanionButton::Triangle), CompanionKey::KeyT);
        assert_eq!(map.key_for(CompanionButton::Up), CompanionKey::Up);
        assert_eq!(map.key_for(CompanionButton::Start), CompanionKey::Return);
        assert_eq!(map.key_for(CompanionButton::Select), CompanionKey::RShift);
        assert_eq!(map.key_for(CompanionButton::LTrigger), CompanionKey::KeyQ);
        assert_eq!(map.key_for(CompanionButton::RTrigger), CompanionKey::KeyE);
    }

    #[test]
    fn savedata_backup_and_restore_round_trip() {
        let root = temp_dir("savedata");
        let fs_root = root.join("vita_fs");
        let save_dir = fs_root.join("ux0/user/00/savedata/PCSG00123");
        let other_dir = fs_root.join("ux0/user/00/savedata/PCSG99999");
        fs::create_dir_all(&save_dir).unwrap();
        fs::create_dir_all(&other_dir).unwrap();
        fs::write(save_dir.join("savedata.dat"), b"vita_save_v1").unwrap();
        fs::write(other_dir.join("other.dat"), b"ignore").unwrap();

        let snap = root.join("snap");
        assert_eq!(
            backup_vita3k_savedata(&fs_root, "PCSG-00123", &snap).unwrap(),
            1
        );
        assert!(snap.join("00/PCSG00123/savedata.dat").is_file());
        assert!(!snap.join("00/PCSG99999").exists());

        fs::write(save_dir.join("savedata.dat"), b"modified").unwrap();
        assert_eq!(restore_vita3k_savedata(&snap, &fs_root).unwrap(), 1);
        assert_eq!(
            fs::read(save_dir.join("savedata.dat")).unwrap(),
            b"vita_save_v1"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn client_mock_transport_round_trip_and_hotkey_fallback() {
        let root = temp_dir("client");
        let fs_root = root.join("vita_fs");
        let shots_dir = fs_root.join("screenshots/PCSG00123");
        let save_dir = fs_root.join("ux0/user/00/savedata/PCSG00123");
        fs::create_dir_all(&shots_dir).unwrap();
        fs::create_dir_all(&save_dir).unwrap();
        fs::write(save_dir.join("slot0.bin"), b"slot0").unwrap();

        let png_primary = encode_png_rgba(
            2,
            2,
            &[1, 2, 3, 255, 4, 5, 6, 255, 7, 8, 9, 255, 10, 11, 12, 255],
        )
        .unwrap();
        let png_fallback = encode_png_rgba(
            2,
            2,
            &[
                90, 80, 70, 255, 60, 50, 40, 255, 30, 20, 10, 255, 255, 0, 255, 255,
            ],
        )
        .unwrap();

        let mut mock = MockCompanionTransport::new("vita3k-test");
        let log = mock.log.clone();
        mock.push_capture_response(Ok(png_primary.clone()));
        mock.push_capture_response(Err("window occluded".into()));

        let shots_hook = shots_dir.clone();
        let fallback_hook = png_fallback.clone();
        mock.tap_hook = Some(Arc::new(move |key, _hold| {
            if key == CompanionKey::F11 {
                let _ = fs::write(shots_hook.join("vita_01.png"), &fallback_hook);
            }
        }));

        let cfg = Vita3kSessionConfig {
            paths: Some(Vita3kPaths {
                config_dir: fs_root.clone(),
                config_file: fs_root.join("config.yml"),
                fs_root: fs_root.clone(),
                screenshots_dir: fs_root.join("screenshots"),
            }),
            title_id: Some("PCSG-00123".into()),
            screenshot_key: Some(CompanionKey::F11),
            screenshot_wait_timeout: Duration::from_millis(300),
            ..Default::default()
        };

        let mut client = Vita3kClient::new();
        client.connect_with_transport(cfg, Box::new(mock));

        let wait_until = Instant::now() + Duration::from_secs(3);
        while !client.is_connected() && Instant::now() < wait_until {
            let _ = client.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(client.is_connected());

        client.press_button(CompanionButton::Cross, 50);
        client.request_screenshot();
        let mut frames = Vec::new();
        let d1 = Instant::now() + Duration::from_secs(3);
        while frames.is_empty() && Instant::now() < d1 {
            for evt in client.poll_events() {
                if let CompanionEvent::Screenshot(frame) = evt {
                    frames.push(frame);
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0].png_bytes, png_primary);
        assert_eq!(frames[0].emulator, CompanionBackendKind::Vita3k);

        // Second capture triggers OS capture error -> falls back to F11 + recursive watcher.
        client.request_screenshot();
        let d2 = Instant::now() + Duration::from_secs(3);
        while frames.len() < 2 && Instant::now() < d2 {
            for evt in client.poll_events() {
                if let CompanionEvent::Screenshot(frame) = evt {
                    frames.push(frame);
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[1].png_bytes, png_fallback);

        // Backup savedata through worker.
        let backup_dest = root.join("backup");
        client.backup_savedata_to_dir(backup_dest.clone());
        let mut backed_up = false;
        let d3 = Instant::now() + Duration::from_secs(3);
        while !backed_up && Instant::now() < d3 {
            for evt in client.poll_events() {
                if matches!(evt, CompanionEvent::StateSaved { .. }) {
                    backed_up = true;
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(backed_up);
        assert_eq!(
            fs::read(backup_dest.join("00/PCSG00123/slot0.bin")).unwrap(),
            b"slot0"
        );
        assert!(log
            .taps()
            .iter()
            .any(|(k, hold)| *k == CompanionKey::KeyX && *hold == 50));

        client.disconnect();
        let _ = fs::remove_dir_all(&root);
    }
}
