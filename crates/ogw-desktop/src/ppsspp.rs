//! Cross-platform PPSSPP WebSocket debugger sync bridge and side-by-side comparison panel.
//!
//! Implements a minimal pure-Rust RFC 6455 WebSocket client (zero external WebSocket crates)
//! targeting PPSSPP's built-in remote debugger (`ws://<host>:<port>/debugger`, subprotocol
//! `debugger.ppsspp.org`).

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText};
use ogw_engine::PlayerAction;
use ogw_gfx::{decode_png_rgba, encode_png_rgba};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
const WS_SUBPROTOCOL: &str = "debugger.ppsspp.org";
const DEFAULT_PORT: u16 = 10256;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;
const MAX_WS_PAYLOAD_BYTES: usize = 64 * 1024 * 1024;
const READ_TIMEOUT: Duration = Duration::from_millis(16);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const AUTO_REFRESH_DELAY: Duration = Duration::from_millis(220);
const DEFAULT_AUTO_COMPLETE_DELAY_MS: u32 = 90;
const MIN_AUTO_COMPLETE_DELAY_MS: u32 = 40;
const MAX_AUTO_COMPLETE_DELAY_MS: u32 = 500;
const MIN_BUTTON_RELEASE_GAP_MS: u64 = 50;
const PSP_FRAME_MS: u64 = 17;
const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

static NONCE_COUNTER: AtomicU64 = AtomicU64::new(1);

// ---------------------------------------------------------------------------
// SHA-1 (RFC 3174) & Base64 helpers (zero external dependencies)
// ---------------------------------------------------------------------------

/// Computes the SHA-1 digest (RFC 3174) of `input`.
pub fn sha1(input: &[u8]) -> [u8; 20] {
    let mut h0: u32 = 0x6745_2301;
    let mut h1: u32 = 0xEFCD_AB89;
    let mut h2: u32 = 0x98BA_DCFE;
    let mut h3: u32 = 0x1032_5476;
    let mut h4: u32 = 0xC3D2_E1F0;

    let bit_len = (input.len() as u64).wrapping_mul(8);
    let mut padded = Vec::with_capacity((input.len() + 9).div_ceil(64) * 64);
    padded.extend_from_slice(input);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in padded.chunks_exact(64) {
        let mut w = [0u32; 80];
        for (i, word) in chunk.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }

        let mut a = h0;
        let mut b = h1;
        let mut c = h2;
        let mut d = h3;
        let mut e = h4;

        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A82_7999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9_EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1B_BCDCu32),
                _ => (b ^ c ^ d, 0xCA62_C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }

        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }

    let mut out = [0u8; 20];
    out[0..4].copy_from_slice(&h0.to_be_bytes());
    out[4..8].copy_from_slice(&h1.to_be_bytes());
    out[8..12].copy_from_slice(&h2.to_be_bytes());
    out[12..16].copy_from_slice(&h3.to_be_bytes());
    out[16..20].copy_from_slice(&h4.to_be_bytes());
    out
}

/// Encodes `input` as standard RFC 4648 Base64 with `=` padding.
pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0];
        let b1 = if chunk.len() > 1 { chunk[1] } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] } else { 0 };

        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2 >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Decodes standard RFC 4648 Base64 (ignoring ASCII whitespace).
pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    fn val(b: u8) -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }

    let clean: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if !clean.len().is_multiple_of(4) {
        return Err(format!("invalid base64 length {}", clean.len()));
    }

    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (idx, chunk) in clean.chunks_exact(4).enumerate() {
        let is_last = idx + 1 == clean.len() / 4;
        let c0 = val(chunk[0]).ok_or_else(|| format!("invalid base64 byte 0x{:02x}", chunk[0]))?;
        let c1 = val(chunk[1]).ok_or_else(|| format!("invalid base64 byte 0x{:02x}", chunk[1]))?;
        let pad2 = chunk[2] == b'=';
        let pad3 = chunk[3] == b'=';

        if (pad2 || pad3) && !is_last {
            return Err("unexpected base64 padding before end".into());
        }
        if pad2 && !pad3 {
            return Err("invalid base64 padding sequence".into());
        }

        out.push((c0 << 2) | (c1 >> 4));
        if !pad2 {
            let c2 =
                val(chunk[2]).ok_or_else(|| format!("invalid base64 byte 0x{:02x}", chunk[2]))?;
            out.push((c1 << 4) | (c2 >> 2));
            if !pad3 {
                let c3 = val(chunk[3])
                    .ok_or_else(|| format!("invalid base64 byte 0x{:02x}", chunk[3]))?;
                out.push((c2 << 6) | c3);
            }
        }
    }
    Ok(out)
}

fn compute_ws_accept(sec_websocket_key: &str) -> String {
    let mut material = String::with_capacity(sec_websocket_key.len() + WS_GUID.len());
    material.push_str(sec_websocket_key.trim());
    material.push_str(WS_GUID);
    base64_encode(&sha1(material.as_bytes()))
}

fn next_pseudo_random_bytes<const N: usize>() -> [u8; N] {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64;
    let counter = NONCE_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = u64::from(std::process::id());
    let mut state = now ^ counter.rotate_left(17) ^ pid.rotate_left(33);
    let mut out = [0u8; N];
    for chunk in out.chunks_mut(8) {
        // SplitMix64 mixing
        state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        let bytes = z.to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
    out
}

// ---------------------------------------------------------------------------
// Minimal Pure-Rust RFC 6455 WebSocket Client
// ---------------------------------------------------------------------------

enum WsMessage {
    Text(String),
    Closed,
}

struct WsClient {
    stream: TcpStream,
    read_buf: Vec<u8>,
    frag_opcode: Option<u8>,
    frag_payload: Vec<u8>,
}

impl WsClient {
    fn connect(host: &str, port: u16, timeout: Duration) -> Result<Self, String> {
        let trimmed_host = host.trim();
        if trimmed_host.is_empty() {
            return Err("empty host".into());
        }
        let lookup_host = trimmed_host.trim_start_matches('[').trim_end_matches(']');
        let addrs: Vec<_> = (lookup_host, port)
            .to_socket_addrs()
            .map_err(|e| format!("failed to resolve {trimmed_host}:{port}: {e}"))?
            .collect();
        if addrs.is_empty() {
            return Err(format!("no addresses resolved for {trimmed_host}:{port}"));
        }

        let mut last_err = None;
        let mut connected = None;
        for addr in addrs {
            match TcpStream::connect_timeout(&addr, timeout) {
                Ok(s) => {
                    connected = Some(s);
                    break;
                }
                Err(e) => last_err = Some(e),
            }
        }
        let mut stream = connected.ok_or_else(|| {
            format!(
                "failed to connect to {trimmed_host}:{port}: {}",
                last_err
                    .map(|e| e.to_string())
                    .unwrap_or_else(|| "unknown error".into())
            )
        })?;
        let _ = stream.set_nodelay(true);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));

        let key_bytes: [u8; 16] = next_pseudo_random_bytes();
        let ws_key = base64_encode(&key_bytes);
        let host_header = if lookup_host.contains(':') {
            format!("[{lookup_host}]:{port}")
        } else {
            format!("{lookup_host}:{port}")
        };
        let req = format!(
            "GET /debugger HTTP/1.1\r\n\
             Host: {host_header}\r\n\
             Upgrade: websocket\r\n\
             Connection: Upgrade\r\n\
             Sec-WebSocket-Key: {ws_key}\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Protocol: {WS_SUBPROTOCOL}\r\n\
             \r\n"
        );
        stream
            .write_all(req.as_bytes())
            .map_err(|e| format!("handshake write failed: {e}"))?;
        stream
            .flush()
            .map_err(|e| format!("handshake flush failed: {e}"))?;

        let mut resp = Vec::with_capacity(512);
        let mut tmp = [0u8; 1024];
        let header_end = loop {
            if resp.len() > MAX_HTTP_HEADER_BYTES {
                return Err("handshake response header exceeded limit".into());
            }
            let n = stream
                .read(&mut tmp)
                .map_err(|e| format!("handshake read failed: {e}"))?;
            if n == 0 {
                return Err("connection closed during WebSocket handshake".into());
            }
            resp.extend_from_slice(&tmp[..n]);
            if let Some(pos) = find_header_end(&resp) {
                break pos;
            }
        };

        let header_bytes = &resp[..header_end];
        let leftover = resp[header_end + 4..].to_vec();
        let header_text = String::from_utf8_lossy(header_bytes);
        let mut lines = header_text.split("\r\n");
        let status_line = lines.next().unwrap_or("");
        let status_ok = status_line
            .split_whitespace()
            .nth(1)
            .is_some_and(|code| code == "101");
        if !status_ok {
            return Err(format!(
                "expected HTTP 101 Switching Protocols, got '{status_line}'"
            ));
        }

        let expected_accept = compute_ws_accept(&ws_key);
        let mut got_accept = None;
        let mut got_protocol = None;
        for line in lines {
            if let Some((name, val)) = line.split_once(':') {
                let name = name.trim();
                let val = val.trim();
                if name.eq_ignore_ascii_case("sec-websocket-accept") {
                    got_accept = Some(val.to_string());
                } else if name.eq_ignore_ascii_case("sec-websocket-protocol") {
                    got_protocol = Some(val.to_string());
                }
            }
        }
        if got_accept.as_deref() != Some(expected_accept.as_str()) {
            return Err(format!(
                "invalid Sec-WebSocket-Accept (expected {expected_accept}, got {:?})",
                got_accept
            ));
        }
        if let Some(ref proto) = got_protocol {
            if !proto.eq_ignore_ascii_case(WS_SUBPROTOCOL) {
                return Err(format!(
                    "unexpected Sec-WebSocket-Protocol '{proto}' (expected '{WS_SUBPROTOCOL}')"
                ));
            }
        }

        let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
        Ok(Self {
            stream,
            read_buf: leftover,
            frag_opcode: None,
            frag_payload: Vec::new(),
        })
    }

    fn send_frame(&mut self, opcode: u8, payload: &[u8]) -> Result<(), String> {
        let len = payload.len();
        let mut frame = Vec::with_capacity(len + 14);
        frame.push(0x80 | (opcode & 0x0f));
        if len <= 125 {
            frame.push(0x80 | (len as u8));
        } else if len <= u16::MAX as usize {
            frame.push(0x80 | 126);
            frame.extend_from_slice(&(len as u16).to_be_bytes());
        } else {
            frame.push(0x80 | 127);
            frame.extend_from_slice(&(len as u64).to_be_bytes());
        }
        let mask: [u8; 4] = next_pseudo_random_bytes();
        frame.extend_from_slice(&mask);
        for (i, &b) in payload.iter().enumerate() {
            frame.push(b ^ mask[i & 3]);
        }
        self.stream
            .write_all(&frame)
            .map_err(|e| format!("WebSocket write failed: {e}"))?;
        self.stream
            .flush()
            .map_err(|e| format!("WebSocket flush failed: {e}"))?;
        Ok(())
    }

    fn send_text(&mut self, text: &str) -> Result<(), String> {
        self.send_frame(0x1, text.as_bytes())
    }

    fn send_pong(&mut self, payload: &[u8]) -> Result<(), String> {
        let clamped = &payload[..payload.len().min(125)];
        self.send_frame(0xA, clamped)
    }

    fn send_close(&mut self) {
        let _ = self.send_frame(0x8, &1000u16.to_be_bytes());
    }

    /// Reads the next exact byte slice from `read_buf` + `stream`.
    /// If `allow_idle_timeout` is true and no bytes have been read yet, returns `Ok(false)` on timeout.
    fn read_exact_ws(
        &mut self,
        out: &mut [u8],
        allow_idle_timeout: bool,
        shutdown: &AtomicBool,
    ) -> Result<bool, String> {
        let mut filled = 0usize;
        if !self.read_buf.is_empty() {
            let take = self.read_buf.len().min(out.len());
            out[..take].copy_from_slice(&self.read_buf[..take]);
            self.read_buf.drain(..take);
            filled += take;
        }
        let mut timeout_retries = 0u32;
        while filled < out.len() {
            if shutdown.load(Ordering::Relaxed) {
                return Err("shutdown requested".into());
            }
            match self.stream.read(&mut out[filled..]) {
                Ok(0) => return Err("peer closed connection".into()),
                Ok(n) => {
                    filled += n;
                    timeout_retries = 0;
                }
                Err(e) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                    if allow_idle_timeout && filled == 0 {
                        return Ok(false);
                    }
                    timeout_retries += 1;
                    if timeout_retries > 625 {
                        return Err("timed out waiting for WebSocket frame body".into());
                    }
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("WebSocket read failed: {e}")),
            }
        }
        Ok(true)
    }

    /// Attempts to read one complete WebSocket message.
    /// Returns `Ok(None)` when the short read timeout expires with no pending frame.
    fn read_message(&mut self, shutdown: &AtomicBool) -> Result<Option<WsMessage>, String> {
        loop {
            let mut header = [0u8; 2];
            if !self.read_exact_ws(&mut header, true, shutdown)? {
                return Ok(None);
            }
            let fin = (header[0] & 0x80) != 0;
            let opcode = header[0] & 0x0f;
            let masked = (header[1] & 0x80) != 0;
            let len_code = header[1] & 0x7f;

            let payload_len: usize = match len_code {
                0..=125 => len_code as usize,
                126 => {
                    let mut ext = [0u8; 2];
                    self.read_exact_ws(&mut ext, false, shutdown)?;
                    u16::from_be_bytes(ext) as usize
                }
                _ => {
                    let mut ext = [0u8; 8];
                    self.read_exact_ws(&mut ext, false, shutdown)?;
                    let raw = u64::from_be_bytes(ext);
                    if raw > MAX_WS_PAYLOAD_BYTES as u64 {
                        return Err(format!("WebSocket payload too large ({raw} bytes)"));
                    }
                    raw as usize
                }
            };
            if payload_len > MAX_WS_PAYLOAD_BYTES {
                return Err(format!("WebSocket payload too large ({payload_len} bytes)"));
            }

            let mask = if masked {
                let mut m = [0u8; 4];
                self.read_exact_ws(&mut m, false, shutdown)?;
                Some(m)
            } else {
                None
            };

            let mut payload = vec![0u8; payload_len];
            if payload_len > 0 {
                self.read_exact_ws(&mut payload, false, shutdown)?;
            }
            if let Some(m) = mask {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= m[i & 3];
                }
            }

            match opcode {
                // Control frames (may be interleaved inside fragmented messages)
                0x8 => {
                    self.send_close();
                    return Ok(Some(WsMessage::Closed));
                }
                0x9 => {
                    let _ = self.send_pong(&payload);
                }
                0xA => {
                    // Unsolicited Pong; ignore.
                }
                // Data frames
                0x0 => {
                    if self.frag_opcode.is_none() {
                        return Err("unexpected WebSocket continuation frame".into());
                    }
                    if self.frag_payload.len().saturating_add(payload.len()) > MAX_WS_PAYLOAD_BYTES
                    {
                        return Err("fragmented WebSocket message exceeded size limit".into());
                    }
                    self.frag_payload.extend_from_slice(&payload);
                    if fin {
                        let op = self.frag_opcode.take().unwrap_or(0x1);
                        let full = std::mem::take(&mut self.frag_payload);
                        if op == 0x1 {
                            let text = String::from_utf8(full)
                                .map_err(|e| format!("invalid UTF-8 in text frame: {e}"))?;
                            return Ok(Some(WsMessage::Text(text)));
                        }
                    }
                }
                0x1 | 0x2 => {
                    if fin {
                        if opcode == 0x1 {
                            let text = String::from_utf8(payload)
                                .map_err(|e| format!("invalid UTF-8 in text frame: {e}"))?;
                            return Ok(Some(WsMessage::Text(text)));
                        }
                    } else {
                        self.frag_opcode = Some(opcode);
                        self.frag_payload = payload;
                    }
                }
                other => {
                    return Err(format!("unsupported WebSocket opcode 0x{other:x}"));
                }
            }
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

// ---------------------------------------------------------------------------
// PPSSPP Protocol Types
// ---------------------------------------------------------------------------

/// PSP controller buttons exposed by PPSSPP's WebSocket debugger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PpssppButton {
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

impl PpssppButton {
    pub fn api_name(self) -> &'static str {
        match self {
            Self::Circle => "circle",
            Self::Cross => "cross",
            Self::Triangle => "triangle",
            Self::Square => "square",
            Self::Up => "up",
            Self::Down => "down",
            Self::Left => "left",
            Self::Right => "right",
            Self::Start => "start",
            Self::Select => "select",
            Self::LTrigger => "ltrigger",
            Self::RTrigger => "rtrigger",
        }
    }

    pub fn label(self) -> &'static str {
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
}

/// Primary confirm/advance button convention on PSP (Japanese VNs default to Circle).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PpssppConfirmButton {
    #[default]
    Circle,
    Cross,
}

impl PpssppConfirmButton {
    pub fn confirm_button(self) -> PpssppButton {
        match self {
            Self::Circle => PpssppButton::Circle,
            Self::Cross => PpssppButton::Cross,
        }
    }

    pub fn cancel_button(self) -> PpssppButton {
        match self {
            Self::Circle => PpssppButton::Cross,
            Self::Cross => PpssppButton::Circle,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Circle => "○ Circle",
            Self::Cross => "× Cross",
        }
    }
}

/// Captured and decoded PPSSPP framebuffer screenshot.
#[derive(Debug, Clone)]
pub struct PpssppFrame {
    pub png_bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub captured_at: Instant,
}

/// High-level connection state for the PPSSPP WebSocket bridge.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum PpssppConnectionState {
    #[default]
    Disconnected,
    Connecting,
    Connected {
        ppsspp_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    Error(String),
}

/// Save-state and lifecycle commands sent to PPSSPP's WebSocket debugger.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PpssppCommand {
    SaveStatePath { path: PathBuf },
    LoadStatePath { path: PathBuf },
    SaveStateSlot { slot: u32 },
    LoadStateSlot { slot: u32 },
    ResetGame,
}

/// Events emitted by the non-blocking PPSSPP worker thread.
#[derive(Debug, Clone)]
pub enum PpssppEvent {
    Connected {
        ppsspp_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    MetadataUpdated {
        ppsspp_version: Option<String>,
        game_id: Option<String>,
        game_title: Option<String>,
    },
    Disconnected,
    Error(String),
    Screenshot(PpssppFrame),
    InputAck,
    StateSaved {
        #[cfg_attr(not(test), allow(dead_code))]
        path: Option<PathBuf>,
        #[cfg_attr(not(test), allow(dead_code))]
        slot: Option<u32>,
        message: String,
    },
    StateLoaded {
        #[cfg_attr(not(test), allow(dead_code))]
        path: Option<PathBuf>,
        #[cfg_attr(not(test), allow(dead_code))]
        slot: Option<u32>,
        message: String,
    },
    GameReset,
}

// ---------------------------------------------------------------------------
// Non-Blocking Background Worker (`PpssppClient`)
// ---------------------------------------------------------------------------

enum WorkerCmd {
    PressButton {
        button: PpssppButton,
        duration_frames: u32,
    },
    RequestScreenshot,
    Protocol(PpssppCommand),
    Shutdown,
}

#[derive(Debug, Clone)]
enum PendingStateOp {
    Save {
        path: Option<PathBuf>,
        slot: Option<u32>,
    },
    Load {
        path: Option<PathBuf>,
        slot: Option<u32>,
    },
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InputProtocolMode {
    ButtonsMap,
    SingleButton,
    SendDownUp,
}

#[derive(Debug, Clone, Copy)]
struct PendingInput {
    button: PpssppButton,
    duration_frames: u32,
    mode: InputProtocolMode,
}

struct WorkerState {
    ppsspp_version: Option<String>,
    game_id: Option<String>,
    game_title: Option<String>,
    input_mode: InputProtocolMode,
    next_ticket: u64,
    pending_inputs: HashMap<String, PendingInput>,
    pending_screenshots: HashMap<String, ()>,
    pending_state_ops: HashMap<String, PendingStateOp>,
}

impl WorkerState {
    fn new() -> Self {
        Self {
            ppsspp_version: None,
            game_id: None,
            game_title: None,
            input_mode: InputProtocolMode::ButtonsMap,
            next_ticket: 1,
            pending_inputs: HashMap::new(),
            pending_screenshots: HashMap::new(),
            pending_state_ops: HashMap::new(),
        }
    }

    fn alloc_ticket(&mut self, prefix: &str) -> String {
        let id = self.next_ticket;
        self.next_ticket = self.next_ticket.wrapping_add(1);
        format!("ogw-{prefix}-{id}")
    }
}

fn resolve_abs_path(path: PathBuf) -> PathBuf {
    if path.is_absolute() {
        path
    } else if let Ok(cwd) = std::env::current_dir() {
        cwd.join(path)
    } else {
        path
    }
}

/// Non-blocking client managing a background thread talking to PPSSPP's WebSocket debugger.
pub struct PpssppClient {
    state: PpssppConnectionState,
    connected_flag: Arc<AtomicBool>,
    shutdown_flag: Option<Arc<AtomicBool>>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    evt_rx: Option<Receiver<PpssppEvent>>,
    worker: Option<JoinHandle<()>>,
}

impl Default for PpssppClient {
    fn default() -> Self {
        Self::new()
    }
}

impl PpssppClient {
    pub fn new() -> Self {
        Self {
            state: PpssppConnectionState::Disconnected,
            connected_flag: Arc::new(AtomicBool::new(false)),
            shutdown_flag: None,
            cmd_tx: None,
            evt_rx: None,
            worker: None,
        }
    }

    pub fn state(&self) -> &PpssppConnectionState {
        &self.state
    }

    pub fn connect(&mut self, host: String, port: u16) {
        self.connect_with_retry(host, port, 0);
    }

    pub fn connect_with_retry(&mut self, host: String, port: u16, retry_secs: u64) {
        self.disconnect();
        let shutdown = Arc::new(AtomicBool::new(false));
        let connected = Arc::clone(&self.connected_flag);
        connected.store(false, Ordering::Release);
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (evt_tx, evt_rx) = mpsc::channel();
        let worker_shutdown = Arc::clone(&shutdown);

        self.state = PpssppConnectionState::Connecting;
        self.shutdown_flag = Some(shutdown);
        self.cmd_tx = Some(cmd_tx);
        self.evt_rx = Some(evt_rx);
        self.worker = Some(thread::spawn(move || {
            run_worker(
                host,
                port,
                retry_secs,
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
            let _ = handle.join();
        }
        self.connected_flag.store(false, Ordering::Release);
        self.evt_rx = None;
        self.state = PpssppConnectionState::Disconnected;
    }

    pub fn is_connected(&self) -> bool {
        self.connected_flag.load(Ordering::Acquire)
    }

    pub fn send_button_press(&self, button: PpssppButton, duration_frames: u32) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::PressButton {
                button,
                duration_frames: duration_frames.clamp(1, 20),
            });
        }
    }

    pub fn request_screenshot(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::RequestScreenshot);
        }
    }

    pub fn save_state_to_path(&self, path: PathBuf) {
        let abs = resolve_abs_path(path);
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Protocol(PpssppCommand::SaveStatePath {
                path: abs,
            }));
        }
    }

    pub fn load_state_from_path(&self, path: PathBuf) {
        let abs = resolve_abs_path(path);
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Protocol(PpssppCommand::LoadStatePath {
                path: abs,
            }));
        }
    }

    pub fn save_state_slot(&self, slot: u32) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Protocol(PpssppCommand::SaveStateSlot { slot }));
        }
    }

    pub fn load_state_slot(&self, slot: u32) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Protocol(PpssppCommand::LoadStateSlot { slot }));
        }
    }

    pub fn reset_game(&self) {
        if let Some(ref tx) = self.cmd_tx {
            let _ = tx.send(WorkerCmd::Protocol(PpssppCommand::ResetGame));
        }
    }

    pub fn poll(&mut self) -> Vec<PpssppEvent> {
        let mut events = Vec::new();
        if let Some(ref rx) = self.evt_rx {
            while let Ok(evt) = rx.try_recv() {
                match &evt {
                    PpssppEvent::Connected {
                        ppsspp_version,
                        game_id,
                        game_title,
                    }
                    | PpssppEvent::MetadataUpdated {
                        ppsspp_version,
                        game_id,
                        game_title,
                    } => {
                        self.state = PpssppConnectionState::Connected {
                            ppsspp_version: ppsspp_version.clone(),
                            game_id: game_id.clone(),
                            game_title: game_title.clone(),
                        };
                    }
                    PpssppEvent::Disconnected => {
                        self.connected_flag.store(false, Ordering::Release);
                        self.state = PpssppConnectionState::Disconnected;
                    }
                    PpssppEvent::Error(msg) => {
                        if !self.is_connected() {
                            self.state = PpssppConnectionState::Error(msg.clone());
                        }
                    }
                    PpssppEvent::Screenshot(_)
                    | PpssppEvent::InputAck
                    | PpssppEvent::StateSaved { .. }
                    | PpssppEvent::StateLoaded { .. }
                    | PpssppEvent::GameReset => {}
                }
                events.push(evt);
            }
        }
        events
    }
}

impl Drop for PpssppClient {
    fn drop(&mut self) {
        self.disconnect();
    }
}

fn sleep_interruptible(duration: Duration, shutdown: &AtomicBool) -> bool {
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

fn run_worker(
    host: String,
    port: u16,
    retry_secs: u64,
    shutdown: Arc<AtomicBool>,
    connected: Arc<AtomicBool>,
    cmd_rx: Receiver<WorkerCmd>,
    evt_tx: Sender<PpssppEvent>,
) {
    let deadline = Instant::now() + Duration::from_secs(retry_secs);
    let mut ws = loop {
        if shutdown.load(Ordering::Acquire) {
            let _ = evt_tx.send(PpssppEvent::Disconnected);
            return;
        }
        match WsClient::connect(&host, port, CONNECT_TIMEOUT) {
            Ok(client) => break client,
            Err(err) => {
                if retry_secs == 0 || Instant::now() >= deadline {
                    let _ = evt_tx.send(PpssppEvent::Error(err));
                    return;
                }
                if !sleep_interruptible(Duration::from_millis(250), &shutdown) {
                    let _ = evt_tx.send(PpssppEvent::Disconnected);
                    return;
                }
            }
        }
    };

    connected.store(true, Ordering::Release);
    let mut state = WorkerState::new();
    let _ = evt_tx.send(PpssppEvent::Connected {
        ppsspp_version: None,
        game_id: None,
        game_title: None,
    });

    // Identify client and query current game status.
    let version_msg = json!({
        "event": "version",
        "name": "OpenGuyzware",
        "version": env!("CARGO_PKG_VERSION"),
    });
    let status_msg = json!({ "event": "game.status" });
    if let Err(err) = ws.send_text(&version_msg.to_string()) {
        connected.store(false, Ordering::Release);
        let _ = evt_tx.send(PpssppEvent::Error(err));
        return;
    }
    if let Err(err) = ws.send_text(&status_msg.to_string()) {
        connected.store(false, Ordering::Release);
        let _ = evt_tx.send(PpssppEvent::Error(err));
        return;
    }

    loop {
        if shutdown.load(Ordering::Acquire) {
            ws.send_close();
            break;
        }

        // Drain outbound commands without blocking.
        while let Ok(cmd) = cmd_rx.try_recv() {
            match cmd {
                WorkerCmd::PressButton {
                    button,
                    duration_frames,
                } => {
                    let mode = state.input_mode;
                    if let Err(err) = send_button_command(
                        &mut ws,
                        &mut state,
                        button,
                        duration_frames,
                        mode,
                        &shutdown,
                        &evt_tx,
                    ) {
                        connected.store(false, Ordering::Release);
                        let _ = evt_tx.send(PpssppEvent::Error(err));
                        return;
                    }
                }
                WorkerCmd::RequestScreenshot => {
                    let ticket = state.alloc_ticket("shot");
                    let msg = json!({
                        "event": "gpu.buffer.screenshot",
                        "type": "uri",
                        "ticket": ticket,
                    });
                    state.pending_screenshots.insert(ticket, ());
                    if let Err(err) = ws.send_text(&msg.to_string()) {
                        connected.store(false, Ordering::Release);
                        let _ = evt_tx.send(PpssppEvent::Error(err));
                        return;
                    }
                }
                WorkerCmd::Protocol(proto_cmd) => {
                    if let Err(err) = send_protocol_command(&mut ws, &mut state, proto_cmd) {
                        connected.store(false, Ordering::Release);
                        let _ = evt_tx.send(PpssppEvent::Error(err));
                        return;
                    }
                }
                WorkerCmd::Shutdown => {
                    ws.send_close();
                    connected.store(false, Ordering::Release);
                    let _ = evt_tx.send(PpssppEvent::Disconnected);
                    return;
                }
            }
        }

        // Read incoming frame with short timeout so commands remain responsive.
        match ws.read_message(&shutdown) {
            Ok(Some(WsMessage::Text(text))) => {
                handle_incoming_json(&mut ws, &mut state, &text, &shutdown, &evt_tx);
            }
            Ok(Some(WsMessage::Closed)) => {
                break;
            }
            Ok(None) => {}
            Err(err) => {
                if !shutdown.load(Ordering::Acquire) {
                    connected.store(false, Ordering::Release);
                    let _ = evt_tx.send(PpssppEvent::Error(err));
                    return;
                }
                break;
            }
        }
    }

    connected.store(false, Ordering::Release);
    let _ = evt_tx.send(PpssppEvent::Disconnected);
}

fn send_protocol_command(
    ws: &mut WsClient,
    state: &mut WorkerState,
    cmd: PpssppCommand,
) -> Result<(), String> {
    match cmd {
        PpssppCommand::SaveStatePath { path } => {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let ticket = state.alloc_ticket("save");
            let msg = json!({
                "event": "game.state.save",
                "path": path.to_string_lossy(),
                "wait": true,
                "ticket": ticket,
            });
            state.pending_state_ops.insert(
                ticket,
                PendingStateOp::Save {
                    path: Some(path),
                    slot: None,
                },
            );
            ws.send_text(&msg.to_string())
        }
        PpssppCommand::LoadStatePath { path } => {
            let ticket = state.alloc_ticket("load");
            let msg = json!({
                "event": "game.state.load",
                "path": path.to_string_lossy(),
                "wait": true,
                "ticket": ticket,
            });
            state.pending_state_ops.insert(
                ticket,
                PendingStateOp::Load {
                    path: Some(path),
                    slot: None,
                },
            );
            ws.send_text(&msg.to_string())
        }
        PpssppCommand::SaveStateSlot { slot } => {
            let ticket = state.alloc_ticket("save");
            let msg = json!({
                "event": "game.state.save",
                "slot": slot,
                "wait": true,
                "ticket": ticket,
            });
            state.pending_state_ops.insert(
                ticket,
                PendingStateOp::Save {
                    path: None,
                    slot: Some(slot),
                },
            );
            ws.send_text(&msg.to_string())
        }
        PpssppCommand::LoadStateSlot { slot } => {
            let ticket = state.alloc_ticket("load");
            let msg = json!({
                "event": "game.state.load",
                "slot": slot,
                "wait": true,
                "ticket": ticket,
            });
            state.pending_state_ops.insert(
                ticket,
                PendingStateOp::Load {
                    path: None,
                    slot: Some(slot),
                },
            );
            ws.send_text(&msg.to_string())
        }
        PpssppCommand::ResetGame => {
            let ticket = state.alloc_ticket("reset");
            let msg = json!({
                "event": "game.reset",
                "ticket": ticket,
            });
            state
                .pending_state_ops
                .insert(ticket, PendingStateOp::Reset);
            ws.send_text(&msg.to_string())
        }
    }
}

fn format_state_message(verb: &str, path: Option<&Path>, slot: Option<u32>) -> String {
    if let Some(slot) = slot {
        format!("{verb} PPSSPP state slot {slot}")
    } else if let Some(p) = path {
        let name = p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.ppst");
        format!("{verb} PPSSPP state ({name})")
    } else {
        format!("{verb} PPSSPP state")
    }
}

fn emit_state_op_event(op: PendingStateOp, v: &Value, evt_tx: &Sender<PpssppEvent>) {
    let json_path = value_as_nonempty_string(v.get("path")).map(PathBuf::from);
    let json_slot = v
        .get("slot")
        .and_then(Value::as_u64)
        .and_then(|s| u32::try_from(s).ok());
    let json_msg = value_as_nonempty_string(v.get("message"));
    match op {
        PendingStateOp::Save { path, slot } => {
            let path = path.or(json_path);
            let slot = slot.or(json_slot);
            let message =
                json_msg.unwrap_or_else(|| format_state_message("Saved", path.as_deref(), slot));
            let _ = evt_tx.send(PpssppEvent::StateSaved {
                path,
                slot,
                message,
            });
        }
        PendingStateOp::Load { path, slot } => {
            let path = path.or(json_path);
            let slot = slot.or(json_slot);
            let message =
                json_msg.unwrap_or_else(|| format_state_message("Loaded", path.as_deref(), slot));
            let _ = evt_tx.send(PpssppEvent::StateLoaded {
                path,
                slot,
                message,
            });
        }
        PendingStateOp::Reset => {
            let _ = evt_tx.send(PpssppEvent::GameReset);
        }
    }
}

fn send_button_command(
    ws: &mut WsClient,
    state: &mut WorkerState,
    button: PpssppButton,
    duration_frames: u32,
    mode: InputProtocolMode,
    shutdown: &AtomicBool,
    evt_tx: &Sender<PpssppEvent>,
) -> Result<(), String> {
    let name = button.api_name();
    match mode {
        InputProtocolMode::ButtonsMap => {
            let ticket = state.alloc_ticket("btn");
            let msg = json!({
                "event": "input.buttons.press",
                "buttons": { name: true },
                "duration": duration_frames,
                "ticket": ticket,
            });
            state.pending_inputs.insert(
                ticket,
                PendingInput {
                    button,
                    duration_frames,
                    mode,
                },
            );
            ws.send_text(&msg.to_string())
        }
        InputProtocolMode::SingleButton => {
            let ticket = state.alloc_ticket("btn");
            let msg = json!({
                "event": "input.buttons.press",
                "button": name,
                "duration": duration_frames,
                "ticket": ticket,
            });
            state.pending_inputs.insert(
                ticket,
                PendingInput {
                    button,
                    duration_frames,
                    mode,
                },
            );
            ws.send_text(&msg.to_string())
        }
        InputProtocolMode::SendDownUp => {
            let ticket = state.alloc_ticket("send");
            let down = json!({
                "event": "input.buttons.send",
                "buttons": { name: true },
                "ticket": ticket,
            });
            ws.send_text(&down.to_string())?;
            let hold_ms = u64::from(duration_frames.clamp(1, 20)).saturating_mul(16);
            if !sleep_interruptible(Duration::from_millis(hold_ms), shutdown) {
                return Ok(());
            }
            let up = json!({
                "event": "input.buttons.send",
                "buttons": { name: false },
                "ticket": ticket,
            });
            ws.send_text(&up.to_string())?;
            let _ = evt_tx.send(PpssppEvent::InputAck);
            Ok(())
        }
    }
}

fn value_as_nonempty_string(v: Option<&Value>) -> Option<String> {
    let val = v?;
    match val {
        Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

fn is_input_compat_error(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("button")
        || lower.contains("param")
        || lower.contains("invalid")
        || lower.contains("missing")
        || lower.contains("argument")
        || lower.contains("unknown")
        || lower.contains("expected")
}

fn extract_error_message(v: &Value) -> Option<String> {
    let is_error_event = v
        .get("event")
        .and_then(Value::as_str)
        .is_some_and(|e| e.eq_ignore_ascii_case("error"));
    if is_error_event {
        return value_as_nonempty_string(v.get("message"))
            .or_else(|| value_as_nonempty_string(v.get("error")))
            .or_else(|| Some("PPSSPP returned an error".into()));
    }
    if let Some(err) = v.get("error") {
        if err.is_null() || err == &Value::Bool(false) {
            return None;
        }
        if let Some(s) = value_as_nonempty_string(Some(err)) {
            return Some(s);
        }
        if let Some(s) = value_as_nonempty_string(err.get("message")) {
            return Some(s);
        }
        return Some(err.to_string());
    }
    None
}

fn strip_data_uri_prefix(s: &str) -> &str {
    let trimmed = s.trim();
    if let Some(rest) = trimmed.strip_prefix("data:") {
        if let Some(comma) = rest.find(',') {
            return &rest[comma + 1..];
        }
    }
    trimmed
}

fn decode_screenshot_value(v: &Value) -> Result<PpssppFrame, String> {
    let png_bytes = if let Some(uri) = v.get("uri").and_then(Value::as_str) {
        let payload = strip_data_uri_prefix(uri);
        base64_decode(payload)
            .map_err(|e| format!("failed to decode screenshot URI base64: {e}"))?
    } else if let Some(encoded) = v
        .get("base64")
        .or_else(|| v.get("data"))
        .and_then(Value::as_str)
    {
        let payload = strip_data_uri_prefix(encoded);
        let raw = base64_decode(payload)
            .map_err(|e| format!("failed to decode screenshot base64: {e}"))?;
        if raw.starts_with(PNG_SIGNATURE) {
            raw
        } else {
            let width = v
                .get("width")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&w| w > 0)
                .ok_or_else(|| "raw screenshot missing valid width".to_string())?;
            let height = v
                .get("height")
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .filter(|&h| h > 0)
                .ok_or_else(|| "raw screenshot missing valid height".to_string())?;
            let expected = (width as usize)
                .saturating_mul(height as usize)
                .saturating_mul(4);
            if raw.len() != expected {
                return Err(format!(
                    "raw screenshot buffer length {} != expected {} for {}x{}",
                    raw.len(),
                    expected,
                    width,
                    height
                ));
            }
            let is_bgra = v
                .get("format")
                .and_then(Value::as_str)
                .is_some_and(|f| f.to_ascii_lowercase().contains("bgra"));
            let mut rgba = raw;
            if is_bgra {
                for px in rgba.chunks_exact_mut(4) {
                    px.swap(0, 2);
                }
            }
            encode_png_rgba(width, height, &rgba)
                .map_err(|e| format!("failed to encode raw screenshot as PNG: {e}"))?
        }
    } else {
        return Err("screenshot response missing 'uri', 'base64', or 'data' field".into());
    };

    let decoded =
        decode_png_rgba(&png_bytes).map_err(|e| format!("invalid screenshot PNG payload: {e}"))?;
    Ok(PpssppFrame {
        png_bytes,
        width: decoded.width,
        height: decoded.height,
        rgba: decoded.rgba,
        captured_at: Instant::now(),
    })
}

fn handle_incoming_json(
    ws: &mut WsClient,
    state: &mut WorkerState,
    text: &str,
    shutdown: &AtomicBool,
    evt_tx: &Sender<PpssppEvent>,
) {
    let Ok(v) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let event_name = v.get("event").and_then(Value::as_str).unwrap_or("");
    let ticket = v.get("ticket").and_then(Value::as_str);

    // Handle error responses (including defensive input protocol fallback).
    if let Some(err_msg) = extract_error_message(&v) {
        if let Some(t) = ticket {
            if let Some(pending) = state.pending_inputs.remove(t) {
                if is_input_compat_error(&err_msg) {
                    let next_mode = match pending.mode {
                        InputProtocolMode::ButtonsMap => Some(InputProtocolMode::SingleButton),
                        InputProtocolMode::SingleButton => Some(InputProtocolMode::SendDownUp),
                        InputProtocolMode::SendDownUp => None,
                    };
                    if let Some(retry_mode) = next_mode {
                        state.input_mode = retry_mode;
                        if let Err(send_err) = send_button_command(
                            ws,
                            state,
                            pending.button,
                            pending.duration_frames,
                            retry_mode,
                            shutdown,
                            evt_tx,
                        ) {
                            let _ = evt_tx.send(PpssppEvent::Error(send_err));
                        }
                        return;
                    }
                }
            } else {
                state.pending_screenshots.remove(t);
                state.pending_state_ops.remove(t);
            }
        }
        let _ = evt_tx.send(PpssppEvent::Error(err_msg));
        return;
    }

    match event_name {
        "version" => {
            if let Some(ver) = value_as_nonempty_string(v.get("version")) {
                state.ppsspp_version = Some(ver);
            }
            let _ = evt_tx.send(PpssppEvent::MetadataUpdated {
                ppsspp_version: state.ppsspp_version.clone(),
                game_id: state.game_id.clone(),
                game_title: state.game_title.clone(),
            });
        }
        "game.status" => {
            let game = v.get("game");
            let new_id = game
                .and_then(|g| {
                    value_as_nonempty_string(g.get("id"))
                        .or_else(|| value_as_nonempty_string(g.get("gameId")))
                })
                .or_else(|| value_as_nonempty_string(v.get("id")))
                .or_else(|| value_as_nonempty_string(v.get("gameId")));
            let new_title = game
                .and_then(|g| {
                    value_as_nonempty_string(g.get("title"))
                        .or_else(|| value_as_nonempty_string(g.get("gameTitle")))
                })
                .or_else(|| value_as_nonempty_string(v.get("title")))
                .or_else(|| value_as_nonempty_string(v.get("gameTitle")));
            if new_id.is_some() {
                state.game_id = new_id;
            }
            if new_title.is_some() {
                state.game_title = new_title;
            }
            let _ = evt_tx.send(PpssppEvent::MetadataUpdated {
                ppsspp_version: state.ppsspp_version.clone(),
                game_id: state.game_id.clone(),
                game_title: state.game_title.clone(),
            });
        }
        "gpu.buffer.screenshot" => {
            if let Some(t) = ticket {
                state.pending_screenshots.remove(t);
            }
            match decode_screenshot_value(&v) {
                Ok(frame) => {
                    let _ = evt_tx.send(PpssppEvent::Screenshot(frame));
                }
                Err(err) => {
                    let _ = evt_tx.send(PpssppEvent::Error(err));
                }
            }
        }
        "input.buttons.press" | "input.buttons.send" => {
            if let Some(t) = ticket {
                state.pending_inputs.remove(t);
            }
            let _ = evt_tx.send(PpssppEvent::InputAck);
        }
        "game.state.save" => {
            let op = ticket
                .and_then(|t| state.pending_state_ops.remove(t))
                .unwrap_or(PendingStateOp::Save {
                    path: None,
                    slot: None,
                });
            emit_state_op_event(op, &v, evt_tx);
        }
        "game.state.load" => {
            let op = ticket
                .and_then(|t| state.pending_state_ops.remove(t))
                .unwrap_or(PendingStateOp::Load {
                    path: None,
                    slot: None,
                });
            emit_state_op_event(op, &v, evt_tx);
        }
        "game.reset" => {
            if let Some(t) = ticket {
                state.pending_state_ops.remove(t);
            }
            let _ = evt_tx.send(PpssppEvent::GameReset);
        }
        _ => {
            if let Some(t) = ticket {
                if state.pending_screenshots.remove(t).is_some() {
                    match decode_screenshot_value(&v) {
                        Ok(frame) => {
                            let _ = evt_tx.send(PpssppEvent::Screenshot(frame));
                        }
                        Err(err) => {
                            let _ = evt_tx.send(PpssppEvent::Error(err));
                        }
                    }
                } else if state.pending_inputs.remove(t).is_some() {
                    let _ = evt_tx.send(PpssppEvent::InputAck);
                } else if let Some(op) = state.pending_state_ops.remove(t) {
                    emit_state_op_event(op, &v, evt_tx);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// PPSSPP Binary Detection & Launcher
// ---------------------------------------------------------------------------

fn find_in_path(names: &[&str]) -> Option<PathBuf> {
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

/// Attempts to locate an installed PPSSPP executable on the current platform.
pub fn detect_ppsspp_binary() -> Option<PathBuf> {
    if let Ok(override_path) = std::env::var("OGW_PPSSPP_BIN") {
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
        let mut candidates = vec![
            PathBuf::from("/Applications/PPSSPPSDL.app/Contents/MacOS/PPSSPPSDL"),
            PathBuf::from("/Applications/PPSSPP.app/Contents/MacOS/PPSSPP"),
        ];
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join("Applications/PPSSPPSDL.app/Contents/MacOS/PPSSPPSDL"));
            candidates.push(h.join("Applications/PPSSPP.app/Contents/MacOS/PPSSPP"));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin/PPSSPPSDL"));
        candidates.push(PathBuf::from("/usr/local/bin/PPSSPPSDL"));
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
        find_in_path(&["PPSSPPSDL", "PPSSPP", "ppsspp"])
    }

    #[cfg(target_os = "linux")]
    {
        find_in_path(&["PPSSPPSDL", "PPSSPPQt", "ppsspp"])
    }

    #[cfg(target_os = "windows")]
    {
        if let Some(found) = find_in_path(&["PPSSPPWindows64.exe", "PPSSPPWindows.exe"]) {
            return Some(found);
        }
        let mut candidates = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let dir = PathBuf::from(base).join("PPSSPP");
                candidates.push(dir.join("PPSSPPWindows64.exe"));
                candidates.push(dir.join("PPSSPPWindows.exe"));
            }
        }
        for p in candidates {
            if p.is_file() {
                return Some(p);
            }
        }
        None
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "windows")))]
    {
        find_in_path(&["PPSSPPSDL", "PPSSPPQt", "ppsspp"])
    }
}

/// Spawns PPSSPP with its WebSocket debugger enabled on `port` and optionally boots `iso_path`.
pub fn launch_ppsspp(binary: &Path, iso_path: Option<&Path>, port: u16) -> Result<Child, String> {
    if binary.as_os_str().is_empty() {
        return Err("PPSSPP executable path is empty".into());
    }
    if !binary.is_file() {
        return Err(format!("PPSSPP executable not found: {}", binary.display()));
    }
    let mut cmd = Command::new(binary);
    cmd.arg(format!("--debugger={port}"));
    if let Some(iso) = iso_path {
        cmd.arg(iso);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn()
        .map_err(|e| format!("failed to launch {}: {e}", binary.display()))
}

// ---------------------------------------------------------------------------
// Sync Config, Action Mapping & Egui Side-by-Side Panel
// ---------------------------------------------------------------------------

/// Controls which player inputs are mirrored to PPSSPP during co-play comparison.
#[derive(Debug, Clone)]
pub struct PpssppSyncConfig {
    pub sync_enabled: bool,
    pub confirm_button: PpssppConfirmButton,
    pub press_duration_frames: u32,
    pub sync_navigation: bool,
    pub sync_cancel: bool,
    pub sync_backlog: bool,
    pub auto_refresh_frame: bool,
    /// When enabled, automatically sends a follow-up confirm press to PPSSPP shortly after
    /// advancing into a new dialogue line so PPSSPP's slower typewriter finishes scrolling
    /// immediately instead of falling one press behind OpenGuyzware.
    pub auto_complete_text: bool,
    /// Release gap (ms) after the advance press hold finishes before sending the follow-up
    /// confirm press that stops PPSSPP text scrolling.
    pub auto_complete_delay_ms: u32,
}

impl Default for PpssppSyncConfig {
    fn default() -> Self {
        Self {
            sync_enabled: false,
            confirm_button: PpssppConfirmButton::Circle,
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

/// Snapshot of OpenGuyzware's dialogue/block state used to keep PPSSPP text scrolling in sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SyncDialogueSnapshot {
    pub in_game: bool,
    pub is_dialogue: bool,
    pub is_wait: bool,
    pub dialogue_key: Option<(usize, usize)>,
    pub typewriter_complete: bool,
    pub total_chars: usize,
    pub pause_ms: u32,
    pub auto_wait: bool,
}

/// Captures the current OpenGuyzware dialogue/wait state from a [`crate::vn_player::VnSession`].
pub fn sync_dialogue_snapshot(vn: &crate::vn_player::VnSession) -> SyncDialogueSnapshot {
    let in_game = vn.core.overlay_mode == ogw_engine::PlayerOverlayMode::InGame
        && !vn.core.inventory_open
        && !vn.core.runtime.backlog_open
        && !vn.core.runtime.ui_hidden;
    let block = vn.core.runtime.block();
    let is_dialogue = in_game && *block == ogw_engine::RuntimeBlock::Dialogue;
    let is_wait = in_game && matches!(block, ogw_engine::RuntimeBlock::Wait { .. });
    if is_dialogue {
        if let Some(ref dlg) = vn.core.runtime.state().dialogue {
            let pause_ms = dlg
                .line
                .segments
                .iter()
                .filter_map(|seg| match seg {
                    ogw_script::TextSegment::Pause { ms } => Some(*ms),
                    _ => None,
                })
                .fold(0u32, u32::saturating_add);
            return SyncDialogueSnapshot {
                in_game: true,
                is_dialogue: true,
                is_wait: false,
                dialogue_key: Some((dlg.script_id, dlg.insn_index)),
                typewriter_complete: dlg.is_typewriter_complete(),
                total_chars: dlg.total_chars,
                pause_ms,
                auto_wait: dlg.auto_wait_ms.is_some(),
            };
        }
    }
    SyncDialogueSnapshot {
        in_game,
        is_dialogue: false,
        is_wait,
        dialogue_key: None,
        typewriter_complete: false,
        total_chars: 0,
        pause_ms: 0,
        auto_wait: false,
    }
}

fn press_hold_duration_ms(press_duration_frames: u32) -> u64 {
    u64::from(press_duration_frames.clamp(1, 20)) * PSP_FRAME_MS
}

/// Returns `true` when `snap` represents a dialogue line long enough to still be scrolling on
/// PPSSPP after `elapsed_ms` (so a follow-up confirm press stops scrolling instead of skipping).
pub fn should_auto_complete_dialogue(snap: SyncDialogueSnapshot, elapsed_ms: u64) -> bool {
    if !snap.in_game || !snap.is_dialogue || snap.dialogue_key.is_none() || snap.auto_wait {
        return false;
    }
    let effective_ms = elapsed_ms.saturating_sub(u64::from(snap.pause_ms));
    let min_chars = ((effective_ms / 33) as usize + 2).max(5);
    snap.total_chars >= min_chars
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PendingAutoComplete {
    dialogue_key: (usize, usize),
    button: PpssppButton,
    due_at: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct QueuedButtonPress {
    button: PpssppButton,
    due_at: Instant,
}

/// Maps an OpenGuyzware `PlayerAction` to its corresponding PSP button according to `cfg`.
pub fn map_player_action_to_ppsspp(
    action: PlayerAction,
    cfg: &PpssppSyncConfig,
) -> Option<PpssppButton> {
    match action {
        PlayerAction::Advance => Some(cfg.confirm_button.confirm_button()),
        PlayerAction::CancelOrHideUi => cfg.sync_cancel.then(|| cfg.confirm_button.cancel_button()),
        PlayerAction::NavigateUp => cfg.sync_navigation.then_some(PpssppButton::Up),
        PlayerAction::NavigateDown => cfg.sync_navigation.then_some(PpssppButton::Down),
        PlayerAction::NavigateLeft => cfg.sync_navigation.then_some(PpssppButton::Left),
        PlayerAction::NavigateRight => cfg.sync_navigation.then_some(PpssppButton::Right),
        PlayerAction::ToggleBacklog => cfg.sync_backlog.then_some(PpssppButton::LTrigger),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Paired Scene / Script Teleport Bookmarks (`PpssppTeleportStore`)
// ---------------------------------------------------------------------------

const BOOKMARKS_ROOT_DIR: &str = "diagnostics/ppsspp-bookmarks";

fn sanitize_component(raw: &str) -> String {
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

/// A paired OpenGuyzware + PPSSPP scene bookmark stored using relative filenames only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PpssppTeleportBookmark {
    pub id: String,
    pub label: String,
    pub disc_id: String,
    pub script_id: usize,
    pub script_stem: String,
    pub pc: usize,
    pub ppsspp_state_file: String,
    pub engine_save_file: String,
    pub created_at_unix_secs: u64,
}

/// Manages paired teleport bookmarks under `diagnostics/ppsspp-bookmarks/<disc_id>/`.
#[derive(Debug, Clone)]
pub struct PpssppTeleportStore {
    base_dir: PathBuf,
    loaded_disc_id: Option<String>,
    bookmarks: Vec<PpssppTeleportBookmark>,
}

impl Default for PpssppTeleportStore {
    fn default() -> Self {
        Self::new(PathBuf::from(BOOKMARKS_ROOT_DIR))
    }
}

impl PpssppTeleportStore {
    pub fn new(base_dir: PathBuf) -> Self {
        Self {
            base_dir,
            loaded_disc_id: None,
            bookmarks: Vec::new(),
        }
    }

    pub fn disc_dir(&self, disc_id: &str) -> PathBuf {
        self.base_dir.join(sanitize_component(disc_id))
    }

    pub fn bookmarks_path(&self, disc_id: &str) -> PathBuf {
        self.disc_dir(disc_id).join("bookmarks.json")
    }

    #[allow(dead_code)]
    pub fn quick_state_path(&self, disc_id: &str) -> PathBuf {
        self.disc_dir(disc_id).join("quicksave.ppst")
    }

    pub fn resolve_state_path(&self, bookmark: &PpssppTeleportBookmark) -> PathBuf {
        self.disc_dir(&bookmark.disc_id)
            .join(&bookmark.ppsspp_state_file)
    }

    pub fn resolve_engine_save_path(&self, bookmark: &PpssppTeleportBookmark) -> PathBuf {
        self.disc_dir(&bookmark.disc_id)
            .join(&bookmark.engine_save_file)
    }

    pub fn loaded_disc_id(&self) -> Option<&str> {
        self.loaded_disc_id.as_deref()
    }

    pub fn bookmarks(&self) -> &[PpssppTeleportBookmark] {
        &self.bookmarks
    }

    pub fn load_for_disc(&mut self, disc_id: &str) {
        let path = self.bookmarks_path(disc_id);
        let loaded = fs::read(&path)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Vec<PpssppTeleportBookmark>>(&bytes).ok())
            .unwrap_or_default();
        self.bookmarks = loaded;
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
    ) -> Option<&PpssppTeleportBookmark> {
        self.bookmarks
            .iter()
            .find(|b| b.disc_id == disc_id && b.script_stem.eq_ignore_ascii_case(script_stem))
    }

    pub fn save_bookmark(
        &mut self,
        disc_id: &str,
        script_id: usize,
        script_stem: &str,
        pc: usize,
        engine_snapshot_json: &[u8],
    ) -> Result<(PpssppTeleportBookmark, PathBuf, PathBuf), String> {
        self.ensure_loaded(disc_id);
        let dir = self.disc_dir(disc_id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create bookmark dir {}: {e}", dir.display()))?;

        let safe_stem = sanitize_component(script_stem);
        let ppsspp_state_file = format!("{safe_stem}.ppst");
        let engine_save_file = format!("{safe_stem}.ogw.json");
        let engine_save_path = dir.join(&engine_save_file);
        let ppsspp_state_path = dir.join(&ppsspp_state_file);

        fs::write(&engine_save_path, engine_snapshot_json)
            .map_err(|e| format!("failed to write engine bookmark snapshot: {e}"))?;

        let created_at_unix_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let bookmark = PpssppTeleportBookmark {
            id: format!("{safe_stem}_pc{pc}"),
            label: format!("{script_stem} @ PC {pc}"),
            disc_id: disc_id.to_string(),
            script_id,
            script_stem: script_stem.to_string(),
            pc,
            ppsspp_state_file,
            engine_save_file,
            created_at_unix_secs,
        };

        self.bookmarks
            .retain(|b| !b.script_stem.eq_ignore_ascii_case(script_stem) && b.id != bookmark.id);
        self.bookmarks.push(bookmark.clone());
        self.persist(disc_id)?;
        Ok((bookmark, engine_save_path, ppsspp_state_path))
    }

    pub fn delete_bookmark(&mut self, disc_id: &str, id: &str) {
        self.ensure_loaded(disc_id);
        let mut removed = Vec::new();
        self.bookmarks.retain(|b| {
            if b.disc_id == disc_id && b.id == id {
                removed.push(b.clone());
                false
            } else {
                true
            }
        });
        for bm in removed {
            let _ = fs::remove_file(self.resolve_state_path(&bm));
            let _ = fs::remove_file(self.resolve_engine_save_path(&bm));
        }
        let _ = self.persist(disc_id);
    }

    fn persist(&self, disc_id: &str) -> Result<(), String> {
        let dir = self.disc_dir(disc_id);
        fs::create_dir_all(&dir)
            .map_err(|e| format!("failed to create bookmark dir {}: {e}", dir.display()))?;
        let json = serde_json::to_vec_pretty(&self.bookmarks)
            .map_err(|e| format!("failed to serialize bookmarks.json: {e}"))?;
        let path = self.bookmarks_path(disc_id);
        fs::write(&path, json).map_err(|e| format!("failed to write bookmarks.json: {e}"))
    }
}

/// Actions requested by controls in the PPSSPP side-by-side sync window.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum PpssppUiAction {
    StepBoth,
    NudgeEngineAdvance,
    OpenFlagBugWithComparison,
    OpenReports,
    PinPairedTeleport,
    LoadPairedTeleport {
        bookmark: PpssppTeleportBookmark,
        engine_save_path: PathBuf,
        ppsspp_state_path: PathBuf,
    },
    SyncQuickSave,
    SyncQuickLoad,
}

/// Persistent desktop UI state for the PPSSPP sync panel.
pub struct PpssppUiState {
    pub panel_open: bool,
    pub host: String,
    pub port_text: String,
    pub binary_path: String,
    pub config: PpssppSyncConfig,
    pub client: PpssppClient,
    pub teleport_store: PpssppTeleportStore,
    pub last_frame: Option<PpssppFrame>,
    pub preview_texture: Option<(egui::TextureId, wgpu::Texture, [u32; 2])>,
    pub last_status: String,
    pub pending_auto_refresh_at: Option<Instant>,
    pub pending_flag_capture: bool,
    preview_dirty: bool,
    child: Option<Child>,
    last_button_sent_at: Option<Instant>,
    queued_presses: VecDeque<QueuedButtonPress>,
    pending_auto_complete: Option<PendingAutoComplete>,
    awaiting_post_wait_dialogue: bool,
    pending_engine_reveal_for: Option<(usize, usize)>,
}

impl Default for PpssppUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl PpssppUiState {
    pub fn new() -> Self {
        let detected = detect_ppsspp_binary()
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        Self {
            panel_open: false,
            host: "127.0.0.1".into(),
            port_text: DEFAULT_PORT.to_string(),
            binary_path: detected,
            config: PpssppSyncConfig::default(),
            client: PpssppClient::new(),
            teleport_store: PpssppTeleportStore::default(),
            last_frame: None,
            preview_texture: None,
            last_status: "Disconnected".into(),
            pending_auto_refresh_at: None,
            pending_flag_capture: false,
            preview_dirty: false,
            child: None,
            last_button_sent_at: None,
            queued_presses: VecDeque::new(),
            pending_auto_complete: None,
            awaiting_post_wait_dialogue: false,
            pending_engine_reveal_for: None,
        }
    }

    pub fn quick_state_path_for_disc(disc_id: &str) -> PathBuf {
        PathBuf::from(BOOKMARKS_ROOT_DIR)
            .join(sanitize_component(disc_id))
            .join("quicksave.ppst")
    }

    pub fn load_bookmarks_for_disc(&mut self, disc_id: &str) {
        self.teleport_store.load_for_disc(disc_id);
    }

    #[allow(dead_code)]
    pub fn find_bookmark_for_script(
        &self,
        disc_id: &str,
        script_stem: &str,
    ) -> Option<&PpssppTeleportBookmark> {
        self.teleport_store.find_for_script(disc_id, script_stem)
    }

    pub fn save_paired_bookmark(
        &mut self,
        disc_id: &str,
        script_id: usize,
        script_stem: &str,
        pc: usize,
        engine_snapshot_json: &[u8],
    ) -> Result<PathBuf, String> {
        let (bookmark, _engine_path, ppsspp_state_path) = self.teleport_store.save_bookmark(
            disc_id,
            script_id,
            script_stem,
            pc,
            engine_snapshot_json,
        )?;
        if self.client.is_connected() {
            self.client.save_state_to_path(ppsspp_state_path.clone());
            self.last_status = format!("Pinned paired teleport '{}'", bookmark.label);
        } else {
            self.last_status = format!(
                "Pinned engine bookmark '{}' (connect PPSSPP to capture .ppst)",
                bookmark.label
            );
        }
        Ok(ppsspp_state_path)
    }

    pub fn teleport_ppsspp_for_script(&mut self, disc_id: &str, script_stem: &str) -> bool {
        if !self.client.is_connected() {
            return false;
        }
        self.teleport_store.ensure_loaded(disc_id);
        let Some(bookmark) = self
            .teleport_store
            .find_for_script(disc_id, script_stem)
            .cloned()
        else {
            return false;
        };
        let state_path = self.teleport_store.resolve_state_path(&bookmark);
        if !state_path.is_file() {
            return false;
        }
        self.teleport_ppsspp_to_state_file(&state_path)
    }

    pub fn teleport_ppsspp_to_state_file(&mut self, path: &Path) -> bool {
        if !self.client.is_connected() || !path.is_file() {
            return false;
        }
        self.clear_pending_text_sync();
        self.client.load_state_from_path(path.to_path_buf());
        if self.panel_open && self.config.auto_refresh_frame {
            self.pending_auto_refresh_at = Some(Instant::now() + AUTO_REFRESH_DELAY);
        }
        let label = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("state.ppst");
        self.last_status = format!("Teleporting PPSSPP to {label}...");
        true
    }

    pub fn delete_bookmark(&mut self, disc_id: &str, id: &str) {
        self.teleport_store.delete_bookmark(disc_id, id);
    }

    pub fn sync_quick_save(&mut self, disc_id: &str) {
        if !self.config.sync_enabled || !self.client.is_connected() {
            return;
        }
        let path = Self::quick_state_path_for_disc(disc_id);
        self.client.save_state_to_path(path);
        self.last_status = format!("Saving PPSSPP quick state for {disc_id}...");
    }

    pub fn sync_quick_load(&mut self, disc_id: &str) {
        if !self.config.sync_enabled || !self.client.is_connected() {
            return;
        }
        let path = Self::quick_state_path_for_disc(disc_id);
        if !path.is_file() {
            self.last_status = format!("No PPSSPP quick state found for {disc_id}");
            return;
        }
        self.clear_pending_text_sync();
        self.client.load_state_from_path(path);
        if self.panel_open && self.config.auto_refresh_frame {
            self.pending_auto_refresh_at = Some(Instant::now() + AUTO_REFRESH_DELAY);
        }
        self.last_status = format!("Loading PPSSPP quick state for {disc_id}...");
    }

    pub fn parsed_port(&self) -> u16 {
        self.port_text
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|&p| p > 0)
            .unwrap_or(DEFAULT_PORT)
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

    fn send_button_now(&mut self, button: PpssppButton, now: Instant) {
        let frames = self.config.press_duration_frames.clamp(1, 20);
        self.client.send_button_press(button, frames);
        self.last_button_sent_at = Some(now);
        if self.panel_open && self.config.auto_refresh_frame {
            let refresh_at = now + AUTO_REFRESH_DELAY;
            self.pending_auto_refresh_at = Some(match self.pending_auto_refresh_at {
                Some(existing) if existing > refresh_at => existing,
                _ => refresh_at,
            });
        }
    }

    fn enqueue_or_send_button_at(&mut self, button: PpssppButton, now: Instant) {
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
        button: PpssppButton,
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
        if !self.client.is_connected() {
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

    /// Mirrors an Advance action (Space/Enter/Click/Gamepad/Step Both) to PPSSPP and keeps
    /// PPSSPP's slower dialogue typewriter aligned with OpenGuyzware via automatic text fill.
    pub fn on_synced_advance(
        &mut self,
        before: SyncDialogueSnapshot,
        after: SyncDialogueSnapshot,
        force_send: bool,
    ) {
        self.on_synced_advance_at(before, after, force_send, Instant::now());
    }

    fn on_synced_advance_at(
        &mut self,
        before: SyncDialogueSnapshot,
        after: SyncDialogueSnapshot,
        force_send: bool,
        now: Instant,
    ) {
        if !self.client.is_connected() || (!force_send && !self.config.sync_enabled) {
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
                // OpenGuyzware was still revealing this exact line and this Advance finished it.
                // The user's confirm press below replaces the pending auto-fill press so PPSSPP
                // receives only ONE stop-scroll press and never skips ahead.
            } else if was_for_before && before.typewriter_complete && !same_dialogue {
                // OpenGuyzware was already complete (e.g. instant text speed) and advanced past
                // `before` before the pending PPSSPP stop-scroll press fired. Flush the stop-scroll
                // press first so PPSSPP finishes `before` before advancing to `after`.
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

        // Send (or cleanly pace-queue) the user's primary confirm press.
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

    /// Observes OpenGuyzware frame ticks so post-Wait dialogue transitions also auto-fill PPSSPP
    /// text and stale pending auto-fill presses are cancelled if the scene changed externally.
    pub fn on_engine_tick(&mut self, prev: SyncDialogueSnapshot, curr: SyncDialogueSnapshot) {
        self.on_engine_tick_at(prev, curr, Instant::now());
    }

    fn on_engine_tick_at(
        &mut self,
        prev: SyncDialogueSnapshot,
        curr: SyncDialogueSnapshot,
        now: Instant,
    ) {
        if !self.client.is_connected() {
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

    pub fn poll_and_update(&mut self) {
        if let Some(ref mut child) = self.child {
            if let Ok(Some(_status)) = child.try_wait() {
                self.child = None;
            }
        }

        for event in self.client.poll() {
            match event {
                PpssppEvent::Connected { .. } => {
                    self.last_status = "Connected (querying PPSSPP metadata...)".into();
                }
                PpssppEvent::MetadataUpdated {
                    ppsspp_version,
                    game_id,
                    game_title,
                } => {
                    let mut parts = Vec::new();
                    if let Some(v) = ppsspp_version {
                        parts.push(format!("PPSSPP {v}"));
                    } else {
                        parts.push("Connected".into());
                    }
                    if let Some(id) = game_id {
                        parts.push(id);
                    }
                    if let Some(title) = game_title {
                        parts.push(title);
                    }
                    self.last_status = parts.join(" • ");
                }
                PpssppEvent::Disconnected => {
                    self.last_status = "Disconnected".into();
                    self.pending_auto_refresh_at = None;
                    self.clear_pending_text_sync();
                }
                PpssppEvent::Error(msg) => {
                    self.last_status = format!("Error: {msg}");
                }
                PpssppEvent::Screenshot(frame) => {
                    self.last_status = format!("Captured {}×{} frame", frame.width, frame.height);
                    self.last_frame = Some(frame);
                    self.preview_dirty = true;
                }
                PpssppEvent::InputAck => {}
                PpssppEvent::StateSaved { message, .. } => {
                    self.last_status = message;
                }
                PpssppEvent::StateLoaded { message, .. } => {
                    self.last_status = message;
                    self.clear_pending_text_sync();
                    if self.panel_open && self.config.auto_refresh_frame {
                        self.pending_auto_refresh_at = Some(Instant::now() + AUTO_REFRESH_DELAY);
                    }
                }
                PpssppEvent::GameReset => {
                    self.last_status = "PPSSPP game reset".into();
                    self.clear_pending_text_sync();
                    if self.panel_open && self.config.auto_refresh_frame {
                        self.pending_auto_refresh_at = Some(Instant::now() + AUTO_REFRESH_DELAY);
                    }
                }
            }
        }

        let now = Instant::now();
        self.flush_due_presses_at(now);

        if let Some(due) = self.pending_auto_refresh_at {
            if now >= due {
                self.pending_auto_refresh_at = None;
                if self.client.is_connected() && self.panel_open && self.config.auto_refresh_frame {
                    self.client.request_screenshot();
                }
            }
        }
    }

    pub fn mirror_player_action(&mut self, action: PlayerAction) {
        if !self.config.sync_enabled || !self.client.is_connected() {
            return;
        }
        if let Some(button) = map_player_action_to_ppsspp(action, &self.config) {
            self.pending_auto_complete = None;
            self.awaiting_post_wait_dialogue = false;
            self.pending_engine_reveal_for = None;
            self.enqueue_or_send_button_at(button, Instant::now());
        }
    }

    #[allow(dead_code)]
    pub fn mirror_advance(&mut self) {
        if !self.config.sync_enabled || !self.client.is_connected() {
            return;
        }
        self.mirror_button(self.config.confirm_button.confirm_button());
    }

    pub fn mirror_button(&mut self, button: PpssppButton) {
        self.clear_pending_text_sync();
        self.send_button_now(button, Instant::now());
    }

    pub fn latest_frame_png(&self) -> Option<&[u8]> {
        self.last_frame.as_ref().map(|f| f.png_bytes.as_slice())
    }

    pub fn launch_and_connect(&mut self, iso_path: Option<&Path>) {
        let port = self.parsed_port();
        let bin = PathBuf::from(self.binary_path.trim());
        match launch_ppsspp(&bin, iso_path, port) {
            Ok(child) => {
                self.child = Some(child);
                self.last_status = format!("Launched PPSSPP, connecting on port {port}...");
                self.client.connect_with_retry(self.host.clone(), port, 15);
            }
            Err(err) => {
                self.last_status = format!("Launch failed: {err}");
            }
        }
    }
}

/// Renders the resizable `PPSSPP Side-by-Side Sync` floating window.
pub fn render_ppsspp_panel<F>(
    ctx: &egui::Context,
    state: &mut PpssppUiState,
    current_iso: Option<&Path>,
    current_disc_id: Option<&str>,
    mut upload_rgba: F,
) -> Option<PpssppUiAction>
where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, egui::TextureId),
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
            let (texture, tex_id) = upload_rgba(frame.width, frame.height, &frame.rgba);
            state.preview_texture = Some((tex_id, texture, [frame.width, frame.height]));
        }
        state.preview_dirty = false;
    }

    let is_connected = state.client.is_connected();
    let is_connecting = matches!(state.client.state(), PpssppConnectionState::Connecting);
    if is_connected
        || is_connecting
        || state.pending_auto_refresh_at.is_some()
        || state.has_pending_text_sync()
    {
        ctx.request_repaint_after(Duration::from_millis(120));
    }

    let mut open = state.panel_open;
    let mut action = None;

    egui::Window::new("PPSSPP Side-by-Side Sync")
        .open(&mut open)
        .resizable(true)
        .collapsible(true)
        .default_width(420.0)
        .min_width(320.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    // Connection Status Header
                    let (dot_color, state_label) = match state.client.state() {
                        PpssppConnectionState::Connected { .. } => {
                            (Color32::from_rgb(76, 196, 112), "Connected")
                        }
                        PpssppConnectionState::Connecting => {
                            (Color32::from_rgb(232, 184, 64), "Connecting")
                        }
                        PpssppConnectionState::Error(_) => {
                            (Color32::from_rgb(220, 88, 88), "Error")
                        }
                        PpssppConnectionState::Disconnected => {
                            (Color32::from_rgb(148, 154, 168), "Disconnected")
                        }
                    };
                    ui.horizontal(|ui| {
                        ui.colored_label(dot_color, "●");
                        ui.label(RichText::new(state_label).strong());
                        if let PpssppConnectionState::Connected {
                            ppsspp_version,
                            game_id,
                            game_title,
                        } = state.client.state()
                        {
                            let mut meta = Vec::new();
                            if let Some(v) = ppsspp_version {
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

                    // Connection & Launcher Controls
                    let tooltip = "In PPSSPP: Settings -> Tools -> Developer Tools -> Allow remote debugger, or click Launch PPSSPP";
                    ui.horizontal(|ui| {
                        ui.label("Host");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.host)
                                .desired_width(130.0)
                                .hint_text("127.0.0.1"),
                        );
                        ui.label("Port");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.port_text)
                                .desired_width(64.0)
                                .hint_text("10256"),
                        );
                        if is_connected || is_connecting {
                            if ui.button("Disconnect").on_hover_text(tooltip).clicked() {
                                state.clear_pending_text_sync();
                                state.client.disconnect();
                                state.last_status = "Disconnected".into();
                            }
                        } else if ui.button("Connect").on_hover_text(tooltip).clicked() {
                            let port = state.parsed_port();
                            state.last_status = format!("Connecting to {}:{}...", state.host, port);
                            state.client.connect(state.host.clone(), port);
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label("Binary");
                        ui.add(
                            egui::TextEdit::singleline(&mut state.binary_path)
                                .desired_width(ui.available_width() - 165.0)
                                .hint_text("Path to PPSSPP executable"),
                        );
                        if ui.button("Browse...").clicked() {
                            if let Some(path) = rfd::FileDialog::new()
                                .set_title("Locate PPSSPP Executable")
                                .pick_file()
                            {
                                state.binary_path = path.display().to_string();
                            }
                        }
                        if ui
                            .button("Launch PPSSPP")
                            .on_hover_text(tooltip)
                            .clicked()
                        {
                            state.launch_and_connect(current_iso);
                        }
                    });

                    ui.separator();

                    // Input Sync Settings
                    ui.checkbox(
                        &mut state.config.sync_enabled,
                        RichText::new("Sync Inputs (Co-Advance)").strong(),
                    );
                    ui.horizontal(|ui| {
                        ui.label("Confirm Button:");
                        for mode in [PpssppConfirmButton::Circle, PpssppConfirmButton::Cross] {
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
                        ui.checkbox(
                            &mut state.config.auto_refresh_frame,
                            "Auto-Refresh Preview",
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        let fill_tip = "Automatically sends a follow-up confirm press to PPSSPP after advancing into a new dialogue line so PPSSPP's slower text scroll finishes immediately instead of falling out of sync.";
                        if ui
                            .checkbox(
                                &mut state.config.auto_complete_text,
                                "Auto-Fill PPSSPP Text",
                            )
                            .on_hover_text(fill_tip)
                            .changed()
                            && !state.config.auto_complete_text
                        {
                            state.clear_pending_text_sync();
                        }
                        ui.add_enabled_ui(state.config.auto_complete_text, |ui| {
                            ui.label("Fill Delay:");
                            ui.add(
                                egui::DragValue::new(&mut state.config.auto_complete_delay_ms)
                                    .range(
                                        MIN_AUTO_COMPLETE_DELAY_MS..=MAX_AUTO_COMPLETE_DELAY_MS,
                                    )
                                    .speed(5.0)
                                    .suffix(" ms"),
                            )
                            .on_hover_text(
                                "Release gap (ms) after the advance button hold before sending the follow-up press to finish PPSSPP text scrolling.",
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
                        action = Some(PpssppUiAction::StepBoth);
                    }
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Nudge Engine").clicked() {
                            action = Some(PpssppUiAction::NudgeEngineAdvance);
                        }
                        if ui
                            .add_enabled(is_connected, egui::Button::new("Grab PPSSPP Frame"))
                            .clicked()
                        {
                            state.client.request_screenshot();
                        }
                        if ui.button("Flag Comparison Bug (Shift+F11)").clicked() {
                            state.pending_flag_capture = true;
                            action = Some(PpssppUiAction::OpenFlagBugWithComparison);
                        }
                        if ui.button("View Reports").clicked() {
                            action = Some(PpssppUiAction::OpenReports);
                        }
                    });

                    ui.separator();

                    // Teleports & Save States
                    egui::CollapsingHeader::new(RichText::new("Teleports & States").strong())
                        .default_open(true)
                        .show(ui, |ui| {
                            let pin_tip = "Saves paired Engine + PPSSPP .ppst so F3 Chapter Jump, Flowchart, and Reports teleport both together!";
                            if ui
                                .add_enabled(
                                    current_disc_id.is_some(),
                                    egui::Button::new("Pin Current Scene Teleport"),
                                )
                                .on_hover_text(pin_tip)
                                .clicked()
                            {
                                action = Some(PpssppUiAction::PinPairedTeleport);
                            }

                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add_enabled(
                                        current_disc_id.is_some(),
                                        egui::Button::new("Sync Q.Save (F5)"),
                                    )
                                    .clicked()
                                {
                                    action = Some(PpssppUiAction::SyncQuickSave);
                                }
                                if ui
                                    .add_enabled(
                                        current_disc_id.is_some(),
                                        egui::Button::new("Sync Q.Load (F9)"),
                                    )
                                    .clicked()
                                {
                                    action = Some(PpssppUiAction::SyncQuickLoad);
                                }
                                if ui
                                    .add_enabled(is_connected, egui::Button::new("Reset PPSSPP"))
                                    .clicked()
                                {
                                    state.clear_pending_text_sync();
                                    state.client.reset_game();
                                    state.last_status = "Resetting PPSSPP...".into();
                                }
                            });

                            ui.add_enabled_ui(is_connected, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new("Slots:").weak().size(11.5));
                                    for slot in 1..=5u32 {
                                        if ui
                                            .small_button(format!("S{slot}"))
                                            .on_hover_text(format!("Save PPSSPP slot {slot}"))
                                            .clicked()
                                        {
                                            state.client.save_state_slot(slot);
                                        }
                                        if ui
                                            .small_button(format!("L{slot}"))
                                            .on_hover_text(format!("Load PPSSPP slot {slot}"))
                                            .clicked()
                                        {
                                            state.clear_pending_text_sync();
                                            state.client.load_state_slot(slot);
                                            if state.panel_open && state.config.auto_refresh_frame {
                                                state.pending_auto_refresh_at =
                                                    Some(Instant::now() + AUTO_REFRESH_DELAY);
                                            }
                                        }
                                    }
                                });
                            });

                            if let Some(disc_id) = current_disc_id {
                                let bookmarks: Vec<PpssppTeleportBookmark> = state
                                    .teleport_store
                                    .bookmarks()
                                    .iter()
                                    .filter(|b| b.disc_id == disc_id)
                                    .cloned()
                                    .collect();
                                if bookmarks.is_empty() {
                                    ui.label(
                                        RichText::new(
                                            "No pinned teleports for this disc yet.",
                                        )
                                        .weak()
                                        .size(11.0),
                                    );
                                } else {
                                    let mut delete_id = None;
                                    for bm in bookmarks {
                                        let eng_path =
                                            state.teleport_store.resolve_engine_save_path(&bm);
                                        let ppsspp_path =
                                            state.teleport_store.resolve_state_path(&bm);
                                        let has_ppst = ppsspp_path.is_file();
                                        ui.horizontal(|ui| {
                                            let label_text = if has_ppst {
                                                bm.label.clone()
                                            } else {
                                                format!("{} (no .ppst)", bm.label)
                                            };
                                            ui.label(RichText::new(label_text).size(11.5));
                                            if ui.small_button("Teleport Both").clicked() {
                                                action = Some(PpssppUiAction::LoadPairedTeleport {
                                                    bookmark: bm.clone(),
                                                    engine_save_path: eng_path,
                                                    ppsspp_state_path: ppsspp_path,
                                                });
                                            }
                                            if ui
                                                .small_button("×")
                                                .on_hover_text("Delete bookmark")
                                                .clicked()
                                            {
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

                    // Virtual PSP Pad (PPSSPP Only)
                    ui.label(RichText::new("Nudge PPSSPP Only").strong());
                    ui.add_enabled_ui(is_connected, |ui| {
                        ui.horizontal(|ui| {
                            for btn in [
                                PpssppButton::Up,
                                PpssppButton::Down,
                                PpssppButton::Left,
                                PpssppButton::Right,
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
                                PpssppButton::Circle,
                                PpssppButton::Cross,
                                PpssppButton::Triangle,
                                PpssppButton::Square,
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
                                PpssppButton::LTrigger,
                                PpssppButton::RTrigger,
                                PpssppButton::Start,
                                PpssppButton::Select,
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

                    // Live PPSSPP Frame Preview
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Live PPSSPP Frame Preview").strong());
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
                        ui.painter().rect_filled(
                            rect,
                            4.0,
                            Color32::from_rgb(24, 26, 32),
                        );
                        ui.painter().text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "No PPSSPP frame captured yet.\nConnect & click \"Grab PPSSPP Frame\".",
                            egui::FontId::proportional(12.0),
                            Color32::from_rgb(168, 174, 188),
                        );
                    }
                });
        });

    state.panel_open = open;
    action
}

// ---------------------------------------------------------------------------
// Unit Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn sha1_rfc3174_and_ws_accept_vectors() {
        let digest = sha1(b"abc");
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(hex, "a9993e364706816aba3e25717850c26c9cd0d89d");

        let accept = compute_ws_accept("dGhlIHNhbXBsZSBub25jZQ==");
        assert_eq!(accept, "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn base64_round_trip_and_padding() {
        let cases: &[&[u8]] = &[
            b"",
            b"f",
            b"fo",
            b"foo",
            b"foob",
            b"fooba",
            b"foobar",
            b"\x00\xff\x80\x7f\x01\xfe",
        ];
        for &raw in cases {
            let enc = base64_encode(raw);
            let dec = base64_decode(&enc).expect("valid base64");
            assert_eq!(dec.as_slice(), raw, "failed for encoded '{enc}'");
        }
        assert!(base64_decode("abc").is_err());
        assert!(base64_decode("ab=c").is_err());
    }

    #[test]
    fn map_player_action_respects_confirm_and_toggles() {
        let mut cfg = PpssppSyncConfig::default();
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::Advance, &cfg),
            Some(PpssppButton::Circle)
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::CancelOrHideUi, &cfg),
            Some(PpssppButton::Cross)
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::NavigateUp, &cfg),
            Some(PpssppButton::Up)
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::ToggleBacklog, &cfg),
            None
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::QuickSave, &cfg),
            None
        );

        cfg.confirm_button = PpssppConfirmButton::Cross;
        cfg.sync_navigation = false;
        cfg.sync_cancel = false;
        cfg.sync_backlog = true;
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::Advance, &cfg),
            Some(PpssppButton::Cross)
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::CancelOrHideUi, &cfg),
            None
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::NavigateDown, &cfg),
            None
        );
        assert_eq!(
            map_player_action_to_ppsspp(PlayerAction::ToggleBacklog, &cfg),
            Some(PpssppButton::LTrigger)
        );
    }

    fn server_read_client_text(stream: &mut TcpStream) -> String {
        let mut h = [0u8; 2];
        stream.read_exact(&mut h).unwrap();
        let masked = (h[1] & 0x80) != 0;
        assert!(masked, "client frames must be masked per RFC 6455");
        let len = match h[1] & 0x7f {
            l @ 0..=125 => l as usize,
            126 => {
                let mut ext = [0u8; 2];
                stream.read_exact(&mut ext).unwrap();
                u16::from_be_bytes(ext) as usize
            }
            _ => {
                let mut ext = [0u8; 8];
                stream.read_exact(&mut ext).unwrap();
                u64::from_be_bytes(ext) as usize
            }
        };
        let mut mask = [0u8; 4];
        stream.read_exact(&mut mask).unwrap();
        let mut payload = vec![0u8; len];
        stream.read_exact(&mut payload).unwrap();
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
        String::from_utf8(payload).unwrap()
    }

    fn server_send_text(stream: &mut TcpStream, text: &str) {
        let bytes = text.as_bytes();
        let mut frame = Vec::with_capacity(bytes.len() + 10);
        frame.push(0x81);
        if bytes.len() <= 125 {
            frame.push(bytes.len() as u8);
        } else if bytes.len() <= u16::MAX as usize {
            frame.push(126);
            frame.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(bytes);
        stream.write_all(&frame).unwrap();
        stream.flush().unwrap();
    }

    #[test]
    fn loopback_mock_ppsspp_ws_round_trip() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();

        // Build deterministic 4x4 RGBA test image encoded as PNG.
        let mut expected_rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                expected_rgba.extend_from_slice(&[x * 60, y * 60, 180, 255]);
            }
        }
        let expected_png = encode_png_rgba(4, 4, &expected_rgba).unwrap();
        let expected_uri = format!("data:image/png;base64,{}", base64_encode(&expected_png));
        let server_rgba_uri = expected_uri.clone();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();

            // Read HTTP Upgrade request.
            let mut req_buf = Vec::new();
            let mut tmp = [0u8; 1024];
            let end = loop {
                let n = stream.read(&mut tmp).unwrap();
                assert!(n > 0);
                req_buf.extend_from_slice(&tmp[..n]);
                if let Some(pos) = find_header_end(&req_buf) {
                    break pos;
                }
            };
            let req = String::from_utf8(req_buf[..end].to_vec()).unwrap();
            assert!(req.starts_with("GET /debugger HTTP/1.1\r\n"));
            let mut key = None;
            let mut proto = None;
            for line in req.split("\r\n").skip(1) {
                if let Some((k, v)) = line.split_once(':') {
                    if k.trim().eq_ignore_ascii_case("sec-websocket-key") {
                        key = Some(v.trim().to_string());
                    } else if k.trim().eq_ignore_ascii_case("sec-websocket-protocol") {
                        proto = Some(v.trim().to_string());
                    }
                }
            }
            assert_eq!(proto.as_deref(), Some(WS_SUBPROTOCOL));
            let accept = compute_ws_accept(&key.expect("missing Sec-WebSocket-Key"));
            let resp = format!(
                "HTTP/1.1 101 Switching Protocols\r\n\
                 Upgrade: websocket\r\n\
                 Connection: Upgrade\r\n\
                 Sec-WebSocket-Accept: {accept}\r\n\
                 Sec-WebSocket-Protocol: {WS_SUBPROTOCOL}\r\n\
                 \r\n"
            );
            stream.write_all(resp.as_bytes()).unwrap();
            stream.flush().unwrap();

            // 1. version
            let msg1: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg1["event"], "version");
            server_send_text(
                &mut stream,
                &json!({"event": "version", "name": "PPSSPP", "version": "v1.18.1"}).to_string(),
            );

            // 2. game.status
            let msg2: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg2["event"], "game.status");
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.status",
                    "game": {"id": "TEST00001", "title": "Mock VN"}
                })
                .to_string(),
            );

            // 3. input.buttons.press
            let msg3: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg3["event"], "input.buttons.press");
            assert_eq!(msg3["buttons"]["circle"], true);
            assert_eq!(msg3["duration"], 5);
            let btn_ticket = msg3["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({"event": "input.buttons.press", "ticket": btn_ticket}).to_string(),
            );

            // 4. gpu.buffer.screenshot
            let msg4: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg4["event"], "gpu.buffer.screenshot");
            let shot_ticket = msg4["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "gpu.buffer.screenshot",
                    "uri": server_rgba_uri,
                    "ticket": shot_ticket
                })
                .to_string(),
            );

            // 5. game.state.save (path)
            let msg5: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg5["event"], "game.state.save");
            assert_eq!(msg5["wait"], true);
            let save_path_str = msg5["path"].as_str().unwrap().to_string();
            assert!(
                Path::new(&save_path_str).is_absolute(),
                "expected absolute save path, got {save_path_str}"
            );
            assert!(save_path_str.ends_with("test_teleport.ppst"));
            let save_ticket = msg5["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.state.save",
                    "path": save_path_str,
                    "ticket": save_ticket
                })
                .to_string(),
            );

            // 6. game.state.load (path)
            let msg6: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg6["event"], "game.state.load");
            assert_eq!(msg6["wait"], true);
            let load_path_str = msg6["path"].as_str().unwrap().to_string();
            assert!(Path::new(&load_path_str).is_absolute());
            assert!(load_path_str.ends_with("test_teleport.ppst"));
            let load_ticket = msg6["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.state.load",
                    "path": load_path_str,
                    "ticket": load_ticket
                })
                .to_string(),
            );

            // 7. game.state.save (slot) & game.state.load (slot)
            let msg7: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg7["event"], "game.state.save");
            assert_eq!(msg7["slot"], 2);
            assert_eq!(msg7["wait"], true);
            let save_slot_ticket = msg7["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.state.save",
                    "slot": 2,
                    "ticket": save_slot_ticket
                })
                .to_string(),
            );

            let msg8: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg8["event"], "game.state.load");
            assert_eq!(msg8["slot"], 2);
            assert_eq!(msg8["wait"], true);
            let load_slot_ticket = msg8["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.state.load",
                    "slot": 2,
                    "ticket": load_slot_ticket
                })
                .to_string(),
            );

            // 8. game.reset
            let msg9: Value = serde_json::from_str(&server_read_client_text(&mut stream)).unwrap();
            assert_eq!(msg9["event"], "game.reset");
            let reset_ticket = msg9["ticket"].as_str().unwrap().to_string();
            server_send_text(
                &mut stream,
                &json!({
                    "event": "game.reset",
                    "ticket": reset_ticket
                })
                .to_string(),
            );

            // 9. Wait for client Close frame and echo Close back cleanly.
            let mut close_hdr = [0u8; 2];
            if stream.read_exact(&mut close_hdr).is_ok() && (close_hdr[0] & 0x0f) == 0x8 {
                let len = (close_hdr[1] & 0x7f) as usize;
                let mut rest = vec![0u8; len + if (close_hdr[1] & 0x80) != 0 { 4 } else { 0 }];
                let _ = stream.read_exact(&mut rest);
                let _ = stream.write_all(&[0x88, 0x02, 0x03, 0xe8]);
                let _ = stream.flush();
            }
        });

        let mut client = PpssppClient::new();
        client.connect("127.0.0.1".into(), port);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_connected = false;
        let mut saw_metadata = false;
        let mut saw_input_ack = false;
        let mut got_frame = None;
        let mut saw_saved_path = false;
        let mut saw_loaded_path = false;
        let mut saw_saved_slot = false;
        let mut saw_loaded_slot = false;
        let mut saw_reset = false;
        let mut sent_actions = false;

        let rel_test_state = PathBuf::from("test_teleport.ppst");

        while Instant::now() < deadline {
            if client.is_connected() && !sent_actions {
                client.send_button_press(PpssppButton::Circle, 5);
                client.request_screenshot();
                client.save_state_to_path(rel_test_state.clone());
                client.load_state_from_path(rel_test_state.clone());
                client.save_state_slot(2);
                client.load_state_slot(2);
                client.reset_game();
                sent_actions = true;
            }
            for evt in client.poll() {
                match evt {
                    PpssppEvent::Connected { .. } => saw_connected = true,
                    PpssppEvent::MetadataUpdated {
                        ppsspp_version,
                        game_id,
                        game_title,
                    } => {
                        if ppsspp_version.as_deref() == Some("v1.18.1")
                            && game_id.as_deref() == Some("TEST00001")
                            && game_title.as_deref() == Some("Mock VN")
                        {
                            saw_metadata = true;
                        }
                    }
                    PpssppEvent::InputAck => saw_input_ack = true,
                    PpssppEvent::Screenshot(frame) => got_frame = Some(frame),
                    PpssppEvent::StateSaved { path, slot, .. } => {
                        if slot == Some(2) {
                            saw_saved_slot = true;
                        } else if path
                            .as_deref()
                            .is_some_and(|p| p.is_absolute() && p.ends_with("test_teleport.ppst"))
                        {
                            saw_saved_path = true;
                        }
                    }
                    PpssppEvent::StateLoaded { path, slot, .. } => {
                        if slot == Some(2) {
                            saw_loaded_slot = true;
                        } else if path
                            .as_deref()
                            .is_some_and(|p| p.is_absolute() && p.ends_with("test_teleport.ppst"))
                        {
                            saw_loaded_path = true;
                        }
                    }
                    PpssppEvent::GameReset => saw_reset = true,
                    PpssppEvent::Error(e) => panic!("unexpected client error: {e}"),
                    PpssppEvent::Disconnected => {}
                }
            }
            if saw_connected
                && saw_metadata
                && saw_input_ack
                && got_frame.is_some()
                && saw_saved_path
                && saw_loaded_path
                && saw_saved_slot
                && saw_loaded_slot
                && saw_reset
            {
                break;
            }
            thread::sleep(Duration::from_millis(15));
        }

        client.disconnect();
        server.join().unwrap();

        assert!(saw_connected, "expected Connected event");
        assert!(saw_metadata, "expected MetadataUpdated event");
        assert!(saw_input_ack, "expected InputAck event");
        assert!(saw_saved_path, "expected StateSaved (path) event");
        assert!(saw_loaded_path, "expected StateLoaded (path) event");
        assert!(saw_saved_slot, "expected StateSaved (slot 2) event");
        assert!(saw_loaded_slot, "expected StateLoaded (slot 2) event");
        assert!(saw_reset, "expected GameReset event");
        let frame = got_frame.expect("expected Screenshot event");
        assert_eq!(frame.width, 4);
        assert_eq!(frame.height, 4);
        assert_eq!(frame.rgba, expected_rgba);
        assert_eq!(frame.png_bytes, expected_png);
    }

    #[test]
    fn teleport_bookmark_store_round_trip_and_relative_paths() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let temp_root = std::env::temp_dir().join(format!(
            "ogw_ppsspp_bookmarks_test_{}_{}",
            std::process::id(),
            nonce
        ));
        let _ = fs::remove_dir_all(&temp_root);

        let mut store = PpssppTeleportStore::new(temp_root.clone());
        let snapshot = br#"{"script_id":7,"pc":42}"#;
        let (bm, eng_path, ppst_path) = store
            .save_bookmark("TEST00001", 7, "_0001AAA0", 42, snapshot)
            .expect("save bookmark");

        assert_eq!(bm.id, "_0001AAA0_pc42");
        assert_eq!(bm.ppsspp_state_file, "_0001AAA0.ppst");
        assert_eq!(bm.engine_save_file, "_0001AAA0.ogw.json");
        assert!(!Path::new(&bm.ppsspp_state_file).is_absolute());
        assert!(!Path::new(&bm.engine_save_file).is_absolute());
        assert!(!bm.ppsspp_state_file.contains(['/', '\\']));
        assert!(!bm.engine_save_file.contains(['/', '\\']));
        assert_eq!(fs::read(&eng_path).unwrap(), snapshot);
        assert!(ppst_path.ends_with(Path::new("TEST00001").join("_0001AAA0.ppst")));

        // Verify persisted bookmarks.json contains only relative filenames.
        let raw_json = fs::read_to_string(store.bookmarks_path("TEST00001")).unwrap();
        let parsed: Vec<PpssppTeleportBookmark> = serde_json::from_str(&raw_json).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].ppsspp_state_file, "_0001AAA0.ppst");
        assert_eq!(parsed[0].engine_save_file, "_0001AAA0.ogw.json");
        assert!(!raw_json.contains(&temp_root.to_string_lossy().to_string()));

        // Reload in a fresh store and test lookup (exact + case-insensitive).
        let mut reloaded = PpssppTeleportStore::new(temp_root.clone());
        reloaded.load_for_disc("TEST00001");
        let found = reloaded
            .find_for_script("TEST00001", "_0001aaa0")
            .expect("should find bookmark case-insensitively");
        assert_eq!(found.id, "_0001AAA0_pc42");
        assert_eq!(found.script_id, 7);
        assert_eq!(found.pc, 42);

        // Delete removes bookmark and associated engine snapshot file.
        reloaded.delete_bookmark("TEST00001", &found.id.clone());
        assert!(reloaded.find_for_script("TEST00001", "_0001AAA0").is_none());
        assert!(!eng_path.exists());

        let mut after_delete = PpssppTeleportStore::new(temp_root.clone());
        after_delete.load_for_disc("TEST00001");
        assert!(after_delete.bookmarks().is_empty());

        let _ = fs::remove_dir_all(&temp_root);
    }

    fn make_mock_ui_state(
        confirm: PpssppConfirmButton,
        sync_enabled: bool,
    ) -> (PpssppUiState, Receiver<WorkerCmd>) {
        let mut ui = PpssppUiState::new();
        let (tx, rx) = mpsc::channel();
        ui.client.connected_flag.store(true, Ordering::Release);
        ui.client.cmd_tx = Some(tx);
        ui.config.sync_enabled = sync_enabled;
        ui.config.confirm_button = confirm;
        ui.panel_open = true;
        (ui, rx)
    }

    fn drain_button_presses(rx: &Receiver<WorkerCmd>) -> Vec<PpssppButton> {
        let mut out = Vec::new();
        while let Ok(cmd) = rx.try_recv() {
            if let WorkerCmd::PressButton { button, .. } = cmd {
                out.push(button);
            }
        }
        out
    }

    fn dlg_snap(
        script_id: usize,
        insn_index: usize,
        total_chars: usize,
        typewriter_complete: bool,
    ) -> SyncDialogueSnapshot {
        SyncDialogueSnapshot {
            in_game: true,
            is_dialogue: true,
            is_wait: false,
            dialogue_key: Some((script_id, insn_index)),
            typewriter_complete,
            total_chars,
            pause_ms: 0,
            auto_wait: false,
        }
    }

    #[test]
    fn auto_complete_dialogue_sends_followup_press_and_reveals_engine() {
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Cross, true);
        let t0 = Instant::now();
        let before = dlg_snap(0, 10, 24, true);
        let after = dlg_snap(0, 12, 32, false);

        ui.on_synced_advance_at(before, after, false, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        assert!(ui.has_pending_text_sync());
        assert_eq!(ui.take_pending_engine_reveal(), None);

        // Before hold + delay expires, nothing extra is sent yet.
        let before_due = t0 + Duration::from_millis(120);
        ui.flush_due_presses_at(before_due);
        assert!(drain_button_presses(&rx).is_empty());

        // Once hold (4 * 17 = 68ms) + delay (90ms) = 158ms elapses, follow-up press fires
        // and requests simultaneous OpenGuyzware typewriter completion on the same line.
        let at_due = t0 + Duration::from_millis(158);
        ui.flush_due_presses_at(at_due);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        assert_eq!(ui.take_pending_engine_reveal(), Some((0, 12)));
        assert!(!ui.has_pending_text_sync());

        // Auto-refresh is scheduled AFTER the follow-up press completes.
        assert!(
            ui.pending_auto_refresh_at
                .is_some_and(|r| r >= at_due + AUTO_REFRESH_DELAY),
            "preview refresh should wait until after the auto-fill press"
        );
    }

    #[test]
    fn early_manual_advance_revealing_same_line_cancels_pending_auto_fill() {
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Circle, true);
        let t0 = Instant::now();
        let line1 = dlg_snap(0, 10, 20, true);
        let line2_typing = dlg_snap(0, 12, 35, false);
        let line2_done = dlg_snap(0, 12, 35, true);

        ui.on_synced_advance_at(line1, line2_typing, false, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Circle]);

        // User presses Advance again at t=60ms while OpenGuyzware is still scrolling line 2.
        // OGW finishes revealing line 2 without advancing to line 3.
        let t1 = t0 + Duration::from_millis(60);
        ui.on_synced_advance_at(line2_typing, line2_done, false, t1);

        // The second press is paced cleanly after hold+release gap (118ms) and no 3rd press fires.
        ui.flush_due_presses_at(t0 + Duration::from_millis(117));
        assert!(drain_button_presses(&rx).is_empty());
        ui.flush_due_presses_at(t0 + Duration::from_millis(118));
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Circle]);

        // Advance well past original auto-fill deadline — must NOT send a 3rd press!
        ui.flush_due_presses_at(t0 + Duration::from_millis(500));
        assert!(drain_button_presses(&rx).is_empty());
        assert!(!ui.has_pending_text_sync());
    }

    #[test]
    fn rapid_advance_with_instant_engine_text_flushes_stop_scroll_before_next_advance() {
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Cross, true);
        let t0 = Instant::now();
        let line1 = dlg_snap(0, 10, 20, true);
        let line2 = dlg_snap(0, 12, 30, true);
        let line3 = dlg_snap(0, 14, 28, true);

        // Advance line 1 -> line 2 (press #1 sent immediately).
        ui.on_synced_advance_at(line1, line2, false, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);

        // User rapidly presses Advance again at t=50ms (before line 2's auto-fill press fired).
        // Because OGW already finished line 2 and moved to line 3, PPSSPP must receive:
        //   press #2 (stop scrolling line 2),
        //   press #3 (advance to line 3),
        //   press #4 (stop scrolling line 3).
        ui.on_synced_advance_at(line2, line3, false, t0 + Duration::from_millis(50));

        let mut total = 1usize;
        let mut t = t0 + Duration::from_millis(50);
        for _ in 0..20 {
            t += Duration::from_millis(40);
            ui.flush_due_presses_at(t);
            total += drain_button_presses(&rx).len();
        }
        assert_eq!(total, 4);
        assert_eq!(ui.take_pending_engine_reveal(), Some((0, 14)));
        assert!(!ui.has_pending_text_sync());
    }

    #[test]
    fn auto_complete_skips_short_lines_auto_wait_and_non_dialogue_blocks() {
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Circle, true);
        let t0 = Instant::now();
        let prev = dlg_snap(0, 10, 24, true);

        // 1. Ultra-short 3-char interjection ("「…」") must NOT trigger a follow-up press.
        let short_line = dlg_snap(0, 12, 3, false);
        ui.on_synced_advance_at(prev, short_line, false, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Circle]);
        ui.flush_due_presses_at(t0 + Duration::from_secs(1));
        assert!(drain_button_presses(&rx).is_empty());

        // 2. Choice / Movie / non-dialogue block must NOT trigger a follow-up press.
        let choice = SyncDialogueSnapshot {
            in_game: true,
            is_dialogue: false,
            is_wait: false,
            dialogue_key: None,
            ..Default::default()
        };
        let t1 = t0 + Duration::from_secs(2);
        ui.on_synced_advance_at(prev, choice, false, t1);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Circle]);
        ui.flush_due_presses_at(t1 + Duration::from_secs(1));
        assert!(drain_button_presses(&rx).is_empty());

        // 3. Auto-wait dialogue (`mode == 2`) must NOT trigger a follow-up press.
        let mut auto_dlg = dlg_snap(0, 14, 30, false);
        auto_dlg.auto_wait = true;
        let t2 = t1 + Duration::from_secs(2);
        ui.on_synced_advance_at(prev, auto_dlg, false, t2);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Circle]);
        ui.flush_due_presses_at(t2 + Duration::from_secs(1));
        assert!(drain_button_presses(&rx).is_empty());
    }

    #[test]
    fn post_wait_dialogue_entry_arms_and_fires_auto_fill_while_wait_to_choice_disarms() {
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Cross, true);
        let t0 = Instant::now();
        let line1 = dlg_snap(0, 10, 24, true);
        let wait_snap = SyncDialogueSnapshot {
            in_game: true,
            is_dialogue: false,
            is_wait: true,
            dialogue_key: None,
            ..Default::default()
        };
        let line2 = dlg_snap(0, 15, 28, false);

        // Advance lands on a script Wait -> sends Press #1, arms post-wait auto-fill.
        ui.on_synced_advance_at(line1, wait_snap, false, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        ui.flush_due_presses_at(t0 + Duration::from_millis(400));
        assert!(drain_button_presses(&rx).is_empty());

        // Wait finishes at t=500ms and enters Dialogue line 2.
        let t_enter = t0 + Duration::from_millis(500);
        ui.on_engine_tick_at(wait_snap, line2, t_enter);
        ui.flush_due_presses_at(t_enter + Duration::from_millis(100));
        assert!(drain_button_presses(&rx).is_empty());
        ui.flush_due_presses_at(t_enter + Duration::from_millis(160));
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        assert_eq!(ui.take_pending_engine_reveal(), Some((0, 15)));

        // If a Wait finishes into Choice instead of Dialogue, it disarms cleanly with no press.
        let t2 = t_enter + Duration::from_secs(1);
        ui.on_synced_advance_at(line2, wait_snap, false, t2);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        let choice = SyncDialogueSnapshot {
            in_game: true,
            is_dialogue: false,
            is_wait: false,
            dialogue_key: None,
            ..Default::default()
        };
        ui.on_engine_tick_at(wait_snap, choice, t2 + Duration::from_millis(300));
        ui.flush_due_presses_at(t2 + Duration::from_secs(1));
        assert!(drain_button_presses(&rx).is_empty());
    }

    #[test]
    fn step_both_works_with_sync_disabled_and_toggle_off_disables_auto_fill() {
        // Step Both (`force_send = true`) auto-fills even when `sync_enabled = false`.
        let (mut ui, rx) = make_mock_ui_state(PpssppConfirmButton::Cross, false);
        let t0 = Instant::now();
        let line1 = dlg_snap(0, 10, 20, true);
        let line2 = dlg_snap(0, 12, 30, false);
        ui.on_synced_advance_at(line1, line2, true, t0);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        ui.flush_due_presses_at(t0 + Duration::from_millis(200));
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);

        // Turning `auto_complete_text` off suppresses follow-up presses cleanly.
        ui.config.auto_complete_text = false;
        let t1 = t0 + Duration::from_secs(1);
        let line3 = dlg_snap(0, 14, 30, false);
        ui.on_synced_advance_at(line2, line3, true, t1);
        assert_eq!(drain_button_presses(&rx), vec![PpssppButton::Cross]);
        ui.flush_due_presses_at(t1 + Duration::from_secs(1));
        assert!(drain_button_presses(&rx).is_empty());
    }
}
