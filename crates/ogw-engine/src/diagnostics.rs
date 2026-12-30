//! Runtime diagnostics. The VM keeps compact history even when detailed tracing
//! is disabled. The warning journal is independent of the mixed event ring.
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ogw_script::{IrOp, LayerSlot, TextSegment, VarScope};
use ogw_vfs::EngineGeneration;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{AssetResolutionStats, SceneRuntime, SceneState};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Trace,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticCategory {
    Vm,
    Asset,
    Audio,
    Portrait,
    Video,
    Render,
    Save,
    Translation,
    Subsystem,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DiagnosticEvent {
    pub seq: u64,
    /// Milliseconds since the runtime diagnostics session began.
    pub timestamp_ms: u64,
    pub script_id: usize,
    pub script_stem: String,
    pub pc: usize,
    pub severity: DiagnosticSeverity,
    pub category: DiagnosticCategory,
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context: Option<Value>,
}

#[derive(Debug, Clone)]
pub struct DiagnosticConfig {
    pub min_level: DiagnosticSeverity,
    pub ring_capacity: usize,
    pub trace_vm: bool,
    pub log_file: Option<PathBuf>,
    pub stderr_mirror: bool,
    pub jsonl_format: bool,
}

impl Default for DiagnosticConfig {
    fn default() -> Self {
        Self {
            min_level: DiagnosticSeverity::Info,
            ring_capacity: 512,
            trace_vm: false,
            log_file: None,
            stderr_mirror: false,
            jsonl_format: false,
        }
    }
}

impl DiagnosticConfig {
    pub fn from_env() -> Self {
        Self::from_values(
            std::env::var("OGW_LOG").ok().as_deref(),
            std::env::var_os("OGW_LOG_FILE")
                .filter(|p| !p.is_empty())
                .map(PathBuf::from),
            std::env::var("OGW_TRACE_VM").is_ok_and(|s| s == "1"),
        )
    }

    pub fn from_values(level: Option<&str>, log_file: Option<PathBuf>, trace_vm: bool) -> Self {
        use DiagnosticSeverity::*;
        let min_level = match level.map(str::to_ascii_lowercase).as_deref() {
            Some("trace" | "debug") => Trace,
            Some("warn") => Warn,
            Some("error") => Error,
            _ if trace_vm && level.is_none() => Trace,
            _ => Info,
        };
        let jsonl_format = log_file
            .as_ref()
            .and_then(|p| p.extension())
            .is_some_and(|s| s.eq_ignore_ascii_case("jsonl"));
        Self {
            min_level,
            trace_vm: trace_vm || min_level == Trace,
            log_file,
            stderr_mirror: level.is_some() || trace_vm,
            jsonl_format,
            ..Self::default()
        }
    }

    /// Check both output destinations before opening the log or writing a report.
    /// Inputs are mounted disc images or extracted disc directories.
    pub fn validate_paths(&self, inputs: &[PathBuf], json_out: Option<&Path>) -> io::Result<()> {
        let mut log = None;
        for (label, path) in [("log", self.log_file.as_deref()), ("JSON", json_out)] {
            let Some(path) = path else { continue };
            let destination = resolved_path(path)?;
            if destination.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{label} output is a directory: {}", path.display()),
                ));
            }
            for input in inputs {
                let source = resolved_path(input)?;
                if same_file(&destination, &source)
                    || (source.is_dir() && destination.starts_with(&source))
                {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        format!(
                            "{label} output {} conflicts with input {}",
                            path.display(),
                            input.display()
                        ),
                    ));
                }
            }
            if log
                .as_deref()
                .is_some_and(|other| same_file(&destination, other))
            {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "log and JSON outputs must be different files: {}",
                        path.display()
                    ),
                ));
            }
            log = Some(destination);
        }
        Ok(())
    }
}

// New files cannot be canonicalized directly. Resolve the existing ancestors
// (including symlinks) and then reattach the absent components.
fn resolved_path(path: &Path) -> io::Result<PathBuf> {
    let absolute = std::path::absolute(path)?;
    for ancestor in absolute.ancestors() {
        match ancestor.canonicalize() {
            Ok(mut base) => {
                for part in absolute.strip_prefix(ancestor).unwrap().components() {
                    match part {
                        std::path::Component::ParentDir => {
                            base.pop();
                        }
                        other => base.push(other),
                    }
                }
                return Ok(base);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && !ancestor.is_symlink() => {}
            Err(e) => return Err(e),
        }
    }
    Ok(absolute)
}

fn same_file(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    if let (Ok(a), Ok(b)) = (a.metadata(), b.metadata()) {
        use std::os::unix::fs::MetadataExt;
        return (a.dev(), a.ino()) == (b.dev(), b.ino());
    }
    #[cfg(any(target_os = "macos", windows))]
    if a.as_os_str().eq_ignore_ascii_case(b.as_os_str()) {
        return true;
    }
    false
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct DiagnosticCounters {
    pub warnings: usize,
    pub errors: usize,
    pub missing_assets: usize,
    pub audio_errors: usize,
    pub portrait_anomalies: usize,
    pub unhandled_ops: usize,
    pub blank_dialogue_frames: usize,
    pub nan_transforms: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VmVarWrite {
    pub scope: VarScope,
    pub var_id: u32,
    pub old_value: i32,
    pub new_value: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VmBranch {
    pub expression: Option<String>,
    pub result: bool,
    pub target_pc: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VmTraceEntry {
    pub script_id: usize,
    pub pc: usize,
    pub opcode: Option<u16>,
    /// Expanded IR and expression strings are only formatted when requested.
    pub ir: Option<String>,
    pub var_write: Option<VmVarWrite>,
    pub branch: Option<VmBranch>,
}

impl VmTraceEntry {
    pub fn summary(&self) -> String {
        let mut line = format!("{}:{} ", self.script_id, self.pc);
        if let Some(code) = self.opcode {
            line.push_str(&format!("OP {code} "));
        }
        if let Some(v) = &self.var_write {
            line.push_str(&format!(
                "{:?}[{}] {}→{}",
                v.scope, v.var_id, v.old_value, v.new_value
            ));
        } else if let Some(b) = &self.branch {
            line.push_str(&format!("{} → {}", b.result, b.target_pc));
        } else if let Some(ir) = &self.ir {
            line.push_str(ir);
        }
        line
    }
}

const HISTORY: usize = 128;

pub struct RuntimeDiagnostics {
    config: DiagnosticConfig,
    started: Instant,
    seq: u64,
    script_id: usize,
    script_stem: String,
    pc: usize,
    stream: Option<File>,
    stream_error: Option<String>,
    resolved_count: usize,
    callback: Option<fn(&DiagnosticEvent)>,
    events: VecDeque<DiagnosticEvent>,
    journal: VecDeque<DiagnosticEvent>,
    retain_all: bool,
    trace: VecDeque<VmTraceEntry>,
    pub counters: DiagnosticCounters,
    last_dialogue: Option<(usize, usize, bool)>,
    // Active anomalies are marked on each pass. Avoid logging every animation frame.
    anomalies: Vec<(&'static str, u32, &'static str, bool)>,
}

pub type DiagnosticSink = RuntimeDiagnostics;

impl Default for RuntimeDiagnostics {
    fn default() -> Self {
        Self::new(DiagnosticConfig::default())
    }
}

impl RuntimeDiagnostics {
    pub fn new(config: DiagnosticConfig) -> Self {
        let mut diagnostics = Self {
            config: DiagnosticConfig::default(),
            started: Instant::now(),
            seq: 0,
            script_id: 0,
            script_stem: String::new(),
            pc: 0,
            stream: None,
            stream_error: None,
            resolved_count: 0,
            callback: None,
            events: VecDeque::new(),
            journal: VecDeque::new(),
            retain_all: false,
            trace: VecDeque::with_capacity(HISTORY),
            counters: DiagnosticCounters::default(),
            last_dialogue: None,
            anomalies: Vec::new(),
        };
        diagnostics.configure(config);
        diagnostics
    }

    pub fn configure(&mut self, config: DiagnosticConfig) {
        self.events
            .drain(..self.events.len().saturating_sub(config.ring_capacity));
        self.config = config;
        self.retain_all_warnings(self.retain_all);
        self.stream_error = None;
        self.stream = self.config.log_file.as_ref().and_then(|path| {
            OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .map_err(|e| {
                    let err = format!("Cannot open diagnostic log {}: {e}", path.display());
                    eprintln!("{err}");
                    self.stream_error = Some(err);
                })
                .ok()
        });
    }

    pub fn stream_error(&self) -> Option<&str> {
        self.stream_error.as_deref()
    }
    pub fn config(&self) -> &DiagnosticConfig {
        &self.config
    }
    pub fn events(&self) -> &VecDeque<DiagnosticEvent> {
        &self.events
    }
    pub fn trace(&self) -> &VecDeque<VmTraceEntry> {
        &self.trace
    }
    pub fn warnings_and_errors(&self) -> &VecDeque<DiagnosticEvent> {
        &self.journal
    }
    /// Opt into a lossless journal for finite headless runs.
    pub fn retain_all_warnings(&mut self, enabled: bool) {
        self.retain_all = enabled;
        if !enabled {
            self.journal
                .drain(..self.journal.len().saturating_sub(self.config.ring_capacity));
        }
    }
    pub fn set_warning_callback(&mut self, callback: fn(&DiagnosticEvent)) {
        self.callback = Some(callback);
    }

    pub fn emit(
        &mut self,
        severity: DiagnosticSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: impl Into<String>,
    ) {
        self.emit_with_context(severity, category, code, message, None);
    }

    pub fn emit_with_context(
        &mut self,
        severity: DiagnosticSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: impl Into<String>,
        context: Option<Value>,
    ) {
        use DiagnosticSeverity::*;
        let enabled = severity >= self.config.min_level;
        if !enabled && severity < Warn {
            return;
        }
        self.seq += 1;
        let event = DiagnosticEvent {
            seq: self.seq,
            timestamp_ms: self.started.elapsed().as_millis() as u64,
            script_id: self.script_id,
            script_stem: self.script_stem.clone(),
            pc: self.pc,
            severity,
            category,
            code: code.to_string(),
            message: message.into(),
            context,
        };
        let capacity = self.config.ring_capacity;
        if severity >= Warn {
            if severity == Error {
                self.counters.errors += 1;
            } else {
                self.counters.warnings += 1;
            }
            if category == DiagnosticCategory::Audio {
                self.counters.audio_errors += 1;
            }
            if category == DiagnosticCategory::Portrait {
                self.counters.portrait_anomalies += 1;
            }
            if code == "unhandled_op" {
                self.counters.unhandled_ops += 1;
            }
            if code == "nan_transform" {
                self.counters.nan_transforms += 1;
            }
            if code == "missing_asset" {
                self.counters.missing_assets += 1;
            }
            if self.retain_all || capacity > 0 {
                if !self.retain_all && self.journal.len() >= capacity {
                    self.journal.pop_front();
                }
                self.journal.push_back(event.clone());
            }
            if let Some(cb) = self.callback {
                cb(&event);
            }
        }
        if !enabled {
            return;
        }
        if self.stream.is_some() || self.config.stderr_mirror {
            let mut line = if self.config.jsonl_format {
                serde_json::to_string(&event).expect("diagnostic events contain JSON values")
            } else {
                format!(
                    "[{} +{}ms {:?} {:?}] {}#{}:{} {} {}",
                    event.seq,
                    event.timestamp_ms,
                    severity,
                    category,
                    event.script_stem,
                    event.script_id,
                    event.pc,
                    code,
                    event.message
                )
            };
            line.push('\n');
            if self.config.stderr_mirror {
                eprint!("{line}");
            }
            if let Some(file) = &mut self.stream {
                if let Err(e) = file.write_all(line.as_bytes()) {
                    eprintln!("Cannot write diagnostic log: {e}");
                    self.stream_error = Some(e.to_string());
                    self.stream = None;
                }
            }
        }
        if capacity > 0 {
            if self.events.len() >= capacity {
                self.events.pop_front();
            }
            self.events.push_back(event);
        }
    }

    pub(crate) fn new_disc(&mut self) {
        self.trace.clear();
        self.anomalies.clear();
        self.resolved_count = 0;
    }

    pub(crate) fn script(&mut self, id: usize, stem: &str) {
        self.script_id = id;
        self.pc = 0;
        self.script_stem.clear();
        self.script_stem.push_str(stem);
        self.last_dialogue = None;
        self.emit(
            DiagnosticSeverity::Info,
            DiagnosticCategory::Vm,
            "script_jump",
            stem,
        );
    }

    pub(crate) fn step(&mut self, id: usize, pc: usize, opcode: Option<u16>, op: &IrOp) {
        self.script_id = id;
        self.pc = pc;
        if self.trace.len() == HISTORY {
            self.trace.pop_front();
        }
        let ir = self.config.trace_vm.then(|| format!("{op:?}"));
        if let Some(op) = &ir {
            self.emit_with_context(
                DiagnosticSeverity::Trace,
                DiagnosticCategory::Vm,
                "ir_step",
                op,
                Some(json!({"opcode":opcode})),
            );
        }
        self.trace.push_back(VmTraceEntry {
            script_id: id,
            pc,
            opcode,
            ir,
            var_write: None,
            branch: None,
        });
    }

    pub(crate) fn var_write(
        &mut self,
        scope: VarScope,
        var_id: u32,
        old_value: i32,
        new_value: i32,
    ) {
        if let Some(op) = self.trace.back_mut() {
            op.var_write = Some(VmVarWrite {
                scope,
                var_id,
                old_value,
                new_value,
            });
        }
        if self.config.trace_vm {
            self.emit_with_context(
                DiagnosticSeverity::Trace, DiagnosticCategory::Vm, "var_write",
                format!("{scope:?}[{var_id}] {old_value} -> {new_value}"),
                Some(json!({
                    "scope": scope, "var_id": var_id, "old_value": old_value, "new_value": new_value,
                })),
            );
        }
    }

    pub(crate) fn branch(&mut self, desc: &str, result: bool, target_pc: usize) {
        if let Some(op) = self.trace.back_mut() {
            op.branch = Some(VmBranch {
                expression: self.config.trace_vm.then(|| desc.to_string()),
                result,
                target_pc,
            });
        }
        if self.config.trace_vm {
            self.emit_with_context(
                DiagnosticSeverity::Trace,
                DiagnosticCategory::Vm,
                "branch_eval",
                format!("{desc} = {result} -> {target_pc}"),
                Some(json!({"expression":desc,"result":result,"target_pc":target_pc})),
            );
        }
    }

    pub(crate) fn position(&mut self, id: usize, pc: usize) {
        self.script_id = id;
        self.pc = pc;
    }

    pub(crate) fn resolution_error(
        &mut self,
        stats: &mut AssetResolutionStats,
        category: DiagnosticCategory,
        message: String,
    ) {
        self.collect_errors(stats);
        self.report_resolution(category, &message);
        stats.resolution_errors.push(message);
        self.resolved_count += 1;
    }

    fn report_resolution(&mut self, category: DiagnosticCategory, message: &str) {
        let lower = message.to_ascii_lowercase();
        let missing = lower.contains("not found") || lower.contains("missing");
        let code = if missing {
            "missing_asset"
        } else {
            "resolution_error"
        };
        self.emit(DiagnosticSeverity::Error, category, code, message);
    }

    fn collect_errors(&mut self, stats: &AssetResolutionStats) {
        use DiagnosticCategory::*;
        if self.resolved_count > stats.resolution_errors.len() {
            self.resolved_count = 0;
        }
        for message in &stats.resolution_errors[self.resolved_count..] {
            let lower = message.to_ascii_lowercase();
            let category = if lower.starts_with("translation") {
                Translation
            } else if lower.starts_with("se ")
                || ["voice", "bgm", "audio", " se ", ".acb", ".awb"]
                    .iter()
                    .any(|k| lower.contains(k))
            {
                Audio
            } else if [
                "portrait", "live2d", "bustup", ".sup", ".gmo", "mp ", ".funi",
            ]
            .iter()
            .any(|k| lower.contains(k))
            {
                Portrait
            } else if lower.contains("movie") || lower.contains(".pmf") {
                Video
            } else {
                Asset
            };
            self.report_resolution(category, message);
        }
        self.resolved_count = stats.resolution_errors.len();
    }

    pub fn check_scene_anomalies(&mut self, state: &SceneState, stats: &AssetResolutionStats) {
        self.check_scene_anomalies_for_generation(state, stats, None);
    }

    pub fn check_scene_anomalies_for_generation(
        &mut self,
        state: &SceneState,
        stats: &AssetResolutionStats,
        generation: Option<EngineGeneration>,
    ) {
        self.collect_errors(stats);
        use DiagnosticCategory::*;
        use DiagnosticSeverity::*;
        if let Some(d) = &state.dialogue {
            let window_closed = !state.window_open || state.window_alpha <= 0.01;
            let cutin_is_fullscreen_cg = matches!(
                generation,
                Some(
                    EngineGeneration::Gen2_0 | EngineGeneration::Gen2_0c | EngineGeneration::Gen2_1
                )
            );
            let has_2d_bg = state.layers.values().any(|l| {
                let is_backdrop_slot = matches!(
                    l.layer,
                    LayerSlot::Background
                        | LayerSlot::BackgroundOverlay
                        | LayerSlot::BackgroundSub
                        | LayerSlot::EventCg
                        | LayerSlot::EventCgDiff
                ) || (cutin_is_fullscreen_cg
                    && matches!(l.layer, LayerSlot::CutIn | LayerSlot::CutInAlt));
                is_backdrop_slot
                    && l.is_visible_or_fading_in()
                    && l.textures.as_ref().is_some_and(|v| !v.is_empty())
            });
            let has_gen3_stage = state.gen3.stage_name.is_some();
            let has_gen3_chat_bg = state.gen3.chat_mode
                && state
                    .gen3
                    .chat_bg_slot
                    .as_ref()
                    .is_some_and(|p| p.visible && p.texture.is_some());
            let blank = !window_closed && !has_2d_bg && !has_gen3_stage && !has_gen3_chat_bg;
            if blank {
                self.counters.blank_dialogue_frames += 1;
            }
            let current = (d.script_id, d.insn_index, blank);
            if self.last_dialogue != Some(current) {
                if blank {
                    self.emit(
                        Warn,
                        Render,
                        "blank_dialogue",
                        "Dialogue without a visible background or CG",
                    );
                }
                if !d.line.segments.iter().any(|s| match s {
                    TextSegment::Text(t)
                    | TextSegment::Ruby { base: t, .. }
                    | TextSegment::Tag { content: t, .. } => !t.trim().is_empty(),
                    _ => false,
                }) {
                    self.emit(
                        Warn,
                        Render,
                        "empty_dialogue",
                        "Dialogue has no visible text",
                    );
                }
                self.last_dialogue = Some(current);
            }
        } else {
            self.last_dialogue = None;
        }
        for a in &mut self.anomalies {
            a.3 = false;
        }
        for (&slot, p) in &state.portraits {
            self.check_transform(
                "Sprite",
                slot.into(),
                p.visible,
                [p.x, p.y, p.scale, p.scale, p.alpha],
                p.is_intentional_offscreen_tween(),
            );
        }
        for (&slot, p) in &state.live2d_portraits {
            self.check_transform(
                "Live2D",
                slot,
                p.visible,
                [p.x, p.y, p.scale_x, p.scale_y, p.tint[3]],
                p.is_intentional_offscreen_tween(),
            );
        }
        if let Some(mp) = &state.motion_portrait {
            let [x, y, w, h] = mp.instance.viewport;
            self.check_transform(
                "MotionPortrait",
                mp.model_id as u32,
                mp.instance.visible,
                [x, y, w, h, mp.instance.alpha],
                false,
            );
        }
        self.anomalies.retain(|a| a.3);
    }

    fn check_transform(
        &mut self,
        kind: &'static str,
        slot: u32,
        visible: bool,
        transform: [f32; 5],
        suppress_offscreen: bool,
    ) {
        let [x, y, sx, sy, _] = transform;
        let code = if !transform.iter().all(|v| v.is_finite()) {
            "nan_transform"
        } else if sx == 0.0 || sy == 0.0 {
            "zero_scale"
        } else if visible
            && !suppress_offscreen
            && (!(-240.0..=720.0).contains(&x) || !(-240.0..=720.0).contains(&y))
        {
            "offscreen_portrait"
        } else {
            return;
        };
        if let Some(entry) = self
            .anomalies
            .iter_mut()
            .find(|e| (e.0, e.1, e.2) == (kind, slot, code))
        {
            entry.3 = true;
            return;
        }
        self.anomalies.push((kind, slot, code, true));
        self.emit(
            if code == "nan_transform" {
                DiagnosticSeverity::Error
            } else {
                DiagnosticSeverity::Warn
            },
            DiagnosticCategory::Portrait,
            code,
            format!("{kind} #{slot} {code} at ({x}, {y}) scale ({sx}, {sy})"),
        );
    }
}

/// Snapshot deliberately excludes decoded texture, PCM, movie and script buffers.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiagnosticReport {
    pub timestamp_ms: u64,
    pub disc_id: String,
    pub title: Option<String>,
    pub series_id: String,
    pub disc_number: usize,
    pub generation: String,
    pub script_stem: String,
    pub script_id: usize,
    pub pc: usize,
    pub block: String,
    pub vm: Value,
    pub subsystems: Value,
    pub layers: Vec<Value>,
    pub portraits: Vec<Value>,
    pub audio: Value,
    pub asset_stats: AssetResolutionStats,
    pub counters: DiagnosticCounters,
    pub trace: Vec<VmTraceEntry>,
    pub warnings_and_errors: Vec<DiagnosticEvent>,
}

impl SceneRuntime {
    pub fn diagnostics(&self) -> &RuntimeDiagnostics {
        &self.host().diagnostics
    }
    pub fn diagnostics_mut(&mut self) -> &mut RuntimeDiagnostics {
        &mut self.host_mut().diagnostics
    }

    pub fn diagnostic_report(&self) -> DiagnosticReport {
        let host = self.host();
        let s = self.state();
        let vm = self.vm().state();
        let d = self.diagnostics();
        let slot = self.disc_slots().get(self.active_disc_index());
        let mut portraits = Vec::new();
        for p in s.portraits.values() {
            portraits.push(json!({
                "kind": "sprite", "asset_path": p.asset_path, "state": p.to_saved(),
                "mouth_open": p.mouth_open, "motion": p.active_motion,
            }));
        }
        for p in s.live2d_portraits.values() {
            portraits.push(json!({
                "kind": "live2d", "model_path": p.model_path, "state": p.to_saved(),
                "textures": p.texture_paths, "motion": p.active_motion_name,
            }));
        }
        if let Some(p) = &s.motion_portrait {
            portraits.push(json!({
                "kind": "motionportrait", "state": p.to_saved(), "motion": p.active_motion_name,
            }));
        }
        for actor in s.gen3.actors.values() {
            if actor.visible {
                portraits.push(json!({
                    "kind": "phyre3d",
                    "name": actor.name,
                    "bundle": actor.bundle_name,
                    "x_offset": actor.x_offset,
                    "mesh_count": actor.bundle.as_ref().map_or(0, |b| b.meshes.len()),
                }));
            }
        }
        let layers = s
            .layers
            .values()
            .map(|l| {
                json!({
                    "layer": l.layer, "image_id": l.image_id, "path": l.asset_path,
                    "visible": l.visible, "scale": l.scale, "alpha": l.alpha, "mode": l.mode,
                })
            })
            .collect();
        let voice = s.dialogue.as_ref().map(|v| {
            json!({
                "id": v.voice_id, "playing": v.voice_playing,
                "elapsed_ms": v.voice_elapsed_ms, "lip_sync": v.voicepack_entry.is_some(),
            })
        });
        DiagnosticReport {
            timestamp_ms: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_millis() as u64,
            disc_id: host.disc_id().into(),
            title: slot
                .and_then(|s| s.title.clone())
                .or_else(|| crate::lookup_known_game(host.disc_id()).map(|g| g.title.to_string())),
            series_id: self.logical_series_id().into(),
            disc_number: slot.map_or(1, |s| s.disc_number.into()),
            generation: format!("{:?}", host.generation()),
            script_stem: host
                .resolved_scripts()
                .get(vm.script_id)
                .map(|r| r.stem.clone())
                .unwrap_or_default(),
            script_id: vm.script_id,
            pc: vm.pc,
            block: format!("{:?}", self.block()),
            vm: json!({
                "local_vars": vm.local_vars, "global_vars": vm.global_vars,
                "call_stack": vm.call_stack, "steps_executed": vm.steps_executed,
                "halted": vm.halted, "window_open": vm.window_open,
            }),
            subsystems: json!({
                "sos": s.sos_state, "sos2": s.sos2_state, "haganai": s.haganai,
                "ookami": s.ookami, "henneko": s.henneko, "anohana": s.anohana,
                "toaru": s.toaru, "ois_active": s.ois_active, "document_popup": s.document_popup,
                "inventory": s.inventory, "map_pins": s.map_pins, "location": s.location_name,
                "calendar_date": s.calendar_date, "chapter": s.chapter_title,
            }),
            layers,
            portraits,
            audio: json!({
                "bgm": s.active_bgm_label, "bgm_ids": vm.active_bgm, "last_se": s.last_se_label,
                "active_voice": s.active_voice_label, "voice": voice, "pending_cues": s.audio_cues.len(),
            }),
            asset_stats: s.stats.clone(),
            counters: d.counters.clone(),
            trace: d.trace.iter().map(|op| host.expand_trace(op)).collect(),
            warnings_and_errors: d.journal.iter().cloned().collect(),
        }
    }

    pub fn dump_report_to_dir(
        &self,
        dir: impl AsRef<Path>,
        screenshot_png: Option<&[u8]>,
    ) -> io::Result<PathBuf> {
        self.diagnostic_report()
            .dump_report_to_dir(dir, screenshot_png)
    }
}

impl DiagnosticReport {
    /// Creates a new report and optional sibling PNG without overwriting earlier dumps.
    pub fn dump_report_to_dir(
        &self,
        dir: impl AsRef<Path>,
        screenshot_png: Option<&[u8]>,
    ) -> io::Result<PathBuf> {
        let dir = dir.as_ref();
        fs::create_dir_all(dir)?;
        let id = self
            .disc_id
            .replace(|c: char| !c.is_ascii_alphanumeric() && c != '-', "_");
        let mut timestamp = self.timestamp_ms;
        let json = serde_json::to_vec_pretty(self)?;
        loop {
            let path = dir.join(format!("ogw_diag_{id}_{timestamp}.json"));
            if screenshot_png.is_some() && path.with_extension("png").try_exists()? {
                timestamp += 1;
                continue;
            }
            match File::create_new(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => timestamp += 1,
                Err(e) => return Err(e),
                Ok(mut file) => {
                    file.write_all(&json)?;
                    if let Some(bytes) = screenshot_png {
                        File::create_new(path.with_extension("png"))?.write_all(bytes)?;
                    }
                    return Ok(path);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{DialoguePresentation, StaticSpritePortrait};
    use ogw_script::DialogueLine;
    use DiagnosticCategory::*;
    use DiagnosticSeverity::*;

    #[test]
    fn log_and_json_paths_cannot_alias_input_or_each_other() {
        let root = std::env::temp_dir().join(format!(
            "ogw-output-test-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let disc = root.join("disc");
        fs::create_dir_all(&disc).unwrap();
        let image = root.join("input.iso");
        fs::write(&image, b"fixture").unwrap();
        let inputs = [image.clone(), disc.clone()];
        let mut config = DiagnosticConfig {
            log_file: Some(root.join("run.log")),
            ..Default::default()
        };
        config
            .validate_paths(&inputs, Some(&root.join("report.json")))
            .unwrap();
        assert!(config.validate_paths(&inputs, Some(&image)).is_err());
        assert!(config
            .validate_paths(&inputs, Some(&disc.join("new.json")))
            .is_err());
        assert!(config
            .validate_paths(&inputs, Some(&disc.join("../run.log")))
            .is_err());
        assert!(!root.join("run.log").exists());
        #[cfg(unix)]
        {
            let alias = root.join("alias");
            std::os::unix::fs::symlink(&disc, &alias).unwrap();
            assert!(config
                .validate_paths(&inputs, Some(&alias.join("new.json")))
                .is_err());
            let hard_link = root.join("hard.log");
            fs::hard_link(&image, &hard_link).unwrap();
            config.log_file = Some(hard_link);
            assert!(config.validate_paths(&inputs, None).is_err());
        }
        config.log_file = Some(image);
        assert!(config.validate_paths(&inputs, None).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn env_levels_and_jsonl_append() {
        for (level, expected) in [
            ("TRACE", Trace),
            ("debug", Trace),
            ("info", Info),
            ("warn", Warn),
            ("error", Error),
        ] {
            assert_eq!(
                DiagnosticConfig::from_values(Some(level), None, false).min_level,
                expected
            );
        }
        let path = std::env::temp_dir().join(format!(
            "ogw-diagnostics-{}-{}.jsonl",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut config = DiagnosticConfig::from_values(None, Some(path.clone()), true);
        assert!(config.trace_vm && config.jsonl_format);
        config.stderr_mirror = false;
        let mut d = RuntimeDiagnostics::new(config.clone());
        d.script(2, "A");
        d.step(2, 10, Some(1), &IrOp::ClearMessage);
        d.var_write(VarScope::Global, 1, 0, 2);
        d.branch("G[1] == 2", true, 11);
        let step = d.trace().back().unwrap();
        assert_eq!(step.var_write.as_ref().unwrap().new_value, 2);
        assert_eq!(step.branch.as_ref().unwrap().target_pc, 11);
        config.min_level = Error;
        d.configure(config);
        d.emit(Warn, Asset, "ignored", "filtered");
        d.emit(Error, Asset, "error", "bad\nasset");
        let lines: Vec<DiagnosticEvent> = fs::read_to_string(&path)
            .unwrap()
            .lines()
            .map(|s| serde_json::from_str(s).unwrap())
            .collect();
        assert_eq!(lines.len(), 5);
        assert!(lines
            .windows(2)
            .all(|w| w[0].seq < w[1].seq && w[0].timestamp_ms <= w[1].timestamp_ms));
        assert_eq!(lines.last().unwrap().pc, 10);
        assert_eq!(lines.last().unwrap().message, "bad\nasset");
        assert_eq!(d.warnings_and_errors().len(), 2);
        fs::remove_file(path).unwrap();
    }

    #[test]
    fn stream_failures_leave_the_ring_and_warning_callback_available() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static WARNINGS: AtomicUsize = AtomicUsize::new(0);
        let mut d = RuntimeDiagnostics::new(DiagnosticConfig {
            log_file: Some(std::env::temp_dir()),
            ..Default::default()
        });
        assert!(d.stream_error().is_some());
        d.set_warning_callback(|_| {
            WARNINGS.fetch_add(1, Ordering::Relaxed);
        });
        d.emit(Info, Vm, "start", "loaded");
        d.emit(Warn, Audio, "missing_asset", "Voice bank missing");
        assert_eq!(WARNINGS.load(Ordering::Relaxed), 1);
        assert_eq!(d.events().len(), 2);
        d.configure(DiagnosticConfig::default());
        assert!(d.stream_error().is_none());
    }

    #[test]
    fn bounded_trace_does_not_evict_warnings() {
        let mut d = DiagnosticSink::new(DiagnosticConfig {
            ring_capacity: 2,
            ..Default::default()
        });
        d.emit(Warn, Vm, "unhandled_op", "unknown");
        for pc in 0..160 {
            d.step(1, pc, Some(10), &IrOp::ClearMessage);
            d.emit(Info, Vm, "step", "info");
        }
        assert_eq!(d.events().len(), 2);
        assert_eq!(d.trace().len(), 128);
        assert_eq!(d.trace().front().unwrap().pc, 32);
        assert!(d.trace().iter().all(|op| op.ir.is_none()));
        assert_eq!(d.warnings_and_errors()[0].code, "unhandled_op");
        d.retain_all_warnings(true);
        for _ in 0..10 {
            d.emit(Error, Vm, "test", "test");
        }
        assert_eq!(d.warnings_and_errors().len(), 11);
        d.retain_all_warnings(false);
        assert_eq!(d.warnings_and_errors().len(), 2);
    }

    #[test]
    fn missing_assets_blank_lines_and_bad_portraits_are_reported_once() {
        let mut s = SceneState::default();
        s.dialogue = Some(DialoguePresentation::new(
            0,
            0,
            None,
            false,
            -1,
            -1,
            None,
            DialogueLine::parse("  "),
            None,
            false,
            None,
        ));
        let mut d = RuntimeDiagnostics::default();
        d.resolution_error(
            &mut s.stats,
            Portrait,
            "Live2D texture #11 not found".into(),
        );
        assert_eq!(d.events().len(), 1);
        s.stats.resolution_errors.push("Voice 42 missing".into());
        for (slot, x, scale) in [(1, f32::NAN, 1.0), (2, 720.5, 1.0), (3, 10.0, 0.0)] {
            let mut actor = StaticSpritePortrait::new(slot);
            actor.visible = true;
            actor.x = x;
            actor.scale = scale;
            s.portraits.insert(slot, actor);
        }
        for _ in 0..2 {
            d.check_scene_anomalies(&s, &s.stats);
        }
        assert_eq!(d.counters.blank_dialogue_frames, 2);
        assert_eq!(d.counters.missing_assets, 2);
        assert_eq!(d.counters.audio_errors, 1);
        assert_eq!(d.counters.nan_transforms, 1);
        assert_eq!(d.counters.portrait_anomalies, 4);
        for code in [
            "blank_dialogue",
            "empty_dialogue",
            "nan_transform",
            "offscreen_portrait",
            "zero_scale",
        ] {
            assert_eq!(d.events().iter().filter(|e| e.code == code).count(), 1);
        }
    }

    #[test]
    fn offscreen_slide_in_and_slide_out_tweens_do_not_false_positive() {
        let mut s = SceneState::default();
        // Slot 1: staged off-right at x=752, sliding onscreen to x=240
        let mut slide_in = StaticSpritePortrait::new(1);
        slide_in.visible = true;
        slide_in.set_position(752.0, 0.0);
        slide_in.move_to(240.0, 0.0, 480);
        s.portraits.insert(1, slide_in);

        // Slot 2: started onscreen at x=128, slid off-right to x=728
        let mut slide_out = StaticSpritePortrait::new(2);
        slide_out.visible = true;
        slide_out.set_position(128.0, 0.0);
        slide_out.move_to(728.0, 0.0, 480);
        crate::profile::PortraitActor::update(&mut slide_out, 0.6);
        assert_eq!(slide_out.x, 728.0);
        s.portraits.insert(2, slide_out);

        let mut d = RuntimeDiagnostics::default();
        d.check_scene_anomalies(&s, &s.stats);
        assert_eq!(
            d.events()
                .iter()
                .filter(|e| e.code == "offscreen_portrait")
                .count(),
            0
        );

        // Static offscreen portrait without any tween still triggers offscreen_portrait.
        let mut static_bad = StaticSpritePortrait::new(3);
        static_bad.visible = true;
        static_bad.set_position(752.0, 0.0);
        s.portraits.insert(3, static_bad);
        d.check_scene_anomalies(&s, &s.stats);
        assert_eq!(
            d.events()
                .iter()
                .filter(|e| e.code == "offscreen_portrait")
                .count(),
            1
        );
    }

    fn make_synthetic_layer(
        layer: LayerSlot,
        alpha_from: i32,
        alpha_to: i32,
        duration_ms: u32,
    ) -> crate::scene::VisualLayerState {
        let cmd = ogw_script::LayerImageCmd {
            layer,
            image_id: 0,
            alpha_from,
            alpha_to,
            duration_ms,
            mode: 0,
            scale_pct: 100,
        };
        let gim = ogw_gfx::DecodedGim {
            width: 4,
            height: 4,
            rgba: vec![255; 4 * 4 * 4],
            pixel_format: ogw_gfx::GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let asset = crate::assets::ResolvedGimAsset {
            path: "synthetic.gim".into(),
            layers: std::sync::Arc::new(vec![gim]),
        };
        crate::scene::VisualLayerState::from_cmd(&cmd, Some(asset))
    }

    fn make_open_dialogue_state() -> SceneState {
        let mut s = SceneState::default();
        s.window_open = true;
        s.window_alpha = 1.0;
        s.dialogue = Some(DialoguePresentation::new(
            1,
            10,
            None,
            false,
            -1,
            -1,
            None,
            DialogueLine::parse("synthetic line"),
            None,
            false,
            None,
        ));
        s
    }

    #[test]
    fn fade_in_layer_does_not_emit_blank_dialogue() {
        let mut s = make_open_dialogue_state();
        // Fresh fade-in started with alpha=0 -> 255 over 2000ms (0ms elapsed).
        s.layers.insert(
            LayerSlot::EventCg,
            make_synthetic_layer(LayerSlot::EventCg, 0, 255, 2000),
        );
        let mut d = RuntimeDiagnostics::default();
        d.check_scene_anomalies(&s, &s.stats);
        assert_eq!(d.counters.blank_dialogue_frames, 0);
        assert_eq!(
            d.events()
                .iter()
                .filter(|e| e.code == "blank_dialogue")
                .count(),
            0
        );

        // Hidden layer (alpha 0 -> 0, dur 0) still emits blank_dialogue.
        s.layers.insert(
            LayerSlot::EventCg,
            make_synthetic_layer(LayerSlot::EventCg, 0, 0, 0),
        );
        d.check_scene_anomalies(&s, &s.stats);
        assert_eq!(d.counters.blank_dialogue_frames, 1);
        assert_eq!(
            d.events()
                .iter()
                .filter(|e| e.code == "blank_dialogue")
                .count(),
            1
        );
    }

    #[test]
    fn gen2_fullscreen_cutin_cg_suppresses_blank_dialogue() {
        for gen in [
            EngineGeneration::Gen2_0,
            EngineGeneration::Gen2_0c,
            EngineGeneration::Gen2_1,
        ] {
            for slot in [LayerSlot::CutIn, LayerSlot::CutInAlt] {
                let mut s = make_open_dialogue_state();
                s.layers
                    .insert(slot, make_synthetic_layer(slot, 255, 255, 0));
                let mut d = RuntimeDiagnostics::default();
                d.check_scene_anomalies_for_generation(&s, &s.stats, Some(gen));
                assert_eq!(
                    d.counters.blank_dialogue_frames, 0,
                    "expected CutIn/CutInAlt to satisfy backdrop on {gen:?}/{slot:?}"
                );
            }
        }

        // Generations where CutIn is an ornament (not a full-screen CG) still emit blank_dialogue.
        let mut s = make_open_dialogue_state();
        s.layers.insert(
            LayerSlot::CutIn,
            make_synthetic_layer(LayerSlot::CutIn, 255, 255, 0),
        );
        let mut d = RuntimeDiagnostics::default();
        d.check_scene_anomalies_for_generation(&s, &s.stats, Some(EngineGeneration::Gen1_0));
        assert_eq!(d.counters.blank_dialogue_frames, 1);
    }
}
