//! RPCS3 (PlayStation 3 / Guyzware Gen 3.0) companion emulator backend.
//!
//! Uses non-intrusive OS window transport, RPCS3 keyboard binding discovery,
//! screenshot directory watching with window-capture fallback, `.SAVESTAT`
//! savestate orchestration, and `dev_hdd0/home/*/savedata/<TITLE_ID>*` snapshots.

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
    copy_dir_recursive, find_any_in_path, find_newest_file_matching, is_valid_png,
    normalize_title_id, parse_simple_yaml_kv, read_stable_file, restore_dir_snapshot,
    wait_for_new_png_in_dir, CompanionKey, CompanionMod, CompanionTransport, OsWindowTransport,
};
use super::{
    CompanionBackendKind, CompanionButton, CompanionConnectionState, CompanionEvent, CompanionFrame,
};

const PROCESS_NAMES: &[&str] = &["rpcs3", "RPCS3", "rpcs3.exe"];
const DEFAULT_SCREENSHOT_TIMEOUT: Duration = Duration::from_millis(1200);
const DEFAULT_SAVESTATE_TIMEOUT: Duration = Duration::from_secs(6);
const ALIVE_CHECK_INTERVAL: Duration = Duration::from_millis(600);

// ---------------------------------------------------------------------------
// Discovery & Launch Helpers
// ---------------------------------------------------------------------------

/// Attempts to locate an installed RPCS3 executable on the current platform.
pub fn detect_rpcs3_binary() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("OGW_RPCS3_BIN") {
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
            "/Applications/RPCS3.app/Contents/MacOS/rpcs3",
        )];
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join("Applications/RPCS3.app/Contents/MacOS/rpcs3"));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/rpcs3"));
        candidates.push(PathBuf::from("/usr/local/bin/rpcs3"));
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
        find_any_in_path(&["rpcs3", "RPCS3"])
    }

    #[cfg(target_os = "linux")]
    {
        if let Some(found) = find_any_in_path(&["rpcs3", "RPCS3"]) {
            return Some(found);
        }
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            let local_bin = h.join(".local/bin/rpcs3");
            if local_bin.is_file() {
                return Some(local_bin);
            }
            if let Some(appimage) = find_appimage_in_dir(&h.join("Applications"), "rpcs3") {
                return Some(appimage);
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(found) = find_any_in_path(&["rpcs3.exe"]) {
            return Some(found);
        }
        for env_key in ["LOCALAPPDATA", "ProgramFiles"] {
            if let Ok(base) = std::env::var(env_key) {
                let candidate = PathBuf::from(base).join("RPCS3").join("rpcs3.exe");
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        find_any_in_path(&["rpcs3", "RPCS3"])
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

/// Detects RPCS3's active configuration/data directory (portable dir beside binary or OS default).
pub fn detect_rpcs3_data_dir(binary_hint: Option<&Path>) -> Option<PathBuf> {
    if let Some(bin) = binary_hint {
        if let Some(parent) = bin.parent() {
            if parent.join("config.yml").is_file() || parent.join("dev_hdd0").is_dir() {
                return Some(parent.to_path_buf());
            }
        }
    }

    let mut candidates = Vec::new();
    #[cfg(target_os = "macos")]
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(home).join("Library/Application Support/rpcs3"));
    }

    #[cfg(target_os = "linux")]
    {
        if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
            if !xdg.trim().is_empty() {
                candidates.push(PathBuf::from(xdg).join("rpcs3"));
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join(".config/rpcs3"));
            candidates.push(h.join(".var/app/net.rpcs3.RPCS3/config/rpcs3"));
        }
    }

    #[cfg(target_os = "windows")]
    if let Ok(appdata) = std::env::var("APPDATA") {
        candidates.push(PathBuf::from(appdata).join("rpcs3"));
    }

    candidates.into_iter().find(|p| p.is_dir())
}

/// Strips hyphens/whitespace and uppercases a PS3 Title ID (e.g. `"BLJS-10238"` -> `"BLJS10238"`).
pub fn normalize_ps3_title_id(disc_id: &str) -> String {
    normalize_title_id(disc_id)
}

/// Resolves the best launch target passed to RPCS3 for a PS3 game.
pub fn resolve_rpcs3_launch_target(
    source_path: Option<&Path>,
    disc_id: Option<&str>,
    data_dir: Option<&Path>,
) -> Option<String> {
    if let Some(src) = source_path {
        if src.is_dir() {
            let eboot = src.join("PS3_GAME").join("USRDIR").join("EBOOT.BIN");
            if eboot.is_file() {
                return Some(eboot.to_string_lossy().into_owned());
            }
        } else if src.is_file() {
            let is_eboot = src
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("EBOOT.BIN"));
            let is_iso = src
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("iso"));
            if is_eboot || is_iso {
                return Some(src.to_string_lossy().into_owned());
            }
        }
    }

    if let Some(id) = disc_id {
        let norm = normalize_ps3_title_id(id);
        if !norm.is_empty() {
            if let Some(dir) = data_dir {
                let installed_eboot = dir
                    .join("dev_hdd0")
                    .join("game")
                    .join(&norm)
                    .join("USRDIR")
                    .join("EBOOT.BIN");
                if installed_eboot.is_file() {
                    return Some(installed_eboot.to_string_lossy().into_owned());
                }
            }
            return Some(norm);
        }
    }

    None
}

/// Builds command-line arguments for launching RPCS3 directly into a game or savestate.
pub fn build_rpcs3_launch_args(
    target: Option<&str>,
    savestate_path: Option<&Path>,
    config_path: Option<&Path>,
    no_gui: bool,
) -> Vec<String> {
    let mut args = Vec::new();
    if no_gui {
        args.push("--no-gui".into());
    }
    if let Some(cfg) = config_path {
        if !cfg.as_os_str().is_empty() {
            args.push("--config".into());
            args.push(cfg.to_string_lossy().into_owned());
        }
    }
    if let Some(state) = savestate_path {
        if !state.as_os_str().is_empty() {
            args.push("--savestate".into());
            args.push(state.to_string_lossy().into_owned());
        }
    }
    if let Some(t) = target {
        let trimmed = t.trim();
        if !trimmed.is_empty() {
            args.push(trimmed.to_string());
        }
    }
    args
}

/// Spawns RPCS3 with the given CLI arguments.
pub fn launch_rpcs3(binary: &Path, args: &[String]) -> Result<Child, String> {
    if binary.as_os_str().is_empty() {
        return Err("RPCS3 executable path is empty".into());
    }
    if !binary.is_file() {
        return Err(format!("RPCS3 executable not found: {}", binary.display()));
    }
    let mut cmd = Command::new(binary);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to launch RPCS3 ({}): {e}", binary.display()))
}

// ---------------------------------------------------------------------------
// Input Binding Discovery (`Default.yml`)
// ---------------------------------------------------------------------------

/// Keyboard mapping from the 12 [`CompanionButton`]s to RPCS3 keyboard bindings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rpcs3KeyMap {
    bindings: HashMap<CompanionButton, CompanionKey>,
}

impl Default for Rpcs3KeyMap {
    fn default() -> Self {
        Self::default_map()
    }
}

impl Rpcs3KeyMap {
    /// RPCS3 default keyboard bindings aligned with OpenGuyzware's companion contract.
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

    /// Loads keyboard bindings from `<data_dir>/input_configs/global/Default.yml` if present.
    pub fn load_from_data_dir(data_dir: &Path) -> Self {
        let path = data_dir
            .join("input_configs")
            .join("global")
            .join("Default.yml");
        fs::read_to_string(path)
            .map(|yaml| parse_rpcs3_keyboard_bindings(&yaml))
            .unwrap_or_default()
    }
}

/// Parses RPCS3 `input_configs/global/Default.yml` keyboard bindings, falling back to defaults.
pub fn parse_rpcs3_keyboard_bindings(yaml: &str) -> Rpcs3KeyMap {
    let entries = parse_simple_yaml_kv(yaml);
    let mut section_handlers: HashMap<String, String> = HashMap::new();
    for (full_key, raw_val) in &entries {
        if let Some((parent, leaf)) = full_key.rsplit_once('.') {
            if leaf.trim().eq_ignore_ascii_case("handler") {
                section_handlers.insert(parent.to_ascii_lowercase(), raw_val.to_ascii_lowercase());
            }
        } else if full_key.trim().eq_ignore_ascii_case("handler") {
            section_handlers.insert(String::new(), raw_val.to_ascii_lowercase());
        }
    }

    let mut map = Rpcs3KeyMap::default_map();
    for (full_key, raw_val) in entries {
        let lower_full = full_key.to_ascii_lowercase();
        if lower_full.contains("dualshock")
            || lower_full.contains("dualsense")
            || lower_full.contains("xinput")
            || lower_full.contains("evdev")
            || lower_full.contains("mmjoy")
            || lower_full.contains("joystick")
        {
            continue;
        }
        // Skip non-keyboard handler sections (e.g. `Player 2 Input` with `Handler: DualShock 4`).
        let mut skip = false;
        let mut prefix = lower_full.as_str();
        while let Some((parent, _)) = prefix.rsplit_once('.') {
            if let Some(handler) = section_handlers.get(parent) {
                if !handler.contains("keyboard") {
                    skip = true;
                    break;
                }
            }
            prefix = parent;
        }
        if skip {
            continue;
        }
        if let Some(root_handler) = section_handlers.get("") {
            if !root_handler.contains("keyboard") {
                continue;
            }
        }
        let leaf = full_key
            .rsplit('.')
            .next()
            .unwrap_or(&full_key)
            .trim()
            .to_ascii_lowercase();
        let button = match leaf.as_str() {
            "cross" => CompanionButton::Cross,
            "circle" => CompanionButton::Circle,
            "square" => CompanionButton::Square,
            "triangle" => CompanionButton::Triangle,
            "up" => CompanionButton::Up,
            "down" => CompanionButton::Down,
            "left" => CompanionButton::Left,
            "right" => CompanionButton::Right,
            "start" => CompanionButton::Start,
            "select" => CompanionButton::Select,
            "l1" | "ltrigger" => CompanionButton::LTrigger,
            "r1" | "rtrigger" => CompanionButton::RTrigger,
            _ => continue,
        };
        if let Some(key) = raw_val
            .split(',')
            .filter_map(CompanionKey::parse_name)
            .next()
        {
            map.set_key(button, key);
        }
    }
    map
}

// ---------------------------------------------------------------------------
// Savestate & Save-Data Helpers
// ---------------------------------------------------------------------------

/// Scans `<data_dir>/savestates/` for the newest `.SAVESTAT` / `.SAVESTAT.zst` file
/// matching `title_id` (or newest overall if `title_id` is empty).
pub fn find_latest_rpcs3_savestate(
    data_dir: &Path,
    title_id: &str,
    since: Option<SystemTime>,
) -> Option<PathBuf> {
    let states_dir = data_dir.join("savestates");
    if !states_dir.is_dir() {
        return None;
    }
    let norm_lower = normalize_ps3_title_id(title_id).to_ascii_lowercase();
    let predicate = move |p: &Path| {
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        let lower_name = name.to_ascii_lowercase();
        if !(lower_name.ends_with(".savestat") || lower_name.ends_with(".savestat.zst")) {
            return false;
        }
        if norm_lower.is_empty() {
            return true;
        }
        lower_name.contains(&norm_lower)
            || p.parent()
                .and_then(|dir| dir.file_name())
                .and_then(|n| n.to_str())
                .is_some_and(|d| d.to_ascii_lowercase().contains(&norm_lower))
    };
    find_newest_file_matching(&states_dir, true, since, &predicate).map(|(p, _)| p)
}

/// Copies matching `<data_dir>/dev_hdd0/home/*/savedata/<TITLE_ID>*` directories into
/// `<dest_dir>/<profile>/<folder>/`, returning the total number of copied files.
pub fn backup_rpcs3_savedata(
    data_dir: &Path,
    disc_id: &str,
    dest_dir: &Path,
) -> Result<usize, String> {
    let norm = normalize_ps3_title_id(disc_id);
    if norm.is_empty() {
        return Err("PS3 disc ID is empty; cannot locate RPCS3 savedata".into());
    }
    let home_dir = data_dir.join("dev_hdd0").join("home");
    if !home_dir.is_dir() {
        return Err(format!(
            "RPCS3 home directory not found: {}",
            home_dir.display()
        ));
    }
    let mut total_files = 0usize;
    let profiles = fs::read_dir(&home_dir)
        .map_err(|e| format!("failed to read {}: {e}", home_dir.display()))?;
    for profile_entry in profiles.flatten() {
        let profile_path = profile_entry.path();
        if !profile_path.is_dir() {
            continue;
        }
        let savedata_dir = profile_path.join("savedata");
        if !savedata_dir.is_dir() {
            continue;
        }
        let profile_name = profile_entry.file_name();
        let Ok(folders) = fs::read_dir(&savedata_dir) else {
            continue;
        };
        for folder_entry in folders.flatten() {
            let folder_path = folder_entry.path();
            if !folder_path.is_dir() {
                continue;
            }
            let folder_name = folder_entry.file_name();
            let upper = folder_name.to_string_lossy().to_ascii_uppercase();
            if !upper.starts_with(&norm) {
                continue;
            }
            let dst = dest_dir.join(&profile_name).join(&folder_name);
            total_files += copy_dir_recursive(&folder_path, &dst)?;
        }
    }
    Ok(total_files)
}

/// Restores `<snapshot_dir>/<profile>/<folder>/` directories back into
/// `<data_dir>/dev_hdd0/home/<profile>/savedata/<folder>/`.
pub fn restore_rpcs3_savedata(snapshot_dir: &Path, data_dir: &Path) -> Result<usize, String> {
    if !snapshot_dir.is_dir() {
        return Err(format!(
            "RPCS3 savedata snapshot directory not found: {}",
            snapshot_dir.display()
        ));
    }
    let mut total_files = 0usize;
    let profiles = fs::read_dir(snapshot_dir)
        .map_err(|e| format!("failed to read {}: {e}", snapshot_dir.display()))?;
    for profile_entry in profiles.flatten() {
        let profile_path = profile_entry.path();
        if !profile_path.is_dir() {
            continue;
        }
        let profile_name = profile_entry.file_name();
        let Ok(folders) = fs::read_dir(&profile_path) else {
            continue;
        };
        for folder_entry in folders.flatten() {
            let folder_path = folder_entry.path();
            if !folder_path.is_dir() {
                continue;
            }
            let folder_name = folder_entry.file_name();
            let target = data_dir
                .join("dev_hdd0")
                .join("home")
                .join(&profile_name)
                .join("savedata")
                .join(&folder_name);
            total_files += restore_dir_snapshot(&folder_path, &target)?;
        }
    }
    Ok(total_files)
}

// ---------------------------------------------------------------------------
// Non-Blocking Worker Client (`Rpcs3Client`)
// ---------------------------------------------------------------------------

/// Session parameters used to launch or attach to RPCS3.
#[derive(Debug, Clone)]
pub struct Rpcs3SessionConfig {
    pub binary_path: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub target: Option<String>,
    pub disc_id: Option<String>,
    pub screenshot_key: CompanionKey,
    pub screenshot_wait_timeout: Duration,
    pub savestate_wait_timeout: Duration,
    pub key_map: Rpcs3KeyMap,
    pub no_gui: bool,
}

impl Default for Rpcs3SessionConfig {
    fn default() -> Self {
        Self {
            binary_path: None,
            data_dir: None,
            config_path: None,
            target: None,
            disc_id: None,
            screenshot_key: CompanionKey::F12,
            screenshot_wait_timeout: DEFAULT_SCREENSHOT_TIMEOUT,
            savestate_wait_timeout: DEFAULT_SAVESTATE_TIMEOUT,
            key_map: Rpcs3KeyMap::default_map(),
            no_gui: true,
        }
    }
}

enum WorkerCmd {
    PressButton {
        button: CompanionButton,
        hold_ms: u64,
    },
    RequestScreenshot,
    SaveStatePath {
        path: PathBuf,
    },
    BackupSavedata {
        dest_dir: PathBuf,
    },
    Shutdown,
}

/// Non-blocking companion client driving RPCS3 via OS window transport and filesystem watchers.
pub struct Rpcs3Client {
    state: CompanionConnectionState,
    connected_flag: Arc<AtomicBool>,
    shutdown_flag: Option<Arc<AtomicBool>>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    evt_rx: Option<Receiver<CompanionEvent>>,
    worker: Option<JoinHandle<()>>,
    child: Option<Child>,
    active_cfg: Option<Rpcs3SessionConfig>,
}

impl Default for Rpcs3Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Rpcs3Client {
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

    /// Launches RPCS3 using `cfg` and attaches an OS window transport worker to the spawned PID.
    pub fn launch_and_attach(&mut self, cfg: Rpcs3SessionConfig) {
        self.launch_internal(cfg, None, None);
    }

    fn launch_internal(
        &mut self,
        cfg: Rpcs3SessionConfig,
        savestate: Option<&Path>,
        loaded_notice: Option<String>,
    ) {
        self.disconnect();
        let Some(ref bin) = cfg.binary_path else {
            self.state =
                CompanionConnectionState::Error("RPCS3 executable path is not configured".into());
            return;
        };
        let args = build_rpcs3_launch_args(
            cfg.target.as_deref(),
            savestate,
            cfg.config_path.as_deref(),
            cfg.no_gui,
        );
        match launch_rpcs3(bin, &args) {
            Ok(child) => {
                let pid = child.id();
                self.child = Some(child);
                let title_hint = cfg.disc_id.as_deref().map(normalize_ps3_title_id);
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

    /// Attaches to an already-running RPCS3 window using the default OS window transport.
    pub fn attach_running(&mut self, cfg: Rpcs3SessionConfig) {
        let title_hint = cfg.disc_id.as_deref().map(normalize_ps3_title_id);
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
        cfg: Rpcs3SessionConfig,
        transport: Box<dyn CompanionTransport>,
    ) {
        self.disconnect();
        self.start_worker(cfg, transport, None);
    }

    fn start_worker(
        &mut self,
        cfg: Rpcs3SessionConfig,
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
            run_rpcs3_worker(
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
                .name("ogw-rpcs3-reaper".to_string())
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

    pub fn save_state_to_path(&self, path: PathBuf) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::SaveStatePath { path });
        }
    }

    /// Relaunches RPCS3 with `--savestate <path>` (terminating any tracked child first).
    pub fn load_state_from_path(&mut self, path: PathBuf) {
        let Some(cfg) = self.active_cfg.clone() else {
            self.state = CompanionConnectionState::Error(
                "RPCS3 session is not configured; cannot load savestate".into(),
            );
            return;
        };
        if !path.is_file() {
            self.state = CompanionConnectionState::Error(format!(
                "RPCS3 savestate file not found: {}",
                path.display()
            ));
            return;
        }
        let abs = if path.is_absolute() {
            path
        } else if let Ok(cwd) = std::env::current_dir() {
            cwd.join(path)
        } else {
            path
        };
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let name = abs
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.SAVESTAT");
        let notice = format!("Loaded RPCS3 savestate ({name})");
        self.launch_internal(cfg, Some(&abs), Some(notice));
    }

    #[allow(dead_code)]
    pub fn backup_savedata_to_dir(&self, dest: PathBuf) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::BackupSavedata { dest_dir: dest });
        }
    }

    #[allow(dead_code)]
    pub fn restore_savedata_and_relaunch(&mut self, src: PathBuf) {
        let Some(cfg) = self.active_cfg.clone() else {
            self.state = CompanionConnectionState::Error(
                "RPCS3 session is not configured; cannot restore savedata".into(),
            );
            return;
        };
        let Some(ref data_dir) = cfg.data_dir else {
            self.state = CompanionConnectionState::Error(
                "RPCS3 data directory is not configured; cannot restore savedata".into(),
            );
            return;
        };
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        match restore_rpcs3_savedata(&src, data_dir) {
            Ok(count) => {
                let notice = format!("Restored RPCS3 savedata ({count} files) & relaunched");
                if cfg.binary_path.is_some() {
                    self.launch_internal(cfg, None, Some(notice));
                } else {
                    self.state = CompanionConnectionState::Error(
                        "Savedata restored, but RPCS3 binary path is not configured for relaunch"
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

impl Drop for Rpcs3Client {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn run_rpcs3_worker(
    cfg: Rpcs3SessionConfig,
    mut transport: Box<dyn CompanionTransport>,
    initial_loaded_msg: Option<String>,
    shutdown: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    cmd_rx: Receiver<WorkerCmd>,
    evt_tx: Sender<CompanionEvent>,
) {
    let norm_title = cfg
        .disc_id
        .as_deref()
        .map(normalize_ps3_title_id)
        .filter(|s| !s.is_empty());

    if !transport.is_window_alive() {
        // Give a freshly launched process a short grace window to appear.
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
            "RPCS3 window/process not detected ({})",
            transport.describe()
        )));
        return;
    }

    connected.store(true, Ordering::Release);
    let _ = evt_tx.send(CompanionEvent::Connected {
        emulator_version: Some("RPCS3".into()),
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
                match capture_rpcs3_frame(&cfg, transport.as_mut()) {
                    Ok(frame) => {
                        let _ = evt_tx.send(CompanionEvent::Screenshot(frame));
                    }
                    Err(err) => {
                        let _ = evt_tx.send(CompanionEvent::Error(err));
                    }
                }
            }
            Ok(WorkerCmd::SaveStatePath { path }) => {
                match save_rpcs3_state(
                    &cfg,
                    norm_title.as_deref().unwrap_or(""),
                    &path,
                    transport.as_mut(),
                ) {
                    Ok(message) => {
                        let _ = evt_tx.send(CompanionEvent::StateSaved {
                            path: Some(path),
                            slot: None,
                            message,
                        });
                    }
                    Err(err) => {
                        let _ = evt_tx.send(CompanionEvent::Error(err));
                    }
                }
            }
            Ok(WorkerCmd::BackupSavedata { dest_dir }) => {
                let res = match (&cfg.data_dir, &cfg.disc_id) {
                    (Some(data_dir), Some(disc_id)) => {
                        backup_rpcs3_savedata(data_dir, disc_id, &dest_dir)
                    }
                    _ => Err("RPCS3 data dir or disc ID missing for savedata backup".into()),
                };
                match res {
                    Ok(count) => {
                        let _ = evt_tx.send(CompanionEvent::StateSaved {
                            path: Some(dest_dir),
                            slot: None,
                            message: format!("Backed up RPCS3 savedata ({count} files)"),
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

fn capture_rpcs3_frame(
    cfg: &Rpcs3SessionConfig,
    transport: &mut dyn CompanionTransport,
) -> Result<CompanionFrame, String> {
    let mut hotkey_err = None;
    let png_bytes = if let Some(ref data_dir) = cfg.data_dir {
        let shots_dir = data_dir.join("screenshots");
        let since = SystemTime::now();
        match transport.send_key_tap(cfg.screenshot_key, 40) {
            Ok(()) => {
                wait_for_new_png_in_dir(&shots_dir, true, since, cfg.screenshot_wait_timeout).ok()
            }
            Err(err) => {
                hotkey_err = Some(err);
                None
            }
        }
    } else {
        None
    };

    let raw_png = match png_bytes {
        Some(bytes) => bytes,
        None => transport.capture_window_png().map_err(|cap_err| {
            if let Some(h_err) = hotkey_err {
                format!("RPCS3 screenshot failed ({h_err}; fallback: {cap_err})")
            } else {
                cap_err
            }
        })?,
    };
    if !is_valid_png(&raw_png) {
        return Err("RPCS3 screenshot payload is not a valid PNG".into());
    }
    let decoded =
        decode_png_rgba(&raw_png).map_err(|e| format!("failed to decode RPCS3 PNG: {e}"))?;
    Ok(CompanionFrame {
        png_bytes: raw_png,
        width: decoded.width,
        height: decoded.height,
        rgba: decoded.rgba,
        captured_at: Instant::now(),
        emulator: CompanionBackendKind::Rpcs3,
    })
}

fn save_rpcs3_state(
    cfg: &Rpcs3SessionConfig,
    title_id: &str,
    dest_path: &Path,
    transport: &mut dyn CompanionTransport,
) -> Result<String, String> {
    let Some(ref data_dir) = cfg.data_dir else {
        return Err("RPCS3 data directory not configured; cannot watch savestates/".into());
    };
    let since = SystemTime::now();
    transport.send_key_chord(&[CompanionMod::Ctrl], CompanionKey::KeyS)?;

    let deadline = Instant::now() + cfg.savestate_wait_timeout;
    let found = loop {
        if let Some(path) = find_latest_rpcs3_savestate(data_dir, title_id, Some(since)) {
            if read_stable_file(&path).is_some() {
                break path;
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for RPCS3 savestate in {}",
                data_dir.join("savestates").display()
            ));
        }
        thread::sleep(Duration::from_millis(80));
    };

    if let Some(parent) = dest_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    fs::copy(&found, dest_path).map_err(|e| {
        format!(
            "failed to copy RPCS3 savestate {} -> {}: {e}",
            found.display(),
            dest_path.display()
        )
    })?;
    let name = dest_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("state.SAVESTAT");
    Ok(format!("Saved RPCS3 savestate ({name})"))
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
            "ogw_rpcs3_test_{tag}_{}_{nanos}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn title_id_target_resolution_and_launch_args() {
        assert_eq!(normalize_ps3_title_id("BLJS-10238"), "BLJS10238");
        assert_eq!(normalize_ps3_title_id(" npjb 00412 "), "NPJB00412");

        let root = temp_dir("target");
        let disc_dir = root.join("disc");
        let eboot = disc_dir.join("PS3_GAME/USRDIR/EBOOT.BIN");
        fs::create_dir_all(eboot.parent().unwrap()).unwrap();
        fs::write(&eboot, b"EBOOT").unwrap();
        assert_eq!(
            resolve_rpcs3_launch_target(Some(&disc_dir), Some("BLJS-10238"), None),
            Some(eboot.to_string_lossy().into_owned())
        );

        let iso = root.join("game.iso");
        fs::write(&iso, b"ISO").unwrap();
        assert_eq!(
            resolve_rpcs3_launch_target(Some(&iso), None, None),
            Some(iso.to_string_lossy().into_owned())
        );

        let data_dir = root.join("rpcs3_data");
        let installed = data_dir.join("dev_hdd0/game/NPJB00412/USRDIR/EBOOT.BIN");
        fs::create_dir_all(installed.parent().unwrap()).unwrap();
        fs::write(&installed, b"EBOOT").unwrap();
        assert_eq!(
            resolve_rpcs3_launch_target(None, Some("NPJB-00412"), Some(&data_dir)),
            Some(installed.to_string_lossy().into_owned())
        );

        let args = build_rpcs3_launch_args(
            Some("/games/EBOOT.BIN"),
            Some(Path::new("/tmp/s.SAVESTAT")),
            Some(Path::new("/tmp/custom.yml")),
            true,
        );
        assert_eq!(
            args,
            vec![
                "--no-gui",
                "--config",
                "/tmp/custom.yml",
                "--savestate",
                "/tmp/s.SAVESTAT",
                "/games/EBOOT.BIN",
            ]
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn data_dir_prefers_portable_beside_binary() {
        let root = temp_dir("portable");
        let bin = root.join("rpcs3.exe");
        fs::write(&bin, b"").unwrap();
        fs::write(root.join("config.yml"), b"Core:\n").unwrap();
        assert_eq!(detect_rpcs3_data_dir(Some(&bin)), Some(root.clone()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parse_rpcs3_default_yml_keyboard_bindings() {
        let yaml = r#"
Player 1 Input:
  Handler: Keyboard
  Config:
    Cross: K
    Circle: L
    Square: J
    Triangle: I
    Start: Space
    Select: Backspace
    L1: A
    R1: D
    Up: W
    Down: S
    Left: Q
    Right: E
Player 2 Input:
  Handler: DualShock 4
  Config:
    Cross: Z
"#;
        let map = parse_rpcs3_keyboard_bindings(yaml);
        assert_eq!(map.key_for(CompanionButton::Cross), CompanionKey::KeyK);
        assert_eq!(map.key_for(CompanionButton::Circle), CompanionKey::KeyL);
        assert_eq!(map.key_for(CompanionButton::Square), CompanionKey::KeyJ);
        assert_eq!(map.key_for(CompanionButton::Triangle), CompanionKey::KeyI);
        assert_eq!(map.key_for(CompanionButton::Start), CompanionKey::Space);
        assert_eq!(
            map.key_for(CompanionButton::Select),
            CompanionKey::Backspace
        );
        assert_eq!(map.key_for(CompanionButton::LTrigger), CompanionKey::KeyA);
        assert_eq!(map.key_for(CompanionButton::RTrigger), CompanionKey::KeyD);
        assert_eq!(map.key_for(CompanionButton::Up), CompanionKey::KeyW);
        assert_eq!(map.key_for(CompanionButton::Down), CompanionKey::KeyS);
        assert_eq!(map.key_for(CompanionButton::Left), CompanionKey::KeyQ);
        assert_eq!(map.key_for(CompanionButton::Right), CompanionKey::KeyE);
    }

    #[test]
    fn savedata_backup_and_restore_round_trip() {
        let root = temp_dir("savedata");
        let data_dir = root.join("rpcs3");
        let save_a = data_dir.join("dev_hdd0/home/00000001/savedata/BLJS10238-SAVE00");
        let other = data_dir.join("dev_hdd0/home/00000001/savedata/NPJB99999-OTHER");
        fs::create_dir_all(&save_a).unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(save_a.join("PARAM.SFO"), b"sfo_v1").unwrap();
        fs::write(save_a.join("USRDATA.BIN"), b"slot_v1").unwrap();
        fs::write(other.join("OTHER.BIN"), b"ignore").unwrap();

        let backup_dir = root.join("backup");
        assert_eq!(
            backup_rpcs3_savedata(&data_dir, "BLJS-10238", &backup_dir).unwrap(),
            2
        );
        assert!(backup_dir
            .join("00000001/BLJS10238-SAVE00/PARAM.SFO")
            .is_file());
        assert!(!backup_dir.join("00000001/NPJB99999-OTHER").exists());

        fs::write(save_a.join("USRDATA.BIN"), b"corrupted").unwrap();
        assert_eq!(restore_rpcs3_savedata(&backup_dir, &data_dir).unwrap(), 2);
        assert_eq!(fs::read(save_a.join("USRDATA.BIN")).unwrap(), b"slot_v1");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn client_mock_transport_button_screenshot_fallback_and_savestate() {
        let root = temp_dir("client");
        let data_dir = root.join("rpcs3");
        let shots_dir = data_dir.join("screenshots");
        let states_dir = data_dir.join("savestates");
        fs::create_dir_all(&shots_dir).unwrap();
        fs::create_dir_all(&states_dir).unwrap();

        let png_a = encode_png_rgba(
            2,
            2,
            &[
                255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 255, 255,
            ],
        )
        .unwrap();
        let png_b = encode_png_rgba(
            2,
            2,
            &[
                10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255, 100, 110, 120, 255,
            ],
        )
        .unwrap();

        let mut mock = MockCompanionTransport::new("rpcs3-test");
        let log = mock.log.clone();
        mock.push_capture_response(Ok(png_b.clone()));

        let shots_hook = shots_dir.clone();
        let png_a_hook = png_a.clone();
        let write_shot = Arc::new(AtomicBool::new(true));
        let write_shot_hook = Arc::clone(&write_shot);
        mock.tap_hook = Some(Arc::new(move |key, _hold| {
            if key == CompanionKey::F12 && write_shot_hook.load(Ordering::Acquire) {
                let _ = fs::write(shots_hook.join("shot_01.png"), &png_a_hook);
            }
        }));

        let states_hook = states_dir.clone();
        mock.chord_hook = Some(Arc::new(move |mods, key| {
            if mods == [CompanionMod::Ctrl] && key == CompanionKey::KeyS {
                let _ = fs::write(states_hook.join("BLJS10238.SAVESTAT.zst"), b"ZSTSTATE");
            }
        }));

        let cfg = Rpcs3SessionConfig {
            data_dir: Some(data_dir.clone()),
            disc_id: Some("BLJS-10238".into()),
            screenshot_wait_timeout: Duration::from_millis(250),
            savestate_wait_timeout: Duration::from_secs(2),
            ..Default::default()
        };

        let mut client = Rpcs3Client::new();
        client.connect_with_transport(cfg, Box::new(mock));

        let wait_until = Instant::now() + Duration::from_secs(3);
        while !client.is_connected() && Instant::now() < wait_until {
            let _ = client.poll_events();
            thread::sleep(Duration::from_millis(10));
        }
        assert!(client.is_connected());

        // 1. Button tap uses RPCS3 default binding (Circle -> C).
        client.press_button(CompanionButton::Circle, 45);
        // 2. Screenshot #1 watches screenshots/ directory after F12 tap.
        client.request_screenshot();
        let mut shots = Vec::new();
        let deadline = Instant::now() + Duration::from_secs(3);
        while shots.is_empty() && Instant::now() < deadline {
            for evt in client.poll_events() {
                if let CompanionEvent::Screenshot(frame) = evt {
                    shots.push(frame);
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(shots.len(), 1);
        assert_eq!(shots[0].png_bytes, png_a);
        assert_eq!(shots[0].emulator, CompanionBackendKind::Rpcs3);

        // 3. Screenshot #2 falls back to transport.capture_window_png() when no new file arrives.
        thread::sleep(Duration::from_millis(25));
        write_shot.store(false, Ordering::Release);
        client.request_screenshot();
        let deadline2 = Instant::now() + Duration::from_secs(3);
        while shots.len() < 2 && Instant::now() < deadline2 {
            for evt in client.poll_events() {
                if let CompanionEvent::Screenshot(frame) = evt {
                    shots.push(frame);
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(shots.len(), 2);
        assert_eq!(shots[1].png_bytes, png_b);

        // 4. Save state triggers Ctrl+S and copies the newest matching .SAVESTAT.zst.
        let saved_dest = root.join("bookmarks/test.SAVESTAT");
        client.save_state_to_path(saved_dest.clone());
        let mut saved_ok = false;
        let deadline3 = Instant::now() + Duration::from_secs(3);
        while !saved_ok && Instant::now() < deadline3 {
            for evt in client.poll_events() {
                if matches!(evt, CompanionEvent::StateSaved { .. }) {
                    saved_ok = true;
                }
            }
            thread::sleep(Duration::from_millis(15));
        }
        assert!(saved_ok);
        assert_eq!(fs::read(&saved_dest).unwrap(), b"ZSTSTATE");

        assert!(log
            .taps()
            .iter()
            .any(|(k, hold)| *k == CompanionKey::KeyC && *hold == 45));
        assert!(log
            .chords()
            .iter()
            .any(|(m, k)| *m == vec![CompanionMod::Ctrl] && *k == CompanionKey::KeyS));

        client.disconnect();
        let _ = fs::remove_dir_all(&root);
    }
}
