//! Cross-platform OS window, input, screenshot, YAML, and save-data snapshot helpers
//! shared by non-WebSocket companion emulator backends (RPCS3, Vita3K).
//!
//! Pure Rust standard library implementation — zero external crates.

use std::collections::VecDeque;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

/// PNG magic signature bytes.
pub const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

/// Cross-platform logical key codes used by companion emulator backends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum CompanionKey {
    KeyA,
    KeyB,
    KeyC,
    KeyD,
    KeyE,
    KeyF,
    KeyG,
    KeyH,
    KeyI,
    KeyJ,
    KeyK,
    KeyL,
    KeyM,
    KeyN,
    KeyO,
    KeyP,
    KeyQ,
    KeyR,
    KeyS,
    KeyT,
    KeyU,
    KeyV,
    KeyW,
    KeyX,
    KeyY,
    KeyZ,
    Return,
    RShift,
    LShift,
    Up,
    Down,
    Left,
    Right,
    Space,
    Escape,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Tab,
    Backspace,
}

impl CompanionKey {
    /// Parses common SDL, RPCS3, Vita3K, and human-readable key names into a [`CompanionKey`].
    pub fn parse_name(raw: &str) -> Option<Self> {
        let trimmed = raw.trim().trim_matches('"').trim_matches('\'');
        if trimmed.is_empty() {
            return None;
        }
        let mut norm = String::with_capacity(trimmed.len());
        for ch in trimmed.chars() {
            if ch.is_ascii_alphanumeric() {
                norm.push(ch.to_ascii_lowercase());
            }
        }
        let stripped = norm.strip_prefix("key").unwrap_or(&norm);
        if stripped.len() == 1 {
            return match stripped.as_bytes()[0] {
                b'a' => Some(Self::KeyA),
                b'b' => Some(Self::KeyB),
                b'c' => Some(Self::KeyC),
                b'd' => Some(Self::KeyD),
                b'e' => Some(Self::KeyE),
                b'f' => Some(Self::KeyF),
                b'g' => Some(Self::KeyG),
                b'h' => Some(Self::KeyH),
                b'i' => Some(Self::KeyI),
                b'j' => Some(Self::KeyJ),
                b'k' => Some(Self::KeyK),
                b'l' => Some(Self::KeyL),
                b'm' => Some(Self::KeyM),
                b'n' => Some(Self::KeyN),
                b'o' => Some(Self::KeyO),
                b'p' => Some(Self::KeyP),
                b'q' => Some(Self::KeyQ),
                b'r' => Some(Self::KeyR),
                b's' => Some(Self::KeyS),
                b't' => Some(Self::KeyT),
                b'u' => Some(Self::KeyU),
                b'v' => Some(Self::KeyV),
                b'w' => Some(Self::KeyW),
                b'x' => Some(Self::KeyX),
                b'y' => Some(Self::KeyY),
                b'z' => Some(Self::KeyZ),
                _ => None,
            };
        }
        match norm.as_str() {
            "return" | "enter" | "keypadenter" | "kpenter" => Some(Self::Return),
            "rshift" | "rightshift" | "shiftr" | "shiftright" => Some(Self::RShift),
            "lshift" | "leftshift" | "shiftl" | "shiftleft" | "shift" => Some(Self::LShift),
            "up" | "arrowup" | "keyup" => Some(Self::Up),
            "down" | "arrowdown" | "keydown" => Some(Self::Down),
            "left" | "arrowleft" | "keyleft" => Some(Self::Left),
            "right" | "arrowright" | "keyright" => Some(Self::Right),
            "space" | "spacebar" | "keyspace" => Some(Self::Space),
            "escape" | "esc" | "keyescape" => Some(Self::Escape),
            "tab" | "keytab" => Some(Self::Tab),
            "backspace" | "bksp" | "keybackspace" => Some(Self::Backspace),
            "f1" => Some(Self::F1),
            "f2" => Some(Self::F2),
            "f3" => Some(Self::F3),
            "f4" => Some(Self::F4),
            "f5" => Some(Self::F5),
            "f6" => Some(Self::F6),
            "f7" => Some(Self::F7),
            "f8" => Some(Self::F8),
            "f9" => Some(Self::F9),
            "f10" => Some(Self::F10),
            "f11" => Some(Self::F11),
            "f12" => Some(Self::F12),
            _ => None,
        }
    }

    /// Returns a concise display label for UI controls.
    #[allow(dead_code)]
    pub fn label(self) -> &'static str {
        match self {
            Self::KeyA => "A",
            Self::KeyB => "B",
            Self::KeyC => "C",
            Self::KeyD => "D",
            Self::KeyE => "E",
            Self::KeyF => "F",
            Self::KeyG => "G",
            Self::KeyH => "H",
            Self::KeyI => "I",
            Self::KeyJ => "J",
            Self::KeyK => "K",
            Self::KeyL => "L",
            Self::KeyM => "M",
            Self::KeyN => "N",
            Self::KeyO => "O",
            Self::KeyP => "P",
            Self::KeyQ => "Q",
            Self::KeyR => "R",
            Self::KeyS => "S",
            Self::KeyT => "T",
            Self::KeyU => "U",
            Self::KeyV => "V",
            Self::KeyW => "W",
            Self::KeyX => "X",
            Self::KeyY => "Y",
            Self::KeyZ => "Z",
            Self::Return => "Return",
            Self::RShift => "RShift",
            Self::LShift => "LShift",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Space => "Space",
            Self::Escape => "Escape",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::Tab => "Tab",
            Self::Backspace => "Backspace",
        }
    }

    /// Layout-independent ANSI macOS virtual key code (`HIToolbox/Events.h`).
    #[cfg(any(target_os = "macos", test))]
    pub fn macos_key_code(self) -> u16 {
        match self {
            Self::KeyA => 0,
            Self::KeyS => 1,
            Self::KeyD => 2,
            Self::KeyF => 3,
            Self::KeyH => 4,
            Self::KeyG => 5,
            Self::KeyZ => 6,
            Self::KeyX => 7,
            Self::KeyC => 8,
            Self::KeyV => 9,
            Self::KeyB => 11,
            Self::KeyQ => 12,
            Self::KeyW => 13,
            Self::KeyE => 14,
            Self::KeyR => 15,
            Self::KeyY => 16,
            Self::KeyT => 17,
            Self::KeyO => 31,
            Self::KeyU => 32,
            Self::KeyI => 34,
            Self::KeyP => 35,
            Self::Return => 36,
            Self::KeyL => 37,
            Self::KeyJ => 38,
            Self::KeyK => 40,
            Self::KeyN => 45,
            Self::KeyM => 46,
            Self::Tab => 48,
            Self::Space => 49,
            Self::Backspace => 51,
            Self::Escape => 53,
            Self::LShift => 56,
            Self::RShift => 60,
            Self::F1 => 122,
            Self::F2 => 120,
            Self::F3 => 99,
            Self::F4 => 118,
            Self::F5 => 96,
            Self::F6 => 97,
            Self::F7 => 98,
            Self::F8 => 100,
            Self::F9 => 101,
            Self::F10 => 109,
            Self::F11 => 103,
            Self::F12 => 111,
            Self::Left => 123,
            Self::Right => 124,
            Self::Down => 125,
            Self::Up => 126,
        }
    }

    /// X11 keysym name accepted by `xdotool` and `wtype`.
    #[cfg(any(target_os = "linux", test))]
    pub fn x11_keysym(self) -> &'static str {
        match self {
            Self::KeyA => "a",
            Self::KeyB => "b",
            Self::KeyC => "c",
            Self::KeyD => "d",
            Self::KeyE => "e",
            Self::KeyF => "f",
            Self::KeyG => "g",
            Self::KeyH => "h",
            Self::KeyI => "i",
            Self::KeyJ => "j",
            Self::KeyK => "k",
            Self::KeyL => "l",
            Self::KeyM => "m",
            Self::KeyN => "n",
            Self::KeyO => "o",
            Self::KeyP => "p",
            Self::KeyQ => "q",
            Self::KeyR => "r",
            Self::KeyS => "s",
            Self::KeyT => "t",
            Self::KeyU => "u",
            Self::KeyV => "v",
            Self::KeyW => "w",
            Self::KeyX => "x",
            Self::KeyY => "y",
            Self::KeyZ => "z",
            Self::Return => "Return",
            Self::RShift => "Shift_R",
            Self::LShift => "Shift_L",
            Self::Up => "Up",
            Self::Down => "Down",
            Self::Left => "Left",
            Self::Right => "Right",
            Self::Space => "space",
            Self::Escape => "Escape",
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::Tab => "Tab",
            Self::Backspace => "BackSpace",
        }
    }

    /// Win32 virtual key code (`VK_*`).
    #[cfg(any(target_os = "windows", test))]
    pub fn windows_vk(self) -> u16 {
        match self {
            Self::KeyA => 0x41,
            Self::KeyB => 0x42,
            Self::KeyC => 0x43,
            Self::KeyD => 0x44,
            Self::KeyE => 0x45,
            Self::KeyF => 0x46,
            Self::KeyG => 0x47,
            Self::KeyH => 0x48,
            Self::KeyI => 0x49,
            Self::KeyJ => 0x4A,
            Self::KeyK => 0x4B,
            Self::KeyL => 0x4C,
            Self::KeyM => 0x4D,
            Self::KeyN => 0x4E,
            Self::KeyO => 0x4F,
            Self::KeyP => 0x50,
            Self::KeyQ => 0x51,
            Self::KeyR => 0x52,
            Self::KeyS => 0x53,
            Self::KeyT => 0x54,
            Self::KeyU => 0x55,
            Self::KeyV => 0x56,
            Self::KeyW => 0x57,
            Self::KeyX => 0x58,
            Self::KeyY => 0x59,
            Self::KeyZ => 0x5A,
            Self::Return => 0x0D,
            Self::LShift => 0xA0,
            Self::RShift => 0xA1,
            Self::Up => 0x26,
            Self::Down => 0x28,
            Self::Left => 0x25,
            Self::Right => 0x27,
            Self::Space => 0x20,
            Self::Escape => 0x1B,
            Self::F1 => 0x70,
            Self::F2 => 0x71,
            Self::F3 => 0x72,
            Self::F4 => 0x73,
            Self::F5 => 0x74,
            Self::F6 => 0x75,
            Self::F7 => 0x76,
            Self::F8 => 0x77,
            Self::F9 => 0x78,
            Self::F10 => 0x79,
            Self::F11 => 0x7A,
            Self::F12 => 0x7B,
            Self::Tab => 0x09,
            Self::Backspace => 0x08,
        }
    }
}

/// Modifier keys for shortcut chords (e.g. `Ctrl+S` savestate trigger).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(dead_code)]
pub enum CompanionMod {
    Ctrl,
    Shift,
    Alt,
    Super,
}

/// Abstract OS window / input / screenshot transport for companion emulators.
#[allow(dead_code)]
pub trait CompanionTransport: Send {
    fn is_window_alive(&self) -> bool;
    fn send_key_tap(&mut self, key: CompanionKey, hold_ms: u64) -> Result<(), String>;
    fn send_key_chord(&mut self, mods: &[CompanionMod], key: CompanionKey) -> Result<(), String>;
    fn capture_window_png(&mut self) -> Result<Vec<u8>, String>;
    fn describe(&self) -> String;
}

/// Default zero-dependency OS window transport targeting an emulator process.
#[derive(Debug, Clone)]
pub struct OsWindowTransport {
    process_names: Vec<String>,
    pid: Option<u32>,
    window_title_hint: Option<String>,
}

impl OsWindowTransport {
    pub fn new(
        process_names: Vec<String>,
        pid: Option<u32>,
        window_title_hint: Option<String>,
    ) -> Self {
        Self {
            process_names,
            pid,
            window_title_hint,
        }
    }

    #[allow(dead_code)]
    pub fn pid(&self) -> Option<u32> {
        self.pid
    }

    #[allow(dead_code)]
    pub fn process_names(&self) -> &[String] {
        &self.process_names
    }

    #[allow(dead_code)]
    pub fn window_title_hint(&self) -> Option<&str> {
        self.window_title_hint.as_deref()
    }
}

impl CompanionTransport for OsWindowTransport {
    fn is_window_alive(&self) -> bool {
        os_is_window_alive(self.pid, &self.process_names)
    }

    fn send_key_tap(&mut self, key: CompanionKey, hold_ms: u64) -> Result<(), String> {
        os_send_key_tap(
            self.pid,
            &self.process_names,
            self.window_title_hint.as_deref(),
            key,
            hold_ms,
        )
    }

    fn send_key_chord(&mut self, mods: &[CompanionMod], key: CompanionKey) -> Result<(), String> {
        os_send_key_chord(
            self.pid,
            &self.process_names,
            self.window_title_hint.as_deref(),
            mods,
            key,
        )
    }

    fn capture_window_png(&mut self) -> Result<Vec<u8>, String> {
        os_capture_window_png(
            self.pid,
            &self.process_names,
            self.window_title_hint.as_deref(),
        )
    }

    fn describe(&self) -> String {
        let mut parts = Vec::new();
        if let Some(pid) = self.pid {
            parts.push(format!("pid={pid}"));
        }
        if !self.process_names.is_empty() {
            parts.push(format!("proc={}", self.process_names.join("/")));
        }
        if let Some(ref hint) = self.window_title_hint {
            parts.push(format!("title~\"{hint}\""));
        }
        format!("OsWindowTransport({})", parts.join(", "))
    }
}

// ---------------------------------------------------------------------------
// Per-OS Transport Implementations
// ---------------------------------------------------------------------------

#[cfg(unix)]
fn os_is_window_alive(pid: Option<u32>, process_names: &[String]) -> bool {
    use std::process::{Command, Stdio};

    if let Some(p) = pid {
        if p == 0 {
            return false;
        }
        if Command::new("kill")
            .args(["-0", &p.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return true;
        }
    }
    for name in process_names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        if Command::new("pgrep")
            .args(["-xi", trimmed])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            return true;
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn os_is_window_alive(pid: Option<u32>, process_names: &[String]) -> bool {
    use std::process::Command;

    if let Some(p) = pid {
        if p == 0 {
            return false;
        }
        if let Ok(out) = Command::new("tasklist")
            .args(["/FI", &format!("PID eq {p}"), "/NH", "/FO", "CSV"])
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout);
            if text.contains(&format!("\"{p}\"")) {
                return true;
            }
        }
    }
    for name in process_names {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            continue;
        }
        let image = if trimmed.to_ascii_lowercase().ends_with(".exe") {
            trimmed.to_string()
        } else {
            format!("{trimmed}.exe")
        };
        if let Ok(out) = Command::new("tasklist")
            .args(["/FI", &format!("IMAGENAME eq {image}"), "/NH", "/FO", "CSV"])
            .output()
        {
            let text = String::from_utf8_lossy(&out.stdout).to_ascii_lowercase();
            if text.contains(&image.to_ascii_lowercase()) {
                return true;
            }
        }
    }
    false
}

#[cfg(not(any(unix, target_os = "windows")))]
fn os_is_window_alive(_pid: Option<u32>, _process_names: &[String]) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn macos_format_accessibility_error(stderr: &str) -> String {
    let lower = stderr.to_ascii_lowercase();
    if lower.contains("-1719")
        || lower.contains("-25211")
        || lower.contains("assistive")
        || lower.contains("not allowed to send keystrokes")
        || lower.contains("accessibility")
    {
        format!(
            "macOS Accessibility permission denied. Grant permission in System Settings -> \
             Privacy & Security -> Accessibility for this app/terminal. Details: {}",
            stderr.trim()
        )
    } else {
        format!("macOS input delivery failed: {}", stderr.trim())
    }
}

#[cfg(target_os = "macos")]
fn macos_find_target_proc_script() -> &'static str {
    r#"
set targetProc to missing value
if targetPid > 0 then
    try
        set matches to (every process whose unix id is targetPid)
        if (count of matches) > 0 then set targetProc to item 1 of matches
    end try
end if
if targetProc is missing value then
    repeat with pName in procNames
        set pStr to contents of pName
        if pStr is not "" then
            try
                set matches to (every process whose name is pStr)
                if (count of matches) > 0 then
                    set targetProc to item 1 of matches
                    exit repeat
                end if
            end try
        end if
    end repeat
end if
if targetProc is missing value then error "Target emulator process is not running."
set frontmost of targetProc to true
"#
}

#[cfg(target_os = "macos")]
fn os_send_key_tap(
    pid: Option<u32>,
    process_names: &[String],
    _window_title_hint: Option<&str>,
    key: CompanionKey,
    hold_ms: u64,
) -> Result<(), String> {
    use std::process::Command;

    let hold_secs = (hold_ms.clamp(10, 1000) as f64) / 1000.0;
    let script = format!(
        r#"on run argv
    set targetPid to (item 1 of argv) as integer
    set keyCode to (item 2 of argv) as integer
    set holdSecs to (item 3 of argv) as real
    set procNames to items 4 thru -1 of argv
    tell application "System Events"
        {}
        key down keyCode
        delay holdSecs
        key up keyCode
    end tell
end run"#,
        macos_find_target_proc_script()
    );

    let mut cmd = Command::new("osascript");
    cmd.args([
        "-e",
        &script,
        "--",
        &pid.unwrap_or(0).to_string(),
        &key.macos_key_code().to_string(),
        &format!("{hold_secs:.3}"),
    ]);
    if process_names.is_empty() {
        cmd.arg("");
    } else {
        for name in process_names {
            cmd.arg(name);
        }
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke osascript: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(macos_format_accessibility_error(&String::from_utf8_lossy(
            &output.stderr,
        )))
    }
}

#[cfg(target_os = "macos")]
fn os_send_key_chord(
    pid: Option<u32>,
    process_names: &[String],
    _window_title_hint: Option<&str>,
    mods: &[CompanionMod],
    key: CompanionKey,
) -> Result<(), String> {
    use std::process::Command;

    let mut mod_list = Vec::new();
    for m in mods {
        let token = match m {
            CompanionMod::Ctrl => "control down",
            CompanionMod::Shift => "shift down",
            CompanionMod::Alt => "option down",
            CompanionMod::Super => "command down",
        };
        mod_list.push(token);
    }
    let key_stmt = if mod_list.is_empty() {
        "key code keyCode".to_string()
    } else {
        format!("key code keyCode using {{{}}}", mod_list.join(", "))
    };
    let script = format!(
        r#"on run argv
    set targetPid to (item 1 of argv) as integer
    set keyCode to (item 2 of argv) as integer
    set procNames to items 3 thru -1 of argv
    tell application "System Events"
        {}
        {key_stmt}
    end tell
end run"#,
        macos_find_target_proc_script()
    );

    let mut cmd = Command::new("osascript");
    cmd.args([
        "-e",
        &script,
        "--",
        &pid.unwrap_or(0).to_string(),
        &key.macos_key_code().to_string(),
    ]);
    if process_names.is_empty() {
        cmd.arg("");
    } else {
        for name in process_names {
            cmd.arg(name);
        }
    }
    let output = cmd
        .output()
        .map_err(|e| format!("failed to invoke osascript: {e}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(macos_format_accessibility_error(&String::from_utf8_lossy(
            &output.stderr,
        )))
    }
}

#[cfg(target_os = "macos")]
fn macos_resolve_cg_window_id(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
) -> Option<u64> {
    use std::process::Command;

    // Strategy 1: python3 + PyObjC Quartz (`CGWindowListCopyWindowInfo`)
    let py_script = r#"
import sys
try:
    import Quartz
except Exception:
    sys.exit(2)
target_pid = int(sys.argv[1])
title_hint = sys.argv[2].lower()
names = [n.lower() for n in sys.argv[3:] if n]
opts = Quartz.kCGWindowListOptionOnScreenOnly | Quartz.kCGWindowListExcludeDesktopElements
wins = Quartz.CGWindowListCopyWindowInfo(opts, Quartz.kCGNullWindowID) or []
best = None
for w in wins:
    if w.get('kCGWindowLayer', 0) != 0:
        continue
    bounds = w.get('kCGWindowBounds') or {}
    area = float(bounds.get('Width', 0)) * float(bounds.get('Height', 0))
    if area < 10000:
        continue
    wpid = int(w.get('kCGWindowOwnerPID', -1))
    owner = str(w.get('kCGWindowOwnerName', '')).lower()
    wname = str(w.get('kCGWindowName', '')).lower()
    matched = False
    if target_pid > 0 and wpid == target_pid:
        matched = True
    elif names and any(n == owner or n in owner for n in names):
        matched = True
    elif title_hint and title_hint in wname:
        matched = True
    if not matched:
        continue
    wid = int(w.get('kCGWindowNumber', 0))
    score = area + (1e12 if title_hint and title_hint in wname else 0.0)
    if best is None or score > best[0]:
        best = (score, wid)
if best is None:
    sys.exit(1)
print(best[1])
"#;
    let mut py_cmd = Command::new("python3");
    py_cmd.args([
        "-c",
        py_script,
        &pid.unwrap_or(0).to_string(),
        window_title_hint.unwrap_or(""),
    ]);
    for name in process_names {
        py_cmd.arg(name);
    }
    if let Ok(out) = py_cmd.output() {
        if out.status.success() {
            if let Ok(id) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
                if id > 0 {
                    return Some(id);
                }
            }
        }
    }

    // Strategy 2: AppleScript window id fallback (works for Cocoa windows)
    let as_script = format!(
        r#"on run argv
    set targetPid to (item 1 of argv) as integer
    set procNames to items 2 thru -1 of argv
    tell application "System Events"
        {}
        set wId to id of window 1 of targetProc
        return wId as text
    end tell
end run"#,
        macos_find_target_proc_script()
    );
    let mut as_cmd = Command::new("osascript");
    as_cmd.args(["-e", &as_script, "--", &pid.unwrap_or(0).to_string()]);
    if process_names.is_empty() {
        as_cmd.arg("");
    } else {
        for name in process_names {
            as_cmd.arg(name);
        }
    }
    if let Ok(out) = as_cmd.output() {
        if out.status.success() {
            if let Ok(id) = String::from_utf8_lossy(&out.stdout).trim().parse::<u64>() {
                if id > 0 {
                    return Some(id);
                }
            }
        }
    }

    None
}

#[cfg(target_os = "macos")]
fn os_capture_window_png(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
) -> Result<Vec<u8>, String> {
    use std::process::Command;

    let Some(wid) = macos_resolve_cg_window_id(pid, process_names, window_title_hint) else {
        return Err(
            "could not resolve macOS window ID for companion emulator (ensure the game window \
             is visible and on-screen; Python PyObjC Quartz or Screen Recording access may be required)"
                .into(),
        );
    };

    let tmp_path = temp_capture_path("ogw_companion_cap");
    let output = Command::new("screencapture")
        .args([
            "-x",
            "-o",
            "-l",
            &wid.to_string(),
            &tmp_path.to_string_lossy(),
        ])
        .output()
        .map_err(|e| format!("failed to run screencapture: {e}"))?;
    let bytes = fs::read(&tmp_path).ok();
    let _ = fs::remove_file(&tmp_path);

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "screencapture failed (check System Settings -> Privacy & Security -> Screen Recording): {}",
            stderr.trim()
        ));
    }
    let Some(png) = bytes.filter(|b| is_valid_png(b)) else {
        return Err(
            "screencapture produced empty/invalid PNG (grant Screen Recording permission in \
             System Settings -> Privacy & Security -> Screen Recording)"
                .into(),
        );
    };
    Ok(png)
}

#[cfg(target_os = "linux")]
fn linux_is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
        || std::env::var("XDG_SESSION_TYPE").is_ok_and(|v| v.eq_ignore_ascii_case("wayland"))
}

#[cfg(target_os = "linux")]
fn linux_find_x11_window(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
) -> Option<String> {
    use std::process::Command;

    if let Some(p) = pid {
        if let Ok(out) = Command::new("xdotool")
            .args(["search", "--onlyvisible", "--pid", &p.to_string()])
            .output()
        {
            if out.status.success() {
                if let Some(wid) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .find(|l| !l.trim().is_empty())
                {
                    return Some(wid.trim().to_string());
                }
            }
        }
    }
    if let Some(hint) = window_title_hint {
        if !hint.trim().is_empty() {
            if let Ok(out) = Command::new("xdotool")
                .args(["search", "--onlyvisible", "--name", hint.trim()])
                .output()
            {
                if out.status.success() {
                    if let Some(wid) = String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .find(|l| !l.trim().is_empty())
                    {
                        return Some(wid.trim().to_string());
                    }
                }
            }
        }
    }
    for name in process_names {
        if name.trim().is_empty() {
            continue;
        }
        if let Ok(out) = Command::new("xdotool")
            .args(["search", "--onlyvisible", "--class", name.trim()])
            .output()
        {
            if out.status.success() {
                if let Some(wid) = String::from_utf8_lossy(&out.stdout)
                    .lines()
                    .find(|l| !l.trim().is_empty())
                {
                    return Some(wid.trim().to_string());
                }
            }
        }
    }
    None
}

#[cfg(target_os = "linux")]
fn linux_mod_x11_name(m: CompanionMod) -> &'static str {
    match m {
        CompanionMod::Ctrl => "ctrl",
        CompanionMod::Shift => "shift",
        CompanionMod::Alt => "alt",
        CompanionMod::Super => "super",
    }
}

#[cfg(target_os = "linux")]
fn linux_send_wayland_key(mods: &[CompanionMod], key: CompanionKey) -> Result<(), String> {
    use std::process::Command;

    if let Some(wtype) = find_in_path("wtype") {
        let mut cmd = Command::new(wtype);
        for m in mods {
            cmd.args(["-M", linux_mod_x11_name(*m)]);
        }
        cmd.args(["-k", key.x11_keysym()]);
        for m in mods.iter().rev() {
            cmd.args(["-m", linux_mod_x11_name(*m)]);
        }
        let out = cmd
            .output()
            .map_err(|e| format!("failed to run wtype: {e}"))?;
        if out.status.success() {
            return Ok(());
        }
        return Err(format!(
            "wtype failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    if find_in_path("ydotool").is_some() {
        return Err(
            "Wayland detected: install `wtype` (recommended) or run under X11/XWayland with `xdotool`; \
             ydotool requires daemon permissions and raw evdev scancodes"
                .into(),
        );
    }
    Err(
        "Wayland session detected without `wtype`. Install `wtype` (or run the emulator under \
         XWayland/X11 with `xdotool`) for automated input sync"
            .into(),
    )
}

#[cfg(target_os = "linux")]
fn os_send_key_tap(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
    key: CompanionKey,
    hold_ms: u64,
) -> Result<(), String> {
    use std::process::Command;

    if linux_is_wayland() {
        if let Some(wid) = linux_find_x11_window(pid, process_names, window_title_hint) {
            let out = Command::new("xdotool")
                .args([
                    "key",
                    "--window",
                    &wid,
                    "--delay",
                    &hold_ms.clamp(10, 1000).to_string(),
                    key.x11_keysym(),
                ])
                .output()
                .map_err(|e| format!("failed to run xdotool: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
        }
        return linux_send_wayland_key(&[], key);
    }

    if find_in_path("xdotool").is_none() {
        return Err("`xdotool` not found in PATH; install `xdotool` for X11 input sync".into());
    }
    let Some(wid) = linux_find_x11_window(pid, process_names, window_title_hint) else {
        return Err("could not locate target X11 window via xdotool".into());
    };
    let out = Command::new("xdotool")
        .args([
            "key",
            "--window",
            &wid,
            "--delay",
            &hold_ms.clamp(10, 1000).to_string(),
            key.x11_keysym(),
        ])
        .output()
        .map_err(|e| format!("failed to run xdotool: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "xdotool key failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn os_send_key_chord(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
    mods: &[CompanionMod],
    key: CompanionKey,
) -> Result<(), String> {
    use std::process::Command;

    if linux_is_wayland() {
        if let Some(wid) = linux_find_x11_window(pid, process_names, window_title_hint) {
            let mut chord: Vec<&str> = mods.iter().map(|m| linux_mod_x11_name(*m)).collect();
            chord.push(key.x11_keysym());
            let out = Command::new("xdotool")
                .args(["key", "--window", &wid, &chord.join("+")])
                .output()
                .map_err(|e| format!("failed to run xdotool: {e}"))?;
            if out.status.success() {
                return Ok(());
            }
        }
        return linux_send_wayland_key(mods, key);
    }

    if find_in_path("xdotool").is_none() {
        return Err("`xdotool` not found in PATH; install `xdotool` for X11 input sync".into());
    }
    let Some(wid) = linux_find_x11_window(pid, process_names, window_title_hint) else {
        return Err("could not locate target X11 window via xdotool".into());
    };
    let mut chord: Vec<&str> = mods.iter().map(|m| linux_mod_x11_name(*m)).collect();
    chord.push(key.x11_keysym());
    let out = Command::new("xdotool")
        .args(["key", "--window", &wid, &chord.join("+")])
        .output()
        .map_err(|e| format!("failed to run xdotool: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "xdotool chord failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(target_os = "linux")]
fn os_capture_window_png(
    pid: Option<u32>,
    process_names: &[String],
    window_title_hint: Option<&str>,
) -> Result<Vec<u8>, String> {
    use std::process::Command;

    if let Some(wid) = linux_find_x11_window(pid, process_names, window_title_hint) {
        if find_in_path("import").is_some() {
            let out = Command::new("import")
                .args(["-window", &wid, "png:-"])
                .output()
                .map_err(|e| format!("failed to run ImageMagick `import`: {e}"))?;
            if out.status.success() && is_valid_png(&out.stdout) {
                return Ok(out.stdout);
            }
        }
    }
    if linux_is_wayland() {
        if find_in_path("grim").is_some() {
            let out = Command::new("grim")
                .arg("-")
                .output()
                .map_err(|e| format!("failed to run `grim`: {e}"))?;
            if out.status.success() && is_valid_png(&out.stdout) {
                return Ok(out.stdout);
            }
        }
        return Err(
            "Wayland capture requires `grim` (or XWayland + ImageMagick `import` + `xdotool`)"
                .into(),
        );
    }
    Err("X11 capture requires `xdotool` and ImageMagick `import`".into())
}

#[cfg(target_os = "windows")]
fn win_mod_vk(m: CompanionMod) -> u16 {
    match m {
        CompanionMod::Ctrl => 0x11,
        CompanionMod::Shift => 0x10,
        CompanionMod::Alt => 0x12,
        CompanionMod::Super => 0x5B,
    }
}

#[cfg(target_os = "windows")]
fn win_powershell_send_vks(
    pid: Option<u32>,
    process_names: &[String],
    mod_vks: &[u16],
    key_vk: u16,
    hold_ms: u64,
) -> Result<(), String> {
    use std::process::Command;

    let names_csv = process_names
        .iter()
        .map(|n| format!("'{}'", n.replace('\'', "''").trim_end_matches(".exe")))
        .collect::<Vec<_>>()
        .join(",");
    let mods_csv = mod_vks
        .iter()
        .map(|v| v.to_string())
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        r#"
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class OgwInput {{
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern void keybd_event(byte bVk, byte bScan, uint dwFlags, UIntPtr dwExtraInfo);
}}
'@
$target = $null
if ({pid_val} -gt 0) {{ $target = Get-Process -Id {pid_val} -ErrorAction SilentlyContinue }}
if (-not $target) {{
    foreach ($n in @({names_csv})) {{
        $target = Get-Process -Name $n -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowHandle -ne 0 }} | Select-Object -First 1
        if ($target) {{ break }}
    }}
}}
if (-not $target -or $target.MainWindowHandle -eq 0) {{ throw "Target emulator window not found" }}
[OgwInput]::SetForegroundWindow($target.MainWindowHandle) | Out-Null
Start-Sleep -Milliseconds 30
$mods = @({mods_csv})
foreach ($m in $mods) {{ [OgwInput]::keybd_event([byte]$m, 0, 0, [UIntPtr]::Zero) }}
[OgwInput]::keybd_event([byte]{key_vk}, 0, 0, [UIntPtr]::Zero)
Start-Sleep -Milliseconds {hold_clamped}
[OgwInput]::keybd_event([byte]{key_vk}, 0, 2, [UIntPtr]::Zero)
for ($i = $mods.Length - 1; $i -ge 0; $i--) {{ [OgwInput]::keybd_event([byte]$mods[$i], 0, 2, [UIntPtr]::Zero) }}
"#,
        pid_val = pid.unwrap_or(0),
        hold_clamped = hold_ms.clamp(10, 1000),
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| format!("failed to run powershell: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "Windows input delivery failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(target_os = "windows")]
fn os_send_key_tap(
    pid: Option<u32>,
    process_names: &[String],
    _window_title_hint: Option<&str>,
    key: CompanionKey,
    hold_ms: u64,
) -> Result<(), String> {
    win_powershell_send_vks(pid, process_names, &[], key.windows_vk(), hold_ms)
}

#[cfg(target_os = "windows")]
fn os_send_key_chord(
    pid: Option<u32>,
    process_names: &[String],
    _window_title_hint: Option<&str>,
    mods: &[CompanionMod],
    key: CompanionKey,
) -> Result<(), String> {
    let mod_vks: Vec<u16> = mods.iter().map(|m| win_mod_vk(*m)).collect();
    win_powershell_send_vks(pid, process_names, &mod_vks, key.windows_vk(), 35)
}

#[cfg(target_os = "windows")]
fn os_capture_window_png(
    pid: Option<u32>,
    process_names: &[String],
    _window_title_hint: Option<&str>,
) -> Result<Vec<u8>, String> {
    use std::process::Command;

    let tmp_path = temp_capture_path("ogw_companion_cap");
    let escaped_tmp = tmp_path.to_string_lossy().replace('\'', "''");
    let names_csv = process_names
        .iter()
        .map(|n| format!("'{}'", n.replace('\'', "''").trim_end_matches(".exe")))
        .collect::<Vec<_>>()
        .join(",");
    let script = format!(
        r#"
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public struct RECT {{ public int Left; public int Top; public int Right; public int Bottom; }}
public static class OgwCap {{
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT rect);
}}
'@
$target = $null
if ({pid_val} -gt 0) {{ $target = Get-Process -Id {pid_val} -ErrorAction SilentlyContinue }}
if (-not $target) {{
    foreach ($n in @({names_csv})) {{
        $target = Get-Process -Name $n -ErrorAction SilentlyContinue | Where-Object {{ $_.MainWindowHandle -ne 0 }} | Select-Object -First 1
        if ($target) {{ break }}
    }}
}}
if (-not $target -or $target.MainWindowHandle -eq 0) {{ throw "Target emulator window not found" }}
$rect = New-Object RECT
if (-not [OgwCap]::GetWindowRect($target.MainWindowHandle, [ref]$rect)) {{ throw "GetWindowRect failed" }}
$w = [Math]::Max(1, $rect.Right - $rect.Left)
$h = [Math]::Max(1, $rect.Bottom - $rect.Top)
$bmp = New-Object System.Drawing.Bitmap($w, $h)
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
$gfx.CopyFromScreen($rect.Left, $rect.Top, 0, 0, $bmp.Size)
$bmp.Save('{escaped_tmp}', [System.Drawing.Imaging.ImageFormat]::Png)
$gfx.Dispose()
$bmp.Dispose()
"#,
        pid_val = pid.unwrap_or(0),
    );
    let out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-Command", &script])
        .output()
        .map_err(|e| format!("failed to run powershell: {e}"))?;
    let bytes = fs::read(&tmp_path).ok();
    let _ = fs::remove_file(&tmp_path);
    if !out.status.success() {
        return Err(format!(
            "Windows capture failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    bytes
        .filter(|b| is_valid_png(b))
        .ok_or_else(|| "Windows capture produced empty/invalid PNG".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn os_send_key_tap(
    _pid: Option<u32>,
    _process_names: &[String],
    _window_title_hint: Option<&str>,
    _key: CompanionKey,
    _hold_ms: u64,
) -> Result<(), String> {
    Err("OS window input injection is not supported on this platform".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn os_send_key_chord(
    _pid: Option<u32>,
    _process_names: &[String],
    _window_title_hint: Option<&str>,
    _mods: &[CompanionMod],
    _key: CompanionKey,
) -> Result<(), String> {
    Err("OS window input injection is not supported on this platform".into())
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
fn os_capture_window_png(
    _pid: Option<u32>,
    _process_names: &[String],
    _window_title_hint: Option<&str>,
) -> Result<Vec<u8>, String> {
    Err("OS window screenshot capture is not supported on this platform".into())
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn temp_capture_path(prefix: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    std::env::temp_dir().join(format!("{prefix}_{}_{nanos}.png", std::process::id()))
}

// ---------------------------------------------------------------------------
// Mock Transport (for unit tests across companion modules)
// ---------------------------------------------------------------------------

type TapHook = Arc<dyn Fn(CompanionKey, u64) + Send + Sync>;
type ChordHook = Arc<dyn Fn(&[CompanionMod], CompanionKey) + Send + Sync>;
type ChordLog = Arc<Mutex<Vec<(Vec<CompanionMod>, CompanionKey)>>>;
type CaptureQueue = Arc<Mutex<VecDeque<Result<Vec<u8>, String>>>>;

/// Inspectable handle attached to a [`MockCompanionTransport`].
#[derive(Clone, Default)]
#[allow(dead_code)]
pub struct MockTransportLog {
    pub sent_taps: Arc<Mutex<Vec<(CompanionKey, u64)>>>,
    pub sent_chords: ChordLog,
}

impl MockTransportLog {
    #[allow(dead_code)]
    pub fn taps(&self) -> Vec<(CompanionKey, u64)> {
        self.sent_taps.lock().map(|g| g.clone()).unwrap_or_default()
    }

    #[allow(dead_code)]
    pub fn chords(&self) -> Vec<(Vec<CompanionMod>, CompanionKey)> {
        self.sent_chords
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

/// Configurable mock implementation of [`CompanionTransport`] for deterministic tests.
#[allow(dead_code)]
pub struct MockCompanionTransport {
    pub label: String,
    pub alive: Arc<AtomicBool>,
    pub log: MockTransportLog,
    pub capture_responses: CaptureQueue,
    pub default_capture_png: Option<Vec<u8>>,
    pub tap_hook: Option<TapHook>,
    pub chord_hook: Option<ChordHook>,
}

impl Default for MockCompanionTransport {
    fn default() -> Self {
        Self::new("mock")
    }
}

impl MockCompanionTransport {
    #[allow(dead_code)]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            alive: Arc::new(AtomicBool::new(true)),
            log: MockTransportLog::default(),
            capture_responses: Arc::new(Mutex::new(VecDeque::new())),
            default_capture_png: None,
            tap_hook: None,
            chord_hook: None,
        }
    }

    #[allow(dead_code)]
    pub fn push_capture_response(&mut self, resp: Result<Vec<u8>, String>) {
        if let Ok(mut q) = self.capture_responses.lock() {
            q.push_back(resp);
        }
    }
}

impl CompanionTransport for MockCompanionTransport {
    fn is_window_alive(&self) -> bool {
        self.alive.load(Ordering::Acquire)
    }

    fn send_key_tap(&mut self, key: CompanionKey, hold_ms: u64) -> Result<(), String> {
        if let Ok(mut taps) = self.log.sent_taps.lock() {
            taps.push((key, hold_ms));
        }
        if let Some(ref hook) = self.tap_hook {
            hook(key, hold_ms);
        }
        Ok(())
    }

    fn send_key_chord(&mut self, mods: &[CompanionMod], key: CompanionKey) -> Result<(), String> {
        if let Ok(mut chords) = self.log.sent_chords.lock() {
            chords.push((mods.to_vec(), key));
        }
        if let Some(ref hook) = self.chord_hook {
            hook(mods, key);
        }
        Ok(())
    }

    fn capture_window_png(&mut self) -> Result<Vec<u8>, String> {
        if let Ok(mut q) = self.capture_responses.lock() {
            if let Some(resp) = q.pop_front() {
                return resp;
            }
        }
        self.default_capture_png
            .clone()
            .ok_or_else(|| "mock capture response not configured".into())
    }

    fn describe(&self) -> String {
        format!("MockCompanionTransport({})", self.label)
    }
}

// ---------------------------------------------------------------------------
// Shared Pure-Rust Utilities
// ---------------------------------------------------------------------------

/// Checks whether `bytes` begins with the 8-byte PNG file signature.
pub fn is_valid_png(bytes: &[u8]) -> bool {
    bytes.len() >= PNG_SIGNATURE.len() && bytes.starts_with(PNG_SIGNATURE)
}

/// Strips hyphens/whitespace and uppercases a PlayStation title/disc identifier.
pub fn normalize_title_id(disc_id: &str) -> String {
    disc_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_uppercase()
}

/// Sanitizes a single path component to ASCII alphanumerics, `_`, and `-`.
pub fn sanitize_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    let trimmed = out.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c == '_') {
        "unknown".into()
    } else {
        trimmed.to_string()
    }
}

/// Sleeps for `duration`, waking early and returning `false` if `shutdown` is set.
#[allow(dead_code)]
pub fn sleep_interruptible(duration: Duration, shutdown: &AtomicBool) -> bool {
    let deadline = Instant::now() + duration;
    while Instant::now() < deadline {
        if shutdown.load(Ordering::Acquire) {
            return false;
        }
        let rem = deadline.saturating_duration_since(Instant::now());
        thread::sleep(rem.min(Duration::from_millis(25)));
    }
    !shutdown.load(Ordering::Acquire)
}

/// Searches `PATH` for the first existing file named `binary_name`.
#[allow(dead_code)]
pub fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    find_any_in_path(&[binary_name])
}

/// Searches `PATH` for the first existing file matching any name in `names`.
pub fn find_any_in_path(names: &[&str]) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        for name in names {
            let candidate = dir.join(name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

/// Minimal indentation-aware YAML `key: value` parser (zero external dependencies).
///
/// Tracks nested sections as dotted keys (e.g. `Player 1 Input.Config.Cross` -> `"X"`),
/// skips blank lines and comments, and unquotes single/double-quoted values cleanly.
pub fn parse_simple_yaml_kv(yaml: &str) -> Vec<(String, String)> {
    let mut stack: Vec<(usize, String)> = Vec::new();
    let mut out = Vec::new();

    for raw_line in yaml.lines() {
        let line = raw_line.trim_end_matches('\r');
        let trimmed_start = line.trim_start_matches([' ', '\t']);
        if trimmed_start.is_empty()
            || trimmed_start.starts_with('#')
            || trimmed_start == "---"
            || trimmed_start == "..."
            || trimmed_start.starts_with("- ")
        {
            continue;
        }
        let indent = line.len() - trimmed_start.len();
        let Some((raw_key, raw_rest)) = split_yaml_key_value(trimmed_start) else {
            continue;
        };
        let key = unquote_yaml_scalar(raw_key.trim());
        if key.is_empty() {
            continue;
        }

        while let Some(&(top_indent, _)) = stack.last() {
            if indent <= top_indent {
                stack.pop();
            } else {
                break;
            }
        }

        let cleaned_val = strip_yaml_inline_comment(raw_rest).trim();
        if cleaned_val.is_empty() {
            stack.push((indent, key));
        } else {
            let mut full_key = String::new();
            for (_, seg) in &stack {
                full_key.push_str(seg);
                full_key.push('.');
            }
            full_key.push_str(&key);
            out.push((full_key, unquote_yaml_scalar(cleaned_val)));
        }
    }

    out
}

fn split_yaml_key_value(line: &str) -> Option<(&str, &str)> {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    for (idx, ch) in line.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            continue;
        }
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            ':' if !in_single && !in_double => {
                let after = &line[idx + 1..];
                if after.is_empty() || after.starts_with([' ', '\t']) {
                    return Some((&line[..idx], after));
                }
            }
            _ => {}
        }
    }
    None
}

fn strip_yaml_inline_comment(s: &str) -> &str {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let mut prev_ws = true;
    for (idx, ch) in s.char_indices() {
        if escaped {
            escaped = false;
            prev_ws = false;
            continue;
        }
        if in_double && ch == '\\' {
            escaped = true;
            prev_ws = false;
            continue;
        }
        match ch {
            '\'' if !in_double => in_single = !in_single,
            '"' if !in_single => in_double = !in_double,
            '#' if !in_single && !in_double && prev_ws => return &s[..idx],
            _ => {}
        }
        prev_ws = ch == ' ' || ch == '\t';
    }
    s
}

fn unquote_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        let inner = &trimmed[1..trimmed.len() - 1];
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.next() {
                    Some('"') => out.push('"'),
                    Some('\\') => out.push('\\'),
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => {
                        out.push('\\');
                        out.push(other);
                    }
                    None => out.push('\\'),
                }
            } else {
                out.push(ch);
            }
        }
        out
    } else if trimmed.len() >= 2 && trimmed.starts_with('\'') && trimmed.ends_with('\'') {
        trimmed[1..trimmed.len() - 1].replace("''", "'")
    } else {
        trimmed.to_string()
    }
}

/// Finds the newest file inside `dir` satisfying `predicate` and modified at or after `since`.
pub fn find_newest_file_matching<F>(
    dir: &Path,
    recursive: bool,
    since: Option<SystemTime>,
    predicate: &F,
) -> Option<(PathBuf, SystemTime)>
where
    F: Fn(&Path) -> bool,
{
    let mut best: Option<(PathBuf, SystemTime)> = None;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let Ok(entries) = fs::read_dir(&current) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            if meta.is_dir() {
                if recursive {
                    stack.push(path);
                }
                continue;
            }
            if !meta.is_file() || !predicate(&path) {
                continue;
            }
            let modified = meta
                .modified()
                .ok()
                .or_else(|| meta.created().ok())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            if let Some(min_time) = since {
                if modified < min_time {
                    continue;
                }
            }
            let replace = match &best {
                None => true,
                Some((_, best_time)) => modified > *best_time,
            };
            if replace {
                best = Some((path, modified));
            }
        }
    }
    best
}

/// Reads a file once its byte length remains non-zero and unchanged across two checks.
pub fn read_stable_file(path: &Path) -> Option<Vec<u8>> {
    let first = fs::metadata(path).ok()?;
    if !first.is_file() || first.len() == 0 {
        return None;
    }
    thread::sleep(Duration::from_millis(25));
    let second = fs::metadata(path).ok()?;
    if second.len() != first.len() || second.len() == 0 {
        return None;
    }
    fs::read(path).ok()
}

/// Polls `dir` for the newest `.png` file modified at or after `since`, verifying size stability
/// across two reads and a valid PNG header before returning its raw bytes.
pub fn wait_for_new_png_in_dir(
    dir: &Path,
    recursive: bool,
    since: SystemTime,
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + timeout;
    let is_png_path = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    };
    loop {
        if let Some((path, _)) =
            find_newest_file_matching(dir, recursive, Some(since), &is_png_path)
        {
            if let Some(bytes) = read_stable_file(&path) {
                if is_valid_png(&bytes) {
                    return Ok(bytes);
                }
            }
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "timed out waiting for new PNG screenshot in {}",
                dir.display()
            ));
        }
        thread::sleep(Duration::from_millis(40));
    }
}

/// Recursively copies all files from `src` into `dst`, returning the number of files copied.
pub fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, String> {
    if !src.is_dir() {
        return Err(format!(
            "source directory does not exist: {}",
            src.display()
        ));
    }
    fs::create_dir_all(dst)
        .map_err(|e| format!("failed to create directory {}: {e}", dst.display()))?;
    let mut copied = 0usize;
    let entries = fs::read_dir(src)
        .map_err(|e| format!("failed to read directory {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("failed to iterate {}: {e}", src.display()))?;
        let path = entry.path();
        let target = dst.join(entry.file_name());
        let meta = entry
            .metadata()
            .map_err(|e| format!("failed to stat {}: {e}", path.display()))?;
        if meta.is_dir() {
            copied += copy_dir_recursive(&path, &target)?;
        } else if meta.is_file() {
            fs::copy(&path, &target).map_err(|e| {
                format!(
                    "failed to copy {} -> {}: {e}",
                    path.display(),
                    target.display()
                )
            })?;
            copied += 1;
        }
    }
    Ok(copied)
}

/// Safely restores a directory snapshot by copying into a sibling staging directory before
/// swapping it into `target_dir`.
pub fn restore_dir_snapshot(snapshot_dir: &Path, target_dir: &Path) -> Result<usize, String> {
    if !snapshot_dir.is_dir() {
        return Err(format!(
            "snapshot directory does not exist: {}",
            snapshot_dir.display()
        ));
    }
    let Some(parent) = target_dir.parent().filter(|p| !p.as_os_str().is_empty()) else {
        return copy_dir_recursive(snapshot_dir, target_dir);
    };
    fs::create_dir_all(parent).map_err(|e| {
        format!(
            "failed to create parent directory {}: {e}",
            parent.display()
        )
    })?;
    let nanos = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let name = target_dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("savedata");
    let staging = parent.join(format!(".{name}.ogw_restore_{nanos}"));
    let copied = match copy_dir_recursive(snapshot_dir, &staging) {
        Ok(n) => n,
        Err(e) => {
            let _ = fs::remove_dir_all(&staging);
            return Err(e);
        }
    };
    if target_dir.exists() {
        let backup = parent.join(format!(".{name}.ogw_prev_{nanos}"));
        fs::rename(target_dir, &backup).map_err(|e| {
            let _ = fs::remove_dir_all(&staging);
            format!(
                "failed to rotate previous directory {}: {e}",
                target_dir.display()
            )
        })?;
        if let Err(e) = fs::rename(&staging, target_dir) {
            let _ = fs::rename(&backup, target_dir);
            let _ = fs::remove_dir_all(&staging);
            return Err(format!(
                "failed to move restored snapshot into {}: {e}",
                target_dir.display()
            ));
        }
        let _ = fs::remove_dir_all(&backup);
    } else if let Err(e) = fs::rename(&staging, target_dir) {
        let _ = fs::remove_dir_all(&staging);
        return Err(format!(
            "failed to move restored snapshot into {}: {e}",
            target_dir.display()
        ));
    }
    Ok(copied)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_simple_yaml_kv_handles_nesting_comments_and_quotes() {
        let yaml = r#"
# Top-level comment
---
vita_fs_path: "/tmp/Vita 3K/fs" # inline comment
pref-path: '/Users/demo/Library/Application Support/Vita3K'
Player 1 Input:
  Handler: Keyboard
  Config:
    Cross: "X"
    Circle: 'C'
    Start: Return # start key
    EmptySection:
    Note: "quoted # hash with \"escapes\""
"#;
        let kv = parse_simple_yaml_kv(yaml);
        assert!(kv.contains(&("vita_fs_path".into(), "/tmp/Vita 3K/fs".into())));
        assert!(kv.contains(&(
            "pref-path".into(),
            "/Users/demo/Library/Application Support/Vita3K".into()
        )));
        assert!(kv.contains(&("Player 1 Input.Handler".into(), "Keyboard".into())));
        assert!(kv.contains(&("Player 1 Input.Config.Cross".into(), "X".into())));
        assert!(kv.contains(&("Player 1 Input.Config.Circle".into(), "C".into())));
        assert!(kv.contains(&("Player 1 Input.Config.Start".into(), "Return".into())));
        assert!(kv.contains(&(
            "Player 1 Input.Config.Note".into(),
            "quoted # hash with \"escapes\"".into()
        )));
    }

    #[test]
    fn companion_key_names_and_codes_cover_core_bindings() {
        assert_eq!(CompanionKey::parse_name("KeyX"), Some(CompanionKey::KeyX));
        assert_eq!(CompanionKey::parse_name("x"), Some(CompanionKey::KeyX));
        assert_eq!(
            CompanionKey::parse_name("RightShift"),
            Some(CompanionKey::RShift)
        );
        assert_eq!(
            CompanionKey::parse_name("Shift Right"),
            Some(CompanionKey::RShift)
        );
        assert_eq!(
            CompanionKey::parse_name("Return"),
            Some(CompanionKey::Return)
        );
        assert_eq!(CompanionKey::parse_name("F12"), Some(CompanionKey::F12));
        assert_eq!(CompanionKey::parse_name("ArrowUp"), Some(CompanionKey::Up));
        assert_eq!(CompanionKey::KeyX.macos_key_code(), 7);
        assert_eq!(CompanionKey::Return.macos_key_code(), 36);
        assert_eq!(CompanionKey::RShift.x11_keysym(), "Shift_R");
        assert_eq!(CompanionKey::F12.windows_vk(), 0x7B);
    }

    #[test]
    fn dir_snapshot_copy_and_safe_restore_round_trip() {
        let nonce = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!(
            "ogw_transport_snapshot_test_{}_{}",
            std::process::id(),
            nonce
        ));
        let src = root.join("src");
        let snap = root.join("snap");
        let target = root.join("target");
        fs::create_dir_all(src.join("nested")).unwrap();
        fs::write(src.join("PARAM.SFO"), b"v1").unwrap();
        fs::write(src.join("nested/data.bin"), b"abc123").unwrap();

        assert_eq!(copy_dir_recursive(&src, &snap).unwrap(), 2);

        fs::create_dir_all(&target).unwrap();
        fs::write(target.join("stale.bin"), b"old").unwrap();

        assert_eq!(restore_dir_snapshot(&snap, &target).unwrap(), 2);
        assert_eq!(fs::read(target.join("PARAM.SFO")).unwrap(), b"v1");
        assert_eq!(fs::read(target.join("nested/data.bin")).unwrap(), b"abc123");
        assert!(!target.join("stale.bin").exists());

        let _ = fs::remove_dir_all(&root);
    }
}
