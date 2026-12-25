//! Automated bug-finding crawler, anomaly clustering, clean-room triage reports,
//! and deduplicated GitHub issue sync planning.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ogw_vfs::{is_extracted_umd_dir, MountedVfs};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{
    DiagnosticCategory, DiagnosticConfig, DiagnosticEvent, DiagnosticSeverity, FlowchartGraph,
    NullAudioBackend, PlayerOverlayMode, RuntimeBlock, SaveSnapshot, SceneRuntime, VmTraceEntry,
    VnPlayerCore,
};

/// Marker prefix embedded as an HTML comment inside generated GitHub issue bodies
/// so repeated audit runs reliably deduplicate against existing issues.
pub const BUG_KEY_MARKER_PREFIX: &str = "<!-- ogw-bug-key: ";
pub const BUG_KEY_MARKER_SUFFIX: &str = " -->";

/// Severity tier for an aggregated audit finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AuditSeverity {
    Info,
    Warn,
    Error,
}

impl From<DiagnosticSeverity> for AuditSeverity {
    fn from(value: DiagnosticSeverity) -> Self {
        match value {
            DiagnosticSeverity::Error => Self::Error,
            DiagnosticSeverity::Warn => Self::Warn,
            DiagnosticSeverity::Info | DiagnosticSeverity::Trace => Self::Info,
        }
    }
}

/// Confidence tier distinguishing concrete engine failures from heuristic VN warnings
/// (such as black-screen narration triggering `blank_dialogue`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FindingConfidence {
    Low,
    Medium,
    High,
}

/// Configuration for running an automated headless game audit.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditConfig {
    /// Optional single script stem/filename/ID to focus on.
    pub script_filter: Option<String>,
    /// Maximum number of scripts to crawl per disc (`None` = crawl all scripts on disc).
    pub max_scripts: Option<usize>,
    /// Maximum interactive yields to step per script branch.
    pub steps_per_script: usize,
    /// When `true`, snapshots choice points and explores alternate enabled options.
    pub branch_choices: bool,
    /// Maximum total branches explored per starting script (including the primary path).
    pub max_branches_per_script: usize,
    /// Consecutive yields at the identical `(script_id, pc, block)` before flagging `stuck_loop`.
    pub stuck_threshold: usize,
    /// Verify CRI audio headers while stepping scenes.
    pub verify_audio_headers: bool,
    /// Verify `SaveSnapshot` JSON roundtrip and restore on the first interactive script.
    pub verify_save_roundtrip: bool,
    /// Verify `FlowchartGraph` references and `GalleryCatalog` extraction.
    pub verify_flowchart_and_gallery: bool,
    /// Minimum severity to include in the report's findings list.
    pub min_severity: AuditSeverity,
    /// Optional explicit allowlist of diagnostic codes to include.
    pub include_codes: Vec<String>,
    /// Diagnostic codes to suppress from findings.
    pub exclude_codes: Vec<String>,
}

impl Default for AuditConfig {
    fn default() -> Self {
        Self {
            script_filter: None,
            max_scripts: Some(25),
            steps_per_script: 80,
            branch_choices: true,
            max_branches_per_script: 3,
            stuck_threshold: 10,
            verify_audio_headers: true,
            verify_save_roundtrip: true,
            verify_flowchart_and_gallery: true,
            min_severity: AuditSeverity::Warn,
            include_codes: Vec::new(),
            exclude_codes: Vec::new(),
        }
    }
}

/// Concrete script location where a finding was observed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FindingLocation {
    pub script_id: usize,
    pub script_stem: String,
    pub pc: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choice_path: Vec<usize>,
}

/// Aggregated, deduplicated bug finding ready for local triage or GitHub issue filing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BugFinding {
    /// Deterministic 16-hex-char fingerprint of `(disc_id, category, code, normalized_signature)`.
    pub bug_key: String,
    pub disc_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_title: Option<String>,
    pub generation: String,
    pub severity: AuditSeverity,
    pub confidence: FindingConfidence,
    pub category: DiagnosticCategory,
    pub code: String,
    pub title: String,
    pub summary: String,
    pub normalized_signature: String,
    pub occurrences: usize,
    pub affected_scripts: Vec<String>,
    pub samples: Vec<FindingLocation>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_messages: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sample_trace: Vec<String>,
    /// Relative local path (from the audit output directory) to a captured PNG screenshot, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
    /// Public/release HTTPS URL of the uploaded screenshot when filed to GitHub, if applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_url: Option<String>,
    pub repro_command: String,
}

/// Audit summary and findings for a single mounted PSP disc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameAuditReport {
    pub disc_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_title: Option<String>,
    pub series_id: String,
    pub generation: String,
    /// Display label only (filename or directory basename, never a full local path).
    pub source_label: String,
    pub scripts_total: usize,
    pub scripts_crawled: usize,
    pub branches_explored: usize,
    pub total_yields: usize,
    pub audio_bgm_verified: usize,
    pub audio_se_verified: usize,
    pub audio_voice_verified: usize,
    pub save_roundtrip_checked: bool,
    pub save_roundtrip_ok: bool,
    pub flowchart_nodes: usize,
    pub flowchart_edges: usize,
    pub gallery_cg_groups: usize,
    pub gallery_bgm_tracks: usize,
    pub gallery_movies: usize,
    pub raw_events_seen: usize,
    pub findings: Vec<BugFinding>,
    pub duration_ms: u64,
}

/// Aggregated audit report across one or more games.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditBatchReport {
    pub generated_at_unix_secs: u64,
    pub config: AuditConfig,
    pub games: Vec<GameAuditReport>,
    pub skipped_archives: Vec<String>,
    pub load_errors: Vec<String>,
    pub total_findings: usize,
    pub high_confidence_findings: usize,
    pub error_findings: usize,
    pub warning_findings: usize,
}

impl AuditBatchReport {
    pub fn from_games(
        config: AuditConfig,
        games: Vec<GameAuditReport>,
        skipped_archives: Vec<String>,
        load_errors: Vec<String>,
    ) -> Self {
        let mut total_findings = 0usize;
        let mut high_confidence_findings = 0usize;
        let mut error_findings = 0usize;
        let mut warning_findings = 0usize;
        for g in &games {
            for f in &g.findings {
                total_findings += 1;
                if f.confidence == FindingConfidence::High {
                    high_confidence_findings += 1;
                }
                match f.severity {
                    AuditSeverity::Error => error_findings += 1,
                    AuditSeverity::Warn => warning_findings += 1,
                    AuditSeverity::Info => {}
                }
            }
        }
        Self {
            generated_at_unix_secs: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            config,
            games,
            skipped_archives,
            load_errors,
            total_findings,
            high_confidence_findings,
            error_findings,
            warning_findings,
        }
    }

    /// Iterates over all deduplicated findings across all audited games.
    pub fn all_findings(&self) -> impl Iterator<Item = &BugFinding> {
        self.games.iter().flat_map(|g| g.findings.iter())
    }
}

/// Discovered playable game sources in a file or directory scan.
#[derive(Debug, Clone, Default)]
pub struct DiscoveredGameSources {
    pub sources: Vec<PathBuf>,
    pub skipped_archives: Vec<String>,
}

/// Discovers `.iso` files or extracted UMD directories from a single path or a ROM folder.
pub fn discover_game_sources(path: &Path) -> std::io::Result<DiscoveredGameSources> {
    let mut out = DiscoveredGameSources::default();
    if path.is_file() || is_extracted_umd_dir(path) {
        out.sources.push(path.to_path_buf());
        return Ok(out);
    }
    if !path.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("path does not exist: {}", path.display()),
        ));
    }

    let mut entries: Vec<PathBuf> = std::fs::read_dir(path)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();

    for entry in entries {
        if entry.is_dir() {
            if is_extracted_umd_dir(&entry) {
                out.sources.push(entry);
            } else if let Ok(sub) = std::fs::read_dir(&entry) {
                let mut sub_entries: Vec<PathBuf> =
                    sub.filter_map(|e| e.ok().map(|e| e.path())).collect();
                sub_entries.sort();
                for sub_entry in sub_entries {
                    classify_candidate(&sub_entry, &mut out);
                }
            }
        } else {
            classify_candidate(&entry, &mut out);
        }
    }

    Ok(out)
}

fn classify_candidate(entry: &Path, out: &mut DiscoveredGameSources) {
    if entry.is_dir() {
        if is_extracted_umd_dir(entry) {
            out.sources.push(entry.to_path_buf());
        }
        return;
    }
    let Some(ext) = entry.extension().and_then(|s| s.to_str()) else {
        return;
    };
    if ext.eq_ignore_ascii_case("iso") {
        out.sources.push(entry.to_path_buf());
    } else if matches!(
        ext.to_ascii_lowercase().as_str(),
        "7z" | "zip" | "rar" | "cso" | "chd"
    ) {
        if let Some(name) = entry.file_name().and_then(|s| s.to_str()) {
            out.skipped_archives.push(name.to_string());
        }
    }
}

/// Opens a disc image or extracted UMD folder and executes a full headless audit.
pub fn run_game_audit_from_path(
    path: &Path,
    config: &AuditConfig,
) -> Result<GameAuditReport, Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(path)?;
    vfs.set_verify_crc(true);
    let diag_cfg = DiagnosticConfig {
        min_level: DiagnosticSeverity::Warn,
        ring_capacity: 512,
        trace_vm: false,
        log_file: None,
        stderr_mirror: false,
        jsonl_format: false,
    };
    let mut rt =
        SceneRuntime::open_with_diagnostics(vfs, config.script_filter.as_deref(), diag_cfg)?;
    let source_label = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("disc")
        .to_string();
    Ok(run_game_audit(&mut rt, config, source_label))
}

/// Runs an automated headless bug-finding audit over an open [`SceneRuntime`].
pub fn run_game_audit(
    rt: &mut SceneRuntime,
    config: &AuditConfig,
    source_label: impl Into<String>,
) -> GameAuditReport {
    run_game_audit_target(&mut RuntimeAuditTarget(rt), config, source_label, None)
}

/// Optional callback invoked to capture a rendered PNG screenshot of a [`VnPlayerCore`] frame.
pub type PlayerScreenshotCapturer<'a> = &'a mut dyn FnMut(&mut VnPlayerCore) -> Option<Vec<u8>>;

/// Runs an automated headless bug-finding audit over a [`VnPlayerCore`], optionally capturing
/// rendered PNG screenshots into `screenshot_dir` whenever a new applicable finding is first seen.
pub fn run_game_audit_player(
    player: &mut VnPlayerCore,
    config: &AuditConfig,
    source_label: impl Into<String>,
    screenshot_dir: Option<&Path>,
    capture_fn: Option<PlayerScreenshotCapturer<'_>>,
) -> GameAuditReport {
    player.overlay_mode = PlayerOverlayMode::InGame;
    player.debug_overlay_visible = false;
    run_game_audit_target(
        &mut PlayerAuditTarget { player, capture_fn },
        config,
        source_label,
        screenshot_dir,
    )
}

/// Returns `true` when capturing a rendered scene screenshot is meaningful for the finding.
pub fn finding_supports_screenshot(
    category: DiagnosticCategory,
    code: &str,
    loc: &FindingLocation,
) -> bool {
    if loc.script_stem.is_empty() || loc.script_stem.starts_with('<') {
        return false;
    }
    if matches!(
        code,
        "script_load_error"
            | "flowchart_empty"
            | "broken_flowchart_ref"
            | "broken_flowchart_edge"
            | "empty_gallery_cg"
    ) {
        return false;
    }
    matches!(
        category,
        DiagnosticCategory::Render
            | DiagnosticCategory::Portrait
            | DiagnosticCategory::Asset
            | DiagnosticCategory::Video
            | DiagnosticCategory::Vm
            | DiagnosticCategory::Subsystem
            | DiagnosticCategory::Save
            | DiagnosticCategory::Translation
            | DiagnosticCategory::Audio
    )
}

/// Deterministic safe PNG filename for a finding's screenshot attachment.
pub fn screenshot_filename(disc_id: &str, bug_key: &str) -> String {
    let safe_id: String = disc_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("{safe_id}_{bug_key}.png")
}

trait AuditTarget {
    fn runtime(&self) -> &SceneRuntime;
    fn runtime_mut(&mut self) -> &mut SceneRuntime;
    fn capture_png(&mut self) -> Option<Vec<u8>>;
}

struct RuntimeAuditTarget<'a>(&'a mut SceneRuntime);

impl AuditTarget for RuntimeAuditTarget<'_> {
    fn runtime(&self) -> &SceneRuntime {
        self.0
    }
    fn runtime_mut(&mut self) -> &mut SceneRuntime {
        self.0
    }
    fn capture_png(&mut self) -> Option<Vec<u8>> {
        let rgba = self.0.capture_thumbnail_rgba();
        ogw_gfx::encode_png_rgba(crate::SAVE_THUMB_WIDTH, crate::SAVE_THUMB_HEIGHT, &rgba).ok()
    }
}

struct PlayerAuditTarget<'a, 'b> {
    player: &'a mut VnPlayerCore,
    capture_fn: Option<PlayerScreenshotCapturer<'b>>,
}

impl AuditTarget for PlayerAuditTarget<'_, '_> {
    fn runtime(&self) -> &SceneRuntime {
        &self.player.runtime
    }
    fn runtime_mut(&mut self) -> &mut SceneRuntime {
        &mut self.player.runtime
    }
    fn capture_png(&mut self) -> Option<Vec<u8>> {
        let gpu_png = self.capture_fn.as_deref_mut().and_then(|f| f(self.player));
        gpu_png.or_else(|| {
            let rgba = self.player.runtime.capture_thumbnail_rgba();
            ogw_gfx::encode_png_rgba(crate::SAVE_THUMB_WIDTH, crate::SAVE_THUMB_HEIGHT, &rgba).ok()
        })
    }
}

fn maybe_capture_screenshots<T: AuditTarget>(
    target: &mut T,
    accumulator: &mut FindingAccumulator,
    new_keys: &[String],
    screenshot_dir: Option<&Path>,
) {
    let Some(dir) = screenshot_dir else {
        return;
    };
    let eligible: Vec<(String, String)> = new_keys
        .iter()
        .filter_map(|key| {
            let f = accumulator.buckets.get(key)?;
            if f.screenshot_path.is_some() {
                return None;
            }
            let loc = f.samples.first()?;
            if !finding_supports_screenshot(f.category, &f.code, loc) {
                return None;
            }
            Some((key.clone(), screenshot_filename(&f.disc_id, &f.bug_key)))
        })
        .collect();
    if eligible.is_empty() {
        return;
    }

    let Some(png_bytes) = target.capture_png() else {
        return;
    };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    for (key, filename) in eligible {
        let dest = dir.join(&filename);
        if std::fs::write(&dest, &png_bytes).is_ok() {
            if let Some(f) = accumulator.buckets.get_mut(&key) {
                f.screenshot_path = Some(format!("screenshots/{filename}"));
            }
        }
    }
}

fn run_game_audit_target<T: AuditTarget>(
    target: &mut T,
    config: &AuditConfig,
    source_label: impl Into<String>,
    screenshot_dir: Option<&Path>,
) -> GameAuditReport {
    let started = Instant::now();
    target
        .runtime_mut()
        .diagnostics_mut()
        .retain_all_warnings(true);
    target
        .runtime_mut()
        .set_verify_audio_headers(config.verify_audio_headers);

    let disc_id = target.runtime().host().disc_id().to_string();
    let series_id = target.runtime().logical_series_id().to_string();
    let generation = format!("{:?}", target.runtime().host().generation());
    let game_title = target
        .runtime()
        .disc_slots()
        .get(target.runtime().active_disc_index())
        .and_then(|s| s.title.clone())
        .or_else(|| crate::lookup_known_game(&disc_id).map(|g| g.title.to_string()));
    let scripts_total = target.runtime().host().resolved_scripts().len();

    let mut accumulator = FindingAccumulator::new(&disc_id, game_title.as_deref(), &generation);
    let mut audio = NullAudioBackend::default();

    // Drain any startup warnings emitted during SceneRuntime::open.
    let mut journal_cursor = 0usize;
    let initial_new =
        drain_new_journal_events(target.runtime(), &mut journal_cursor, &[], &mut accumulator);
    maybe_capture_screenshots(target, &mut accumulator, &initial_new, screenshot_dir);

    let selected_scripts = select_scripts_to_crawl(target.runtime_mut(), config);
    let mut scripts_crawled = 0usize;
    let mut branches_explored = 0usize;
    let mut total_yields = 0usize;
    let mut save_roundtrip_checked = false;
    let mut save_roundtrip_ok = true;

    for script_id in selected_scripts {
        scripts_crawled += 1;
        let script_stem = target
            .runtime()
            .host()
            .resolved_scripts()
            .get(script_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("script_{script_id}"));

        if let Err(err) = target.runtime_mut().reset_for_standalone_script(script_id) {
            let new_keys = drain_new_journal_events(
                target.runtime(),
                &mut journal_cursor,
                &[],
                &mut accumulator,
            );
            maybe_capture_screenshots(target, &mut accumulator, &new_keys, screenshot_dir);
            let _ = accumulator.record_synthetic(
                AuditSeverity::Error,
                DiagnosticCategory::Vm,
                "script_load_error",
                &err.to_string(),
                FindingLocation {
                    script_id,
                    script_stem,
                    pc: 0,
                    choice_path: Vec::new(),
                },
                compact_trace_lines(target.runtime().diagnostics().trace()),
            );
            continue;
        }
        let new_keys =
            drain_new_journal_events(target.runtime(), &mut journal_cursor, &[], &mut accumulator);
        maybe_capture_screenshots(target, &mut accumulator, &new_keys, screenshot_dir);

        let stats = crawl_script_with_branches(
            target,
            config,
            &mut audio,
            &mut journal_cursor,
            &mut accumulator,
            &mut save_roundtrip_checked,
            &mut save_roundtrip_ok,
            screenshot_dir,
        );
        branches_explored += stats.branches_explored;
        total_yields += stats.yields;
    }

    // Flowchart and Gallery integrity checks
    let mut flowchart_nodes = 0usize;
    let mut flowchart_edges = 0usize;
    let mut gallery_cg_groups = 0usize;
    let mut gallery_bgm_tracks = 0usize;
    let mut gallery_movies = 0usize;

    if config.verify_flowchart_and_gallery {
        let flowchart = FlowchartGraph::extract_from_host(target.runtime_mut().host_mut());
        flowchart_nodes = flowchart.nodes.len();
        flowchart_edges = flowchart.edges.len();
        validate_flowchart(&flowchart, scripts_total, &mut accumulator);

        let gallery = target.runtime_mut().host_mut().build_gallery_catalog();
        gallery_cg_groups = gallery.cg_groups.len();
        gallery_bgm_tracks = gallery.bgm_tracks.len();
        gallery_movies = gallery.movies.len();
        validate_gallery(&gallery, &mut accumulator);
    }

    let _ = drain_new_journal_events(target.runtime(), &mut journal_cursor, &[], &mut accumulator);

    let findings = accumulator.into_findings(config);

    let stats = &target.runtime().state().stats;
    let audio_bgm_verified = if config.verify_audio_headers {
        stats.bgm_headers_ok
    } else {
        audio.bgm_started
    };
    let audio_se_verified = if config.verify_audio_headers {
        stats.se_headers_ok
    } else {
        audio.se_started
    };
    let audio_voice_verified = if config.verify_audio_headers {
        stats.voice_headers_ok
    } else {
        audio.voice_started
    };

    GameAuditReport {
        disc_id,
        game_title,
        series_id,
        generation,
        source_label: source_label.into(),
        scripts_total,
        scripts_crawled,
        branches_explored,
        total_yields,
        audio_bgm_verified,
        audio_se_verified,
        audio_voice_verified,
        save_roundtrip_checked,
        save_roundtrip_ok,
        flowchart_nodes,
        flowchart_edges,
        gallery_cg_groups,
        gallery_bgm_tracks,
        gallery_movies,
        raw_events_seen: journal_cursor,
        findings,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn select_scripts_to_crawl(rt: &mut SceneRuntime, config: &AuditConfig) -> Vec<usize> {
    let total = rt.host().resolved_scripts().len();
    if total == 0 {
        return Vec::new();
    }

    if let Some(ref query) = config.script_filter {
        if let Some(entry) = rt.host().find_script(query) {
            return vec![entry.script_id];
        }
        return vec![rt.host().entry_script_id().min(total - 1)];
    }

    let mut ordered = Vec::new();
    let mut seen = BTreeSet::new();
    let push_unique = |ordered: &mut Vec<usize>, seen: &mut BTreeSet<usize>, id: usize| {
        if id < total && seen.insert(id) {
            ordered.push(id);
        }
    };

    let entry_id = rt.host().entry_script_id();
    push_unique(&mut ordered, &mut seen, entry_id);
    if let Some(story_id) = pick_story_script(rt) {
        push_unique(&mut ordered, &mut seen, story_id);
    }
    if let Some(l2d_id) = rt.host_mut().find_first_live2d_script() {
        push_unique(&mut ordered, &mut seen, l2d_id);
    }
    if let Some(mp_id) = rt.host_mut().find_first_motionportrait_script() {
        push_unique(&mut ordered, &mut seen, mp_id);
    }

    match config.max_scripts {
        None => {
            for id in 0..total {
                push_unique(&mut ordered, &mut seen, id);
            }
        }
        Some(limit) => {
            if ordered.len() > limit {
                ordered.truncate(limit);
                return ordered;
            }
            let remaining = limit.saturating_sub(ordered.len());
            if remaining > 0 {
                let candidates: Vec<usize> = (0..total).filter(|id| !seen.contains(id)).collect();
                if candidates.len() <= remaining {
                    for id in candidates {
                        push_unique(&mut ordered, &mut seen, id);
                    }
                } else {
                    // Evenly sample early, middle, and late scripts across the disc.
                    for i in 0..remaining {
                        let idx = i * (candidates.len() - 1) / remaining.max(1);
                        push_unique(&mut ordered, &mut seen, candidates[idx]);
                    }
                }
            }
        }
    }

    ordered
}

fn pick_story_script(rt: &SceneRuntime) -> Option<usize> {
    let gen = rt.host().generation();
    let entry_id = rt.host().entry_script_id();
    let story_id = rt.host().first_story_script_id();
    if story_id != entry_id {
        Some(story_id)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0b {
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.to_ascii_uppercase().starts_with("A00_"))
            .map(|(idx, _)| idx)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0c {
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.eq_ignore_ascii_case("_0000Index"))
            .map(|(idx, _)| idx)
    } else if rt.host().resolved_scripts().len() > 1 {
        Some(if entry_id == 1 { 0 } else { 1 })
    } else {
        None
    }
}

struct CrawlStats {
    branches_explored: usize,
    yields: usize,
}

struct PendingBranch {
    snapshot: SaveSnapshot,
    choice_path: Vec<usize>,
    forced_action: ForcedBranchAction,
    remaining_steps: usize,
}

#[derive(Debug, Clone, Copy)]
enum ForcedBranchAction {
    Choice(usize),
    OisChoice(usize),
    MapSelect(usize),
    Tsukkomi(bool),
}

#[allow(clippy::too_many_arguments)]
fn crawl_script_with_branches<T: AuditTarget>(
    target: &mut T,
    config: &AuditConfig,
    audio: &mut NullAudioBackend,
    journal_cursor: &mut usize,
    accumulator: &mut FindingAccumulator,
    save_roundtrip_checked: &mut bool,
    save_roundtrip_ok: &mut bool,
    screenshot_dir: Option<&Path>,
) -> CrawlStats {
    let max_branches = if config.branch_choices {
        config.max_branches_per_script.max(1)
    } else {
        1
    };

    let mut queue: VecDeque<Option<PendingBranch>> = VecDeque::new();
    // `None` runs the already-started primary path; `Some(branch)` restores a snapshot first.
    queue.push_back(None);
    let mut branches_scheduled = 1usize;
    let mut branches_explored = 0usize;
    let mut total_yields = 0usize;

    while let Some(branch) = queue.pop_front() {
        branches_explored += 1;
        let (mut choice_path, mut forced_first, max_steps) = match branch {
            None => (Vec::new(), None, config.steps_per_script),
            Some(pending) => {
                if let Err(err) = target.runtime_mut().restore_snapshot(pending.snapshot) {
                    let mut new_keys = drain_new_journal_events(
                        target.runtime(),
                        journal_cursor,
                        &pending.choice_path,
                        accumulator,
                    );
                    if let Some(k) = accumulator.record_synthetic(
                        AuditSeverity::Error,
                        DiagnosticCategory::Save,
                        "branch_restore_error",
                        &err.to_string(),
                        current_location(target.runtime(), &pending.choice_path),
                        compact_trace_lines(target.runtime().diagnostics().trace()),
                    ) {
                        new_keys.push(k);
                    }
                    maybe_capture_screenshots(target, accumulator, &new_keys, screenshot_dir);
                    continue;
                }
                (
                    pending.choice_path,
                    Some(pending.forced_action),
                    pending.remaining_steps,
                )
            }
        };

        let mut last_pos: Option<(usize, usize, &'static str)> = None;
        let mut stuck_streak = 0usize;
        let mut visit_counts: BTreeMap<(usize, usize), usize> = BTreeMap::new();
        let mut choice_tried: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
        // Hold `offscreen_portrait` warnings per sprite slot during a branch so staged
        // offscreen slide-in starts (e.g. `x = 736` waiting 1 line before tweening onscreen)
        // are cleared once the sprite moves onscreen, while genuinely stuck offscreen
        // portraits are flushed when the branch ends.
        let mut pending_offscreen: BTreeMap<u16, (DiagnosticEvent, Vec<usize>, Vec<String>)> =
            BTreeMap::new();

        for step_idx in 0..max_steps {
            if let Some(action) = forced_first.take() {
                let res = match action {
                    ForcedBranchAction::Choice(idx) | ForcedBranchAction::OisChoice(idx) => {
                        target.runtime_mut().choose(idx)
                    }
                    ForcedBranchAction::MapSelect(idx) => {
                        target.runtime_mut().select_map_place(idx)
                    }
                    ForcedBranchAction::Tsukkomi(hit) => target.runtime_mut().resolve_tsukkomi(hit),
                };
                if let Err(err) = res {
                    let mut new_keys = drain_new_journal_events(
                        target.runtime(),
                        journal_cursor,
                        &choice_path,
                        accumulator,
                    );
                    if let Some(k) = record_scene_error(
                        target.runtime(),
                        &err.to_string(),
                        &choice_path,
                        accumulator,
                    ) {
                        new_keys.push(k);
                    }
                    maybe_capture_screenshots(target, accumulator, &new_keys, screenshot_dir);
                    break;
                }
            }

            if let Err(err) = target.runtime_mut().update(0.05) {
                let mut new_keys = drain_new_journal_events(
                    target.runtime(),
                    journal_cursor,
                    &choice_path,
                    accumulator,
                );
                if let Some(k) = record_scene_error(
                    target.runtime(),
                    &err.to_string(),
                    &choice_path,
                    accumulator,
                ) {
                    new_keys.push(k);
                }
                maybe_capture_screenshots(target, accumulator, &new_keys, screenshot_dir);
                break;
            }
            drain_and_verify_audio_cues(target.runtime_mut(), audio);
            let mut step_new_keys = drain_new_journal_events_deferred(
                target.runtime(),
                journal_cursor,
                &choice_path,
                accumulator,
                &mut pending_offscreen,
            );
            clear_resolved_offscreen_sprites(target.runtime(), &mut pending_offscreen);
            total_yields += 1;

            if config.verify_save_roundtrip
                && !*save_roundtrip_checked
                && !matches!(
                    target.runtime().block(),
                    RuntimeBlock::Halted | RuntimeBlock::Ready
                )
            {
                *save_roundtrip_checked = true;
                if let Err(msg) = check_save_roundtrip(target.runtime_mut()) {
                    *save_roundtrip_ok = false;
                    if let Some(k) = accumulator.record_synthetic(
                        AuditSeverity::Error,
                        DiagnosticCategory::Save,
                        "save_roundtrip_mismatch",
                        &msg,
                        current_location(target.runtime(), &choice_path),
                        compact_trace_lines(target.runtime().diagnostics().trace()),
                    ) {
                        step_new_keys.push(k);
                    }
                }
            }

            let pos = {
                let rt = target.runtime();
                let vm_state = rt.vm().state();
                (vm_state.script_id, vm_state.pc, block_tag(rt.block()))
            };
            if last_pos == Some(pos) {
                stuck_streak += 1;
            } else {
                last_pos = Some(pos);
                stuck_streak = 1;
            }

            let visits = visit_counts.entry((pos.0, pos.1)).or_insert(0);
            *visits += 1;

            if stuck_streak >= config.stuck_threshold.max(3) {
                let cur_stem = target
                    .runtime()
                    .host()
                    .resolved_scripts()
                    .get(pos.0)
                    .map(|r| r.stem.as_str())
                    .unwrap_or("");
                if is_dev_test_loop_script(target.runtime().host().generation(), cur_stem) {
                    break;
                }
                if let Some(k) = accumulator.record_synthetic(
                    AuditSeverity::Error,
                    DiagnosticCategory::Vm,
                    "stuck_loop",
                    &format!(
                        "Scene made no progress for {stuck_streak} consecutive yields in block {}",
                        pos.2
                    ),
                    current_location(target.runtime(), &choice_path),
                    compact_trace_lines(target.runtime().diagnostics().trace()),
                ) {
                    step_new_keys.push(k);
                }
                maybe_capture_screenshots(target, accumulator, &step_new_keys, screenshot_dir);
                break;
            }
            if *visits >= config.stuck_threshold.max(4) * 3 {
                let cur_stem = target
                    .runtime()
                    .host()
                    .resolved_scripts()
                    .get(pos.0)
                    .map(|r| r.stem.as_str())
                    .unwrap_or("");
                if is_dev_test_loop_script(target.runtime().host().generation(), cur_stem)
                    || is_debug_menu_script(cur_stem)
                {
                    break;
                }
                if let Some(k) = accumulator.record_synthetic(
                    AuditSeverity::Warn,
                    DiagnosticCategory::Vm,
                    "infinite_cycle",
                    &format!(
                        "PC {} revisited {} times within a single script crawl",
                        pos.1, *visits
                    ),
                    current_location(target.runtime(), &choice_path),
                    compact_trace_lines(target.runtime().diagnostics().trace()),
                ) {
                    step_new_keys.push(k);
                }
                maybe_capture_screenshots(target, accumulator, &step_new_keys, screenshot_dir);
                break;
            }

            maybe_capture_screenshots(target, accumulator, &step_new_keys, screenshot_dir);

            let remaining_steps = max_steps.saturating_sub(step_idx + 1).max(16);
            let current_block = target.runtime().block().clone();
            let step_res = match current_block {
                RuntimeBlock::Dialogue => {
                    let rt = target.runtime_mut();
                    if let Err(err) = rt.update(0.10) {
                        Err(err)
                    } else if let Err(err) = rt.advance() {
                        Err(err)
                    } else if *rt.block() == RuntimeBlock::Dialogue {
                        rt.advance()
                    } else {
                        Ok(())
                    }
                }
                RuntimeBlock::Choice => {
                    let rt = target.runtime_mut();
                    let cur_stem = rt
                        .host()
                        .resolved_scripts()
                        .get(pos.0)
                        .map(|r| r.stem.as_str())
                        .unwrap_or("");
                    let (enabled, choice_is_debug): (Vec<usize>, bool) = rt
                        .state()
                        .choice
                        .as_ref()
                        .map(|c| {
                            let opts = c
                                .options
                                .iter()
                                .enumerate()
                                .filter(|(_, o)| o.enabled)
                                .map(|(i, _)| i)
                                .collect();
                            (opts, c.is_debug_menu)
                        })
                        .unwrap_or_default();
                    let is_debug_menu = choice_is_debug || is_debug_menu_script(cur_stem);
                    let tried = choice_tried.entry((pos.0, pos.1)).or_default();
                    let primary = if is_debug_menu {
                        // Developer jump/test menus (OP 105 or entry jump scripts) intentionally
                        // loop options back to the menu header; step through untried entries.
                        let Some(&next) = enabled.iter().find(|idx| !tried.contains(idx)) else {
                            break;
                        };
                        tried.insert(next);
                        next
                    } else if stuck_streak == 1 {
                        // Only advance to untried options when the previous choice actually ran
                        // intervening dialogue/steps and cycled back (e.g. a VN gag-choice loop).
                        // Immediate zero-yield self-loops keep repeating option 0 so `stuck_loop`
                        // still fires.
                        if let Some(&next) = enabled.iter().find(|idx| !tried.contains(idx)) {
                            tried.insert(next);
                            next
                        } else {
                            enabled.first().copied().unwrap_or(0)
                        }
                    } else {
                        enabled.first().copied().unwrap_or(0)
                    };
                    if config.branch_choices
                        && enabled.len() > 1
                        && branches_scheduled < max_branches
                    {
                        let snap = rt.save_snapshot();
                        for &alt in enabled.iter().filter(|&&idx| {
                            idx != primary && (!is_debug_menu || !tried.contains(&idx))
                        }) {
                            if branches_scheduled >= max_branches {
                                break;
                            }
                            let mut alt_path = choice_path.clone();
                            alt_path.push(alt);
                            queue.push_back(Some(PendingBranch {
                                snapshot: snap.clone(),
                                choice_path: alt_path,
                                forced_action: ForcedBranchAction::Choice(alt),
                                remaining_steps,
                            }));
                            branches_scheduled += 1;
                        }
                    }
                    choice_path.push(primary);
                    rt.choose(primary)
                }
                RuntimeBlock::OisChoice => {
                    let rt = target.runtime_mut();
                    let count = rt
                        .state()
                        .ois_choice
                        .as_ref()
                        .map_or(1, |c| c.options.len().max(1));
                    if config.branch_choices && count > 1 && branches_scheduled < max_branches {
                        let snap = rt.save_snapshot();
                        for alt in 1..count {
                            if branches_scheduled >= max_branches {
                                break;
                            }
                            let mut alt_path = choice_path.clone();
                            alt_path.push(alt);
                            queue.push_back(Some(PendingBranch {
                                snapshot: snap.clone(),
                                choice_path: alt_path,
                                forced_action: ForcedBranchAction::OisChoice(alt),
                                remaining_steps,
                            }));
                            branches_scheduled += 1;
                        }
                    }
                    choice_path.push(0);
                    rt.choose(0)
                }
                RuntimeBlock::MpTopicMenu => {
                    let rt = target.runtime_mut();
                    rt.expand_mp_topic(0);
                    rt.choose_mp_topic_option(0, 0).map(|_| ())
                }
                RuntimeBlock::DocumentPopup => target.runtime_mut().advance(),
                RuntimeBlock::MapSelect => {
                    let rt = target.runtime_mut();
                    let count = rt
                        .state()
                        .map_select
                        .as_ref()
                        .map_or(1, |m| m.places.len().max(1));
                    if config.branch_choices && count > 1 && branches_scheduled < max_branches {
                        let snap = rt.save_snapshot();
                        let mut alt_path = choice_path.clone();
                        alt_path.push(1);
                        queue.push_back(Some(PendingBranch {
                            snapshot: snap,
                            choice_path: alt_path,
                            forced_action: ForcedBranchAction::MapSelect(1),
                            remaining_steps,
                        }));
                        branches_scheduled += 1;
                    }
                    choice_path.push(0);
                    rt.select_map_place(0)
                }
                RuntimeBlock::AaaChoice => {
                    let rt = target.runtime_mut();
                    let has_opts = rt
                        .state()
                        .aaa_choice
                        .as_ref()
                        .is_some_and(|a| !a.options.is_empty());
                    if has_opts {
                        rt.resolve_aaa_choice(0)
                    } else {
                        rt.resolve_aaa_timeout()
                    }
                }
                RuntimeBlock::Tsukkomi => {
                    let rt = target.runtime_mut();
                    if config.branch_choices && branches_scheduled < max_branches {
                        let snap = rt.save_snapshot();
                        let mut alt_path = choice_path.clone();
                        alt_path.push(0);
                        queue.push_back(Some(PendingBranch {
                            snapshot: snap,
                            choice_path: alt_path,
                            forced_action: ForcedBranchAction::Tsukkomi(false),
                            remaining_steps,
                        }));
                        branches_scheduled += 1;
                    }
                    choice_path.push(1);
                    rt.resolve_tsukkomi(true)
                }
                RuntimeBlock::Movie => target.runtime_mut().skip_movie(),
                RuntimeBlock::Wait { .. } => target.runtime_mut().advance(),
                RuntimeBlock::Ready => Ok(()),
                RuntimeBlock::Halted => break,
            };

            let mut post_keys = drain_new_journal_events_deferred(
                target.runtime(),
                journal_cursor,
                &choice_path,
                accumulator,
                &mut pending_offscreen,
            );
            clear_resolved_offscreen_sprites(target.runtime(), &mut pending_offscreen);
            if let Err(err) = step_res {
                if let Some(k) = record_scene_error(
                    target.runtime(),
                    &err.to_string(),
                    &choice_path,
                    accumulator,
                ) {
                    post_keys.push(k);
                }
                maybe_capture_screenshots(target, accumulator, &post_keys, screenshot_dir);
                break;
            }
            maybe_capture_screenshots(target, accumulator, &post_keys, screenshot_dir);
        }
        drain_and_verify_audio_cues(target.runtime_mut(), audio);
        let mut tail_keys = drain_new_journal_events_deferred(
            target.runtime(),
            journal_cursor,
            &choice_path,
            accumulator,
            &mut pending_offscreen,
        );
        clear_resolved_offscreen_sprites(target.runtime(), &mut pending_offscreen);
        for (_, (ev, cp, tr)) in pending_offscreen {
            if let Some(k) = accumulator.record_event(&ev, &cp, &tr) {
                tail_keys.push(k);
            }
        }
        maybe_capture_screenshots(target, accumulator, &tail_keys, screenshot_dir);
    }

    CrawlStats {
        branches_explored,
        yields: total_yields,
    }
}

/// Drains queued `AudioCue`s during headless audit without running full software HCA/ADX/AT3
/// PCM16 decoding into `NullAudioBackend`, while still validating bank existence and headers
/// via `SceneAssetResolver`'s cached bank index and memoized header table.
fn drain_and_verify_audio_cues(rt: &mut SceneRuntime, audio: &mut NullAudioBackend) {
    let cues = rt.drain_audio_cues();
    if rt.host().verify_audio_headers {
        return;
    }
    for cue in cues {
        let res = match &cue {
            crate::AudioCue::PlayBgm {
                channel, track_id, ..
            } => rt
                .host()
                .inspect_bgm_header(*channel, *track_id)
                .inspect(|o| {
                    if o.is_some() {
                        audio.bgm_started += 1;
                    }
                }),
            crate::AudioCue::PlaySe { se_id, .. } => {
                rt.host_mut().inspect_se_header(*se_id).inspect(|o| {
                    if o.is_some() {
                        audio.se_started += 1;
                    }
                })
            }
            crate::AudioCue::PlayVoice { voice_id, .. } => {
                rt.host().inspect_voice_header(*voice_id).inspect(|o| {
                    if o.is_some() {
                        audio.voice_started += 1;
                    }
                })
            }
            crate::AudioCue::PlayNamedBgm { .. }
            | crate::AudioCue::PlayNamedSe { .. }
            | crate::AudioCue::PlayNamedVoice { .. }
            | crate::AudioCue::StopBgm { .. }
            | crate::AudioCue::StopSe { .. }
            | crate::AudioCue::StopVoice => continue,
        };
        if let Err(err) = res {
            rt.diagnostics_mut().emit(
                DiagnosticSeverity::Error,
                DiagnosticCategory::Audio,
                "audio_header_error",
                format!("Audio header inspect failed: {err}"),
            );
        }
    }
}

fn check_save_roundtrip(rt: &mut SceneRuntime) -> Result<(), String> {
    let snap = rt.save_snapshot();
    let json = serde_json::to_string(&snap).map_err(|e| format!("serialize failed: {e}"))?;
    let reloaded: SaveSnapshot =
        serde_json::from_str(&json).map_err(|e| format!("deserialize failed: {e}"))?;
    if reloaded != snap {
        return Err("SaveSnapshot JSON roundtrip did not preserve identical state".into());
    }
    rt.restore_snapshot(reloaded)
        .map_err(|e| format!("restore_snapshot failed: {e}"))?;
    Ok(())
}

fn validate_flowchart(
    flowchart: &FlowchartGraph,
    scripts_total: usize,
    accumulator: &mut FindingAccumulator,
) {
    if flowchart.nodes.is_empty() && scripts_total > 1 {
        accumulator.record_synthetic(
            AuditSeverity::Warn,
            DiagnosticCategory::Subsystem,
            "flowchart_empty",
            "FlowchartGraph extracted 0 nodes for multi-script disc",
            FindingLocation {
                script_id: 0,
                script_stem: "<flowchart>".into(),
                pc: 0,
                choice_path: Vec::new(),
            },
            Vec::new(),
        );
        return;
    }

    let mut node_ids = BTreeSet::new();
    for node in &flowchart.nodes {
        node_ids.insert(node.id.as_str());
        if scripts_total > 0 && node.script_id >= scripts_total {
            accumulator.record_synthetic(
                AuditSeverity::Error,
                DiagnosticCategory::Subsystem,
                "broken_flowchart_ref",
                &format!(
                    "Flowchart node {} targets out-of-range script_id {} (total {})",
                    node.id, node.script_id, scripts_total
                ),
                FindingLocation {
                    script_id: node.script_id,
                    script_stem: node.script_stem.clone(),
                    pc: node.insn_index,
                    choice_path: Vec::new(),
                },
                Vec::new(),
            );
        }
    }
    for edge in &flowchart.edges {
        if !node_ids.contains(edge.from_id.as_str()) || !node_ids.contains(edge.to_id.as_str()) {
            accumulator.record_synthetic(
                AuditSeverity::Warn,
                DiagnosticCategory::Subsystem,
                "broken_flowchart_edge",
                &format!(
                    "Flowchart edge {} -> {} references missing node",
                    edge.from_id, edge.to_id
                ),
                FindingLocation {
                    script_id: 0,
                    script_stem: "<flowchart>".into(),
                    pc: 0,
                    choice_path: Vec::new(),
                },
                Vec::new(),
            );
        }
    }
}

fn validate_gallery(gallery: &crate::GalleryCatalog, accumulator: &mut FindingAccumulator) {
    for group in &gallery.cg_groups {
        if group.event_image_ids.is_empty() && group.loose_gim_paths.is_empty() {
            accumulator.record_synthetic(
                AuditSeverity::Warn,
                DiagnosticCategory::Subsystem,
                "empty_gallery_cg",
                &format!("Gallery CG group #{} has no image references", group.index),
                FindingLocation {
                    script_id: 0,
                    script_stem: "<gallery>".into(),
                    pc: group.index,
                    choice_path: Vec::new(),
                },
                Vec::new(),
            );
        }
    }
}

fn drain_new_journal_events(
    rt: &SceneRuntime,
    cursor: &mut usize,
    choice_path: &[usize],
    accumulator: &mut FindingAccumulator,
) -> Vec<String> {
    let journal = rt.diagnostics().warnings_and_errors();
    let trace_lines = compact_trace_lines(rt.diagnostics().trace());
    let mut new_keys = Vec::new();
    while *cursor < journal.len() {
        let ev = &journal[*cursor];
        *cursor += 1;
        if should_suppress_stub_event(rt, ev) {
            continue;
        }
        if let Some(key) = accumulator.record_event(ev, choice_path, &trace_lines) {
            new_keys.push(key);
        }
    }
    new_keys
}

fn drain_new_journal_events_deferred(
    rt: &SceneRuntime,
    cursor: &mut usize,
    choice_path: &[usize],
    accumulator: &mut FindingAccumulator,
    pending_offscreen: &mut BTreeMap<u16, (DiagnosticEvent, Vec<usize>, Vec<String>)>,
) -> Vec<String> {
    let journal = rt.diagnostics().warnings_and_errors();
    let trace_lines = compact_trace_lines(rt.diagnostics().trace());
    let mut new_keys = Vec::new();
    while *cursor < journal.len() {
        let ev = &journal[*cursor];
        *cursor += 1;
        if should_suppress_stub_event(rt, ev) {
            continue;
        }
        if ev.code == "offscreen_portrait" {
            if let Some(slot) = parse_offscreen_sprite_slot(&ev.message) {
                pending_offscreen
                    .entry(slot)
                    .or_insert_with(|| (ev.clone(), choice_path.to_vec(), trace_lines.clone()));
                continue;
            }
        }
        if let Some(key) = accumulator.record_event(ev, choice_path, &trace_lines) {
            new_keys.push(key);
        }
    }
    new_keys
}

fn parse_offscreen_sprite_slot(message: &str) -> Option<u16> {
    let rest = message.strip_prefix("Sprite #")?;
    let digits = rest.split_whitespace().next()?;
    digits.parse::<u16>().ok()
}

fn clear_resolved_offscreen_sprites(
    rt: &SceneRuntime,
    pending_offscreen: &mut BTreeMap<u16, (DiagnosticEvent, Vec<usize>, Vec<String>)>,
) {
    pending_offscreen.retain(|slot, _| {
        let Some(p) = rt.state().portraits.get(slot) else {
            return true;
        };
        let onscreen = (-240.0..=720.0).contains(&p.x) && (-240.0..=720.0).contains(&p.y);
        !(onscreen || p.is_intentional_offscreen_tween())
    });
}

/// Returns `true` for known developer entry/jump menu scripts whose choice menus
/// intentionally cycle back to the menu header instead of exiting gameplay.
pub fn is_debug_menu_script(stem: &str) -> bool {
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "AASTARTPOINT" | "STARTPOINT" | "A00_00AA0" | "KINSTALL1" | "KINSTALL2" | "KINSTALL3"
    ) || upper.starts_with("ZZ_")
}

/// Returns `true` for developer test scripts that intentionally loop forever
/// (e.g. Gen 2.2 `ZZ_*` variable/fade/skip test loops).
pub fn is_dev_test_loop_script(generation: ogw_vfs::EngineGeneration, stem: &str) -> bool {
    generation == ogw_vfs::EngineGeneration::Gen2_2 && stem.to_ascii_uppercase().starts_with("ZZ_")
}

/// Returns `true` when `ev` is a `missing_asset` emitted inside a verified non-playable
/// dev/demo/cut-stub script whose placeholder assets do not exist on retail media.
fn should_suppress_stub_event(rt: &SceneRuntime, ev: &DiagnosticEvent) -> bool {
    if ev.code != "missing_asset" {
        return false;
    }
    let stem = ev.script_stem.as_str();
    let upper = stem.to_ascii_uppercase();
    match rt.host().generation() {
        // Verified on ULJS-00124: `s_maptest`/`s_talktest` have 0 refs on disc and reference
        // nonexistent `*_kari.gim`; `s_tgs_*` are Tokyo Game Show demo scripts referencing
        // missing `tgs_scr3_*` BTDs (only referenced by `map_tgs2.bin`).
        ogw_vfs::EngineGeneration::Gen1_0 => {
            matches!(upper.as_str(), "S_MAPTEST" | "S_TALKTEST") || upper.starts_with("S_TGS_")
        }
        // Verified on NPJH-50700: 8 `.ssb` scripts absent from `MapData.dat` (and not `*_FLG`)
        // reference placeholder assets (`BG_STREET_D.gim`, `BGM_normal.adx`, `V_M106P_AL_*.hca`)
        // that do not exist anywhere in `DATA.cpk` or `STRM.cpk`.
        ogw_vfs::EngineGeneration::CpkSsb => {
            if upper.ends_with("_FLG") {
                return false;
            }
            let Some(ref map) = rt.host().tables().toaru_map_data else {
                return false;
            };
            !map.entries.iter().any(|e| {
                let s = e.ssb_name.trim_end_matches(".ssb").trim_end_matches(".SSB");
                s.eq_ignore_ascii_case(stem)
            })
        }
        // Verified on ULJM-06115 (*Anohana*): `SE.CPK` ships 223 entries (IDs `0..=222`,
        // `sys000..sys005` + `se001..se216`); `ANO00_00_04_51` PC 60 references out-of-range
        // `SE 223` (omitted from retail `SE.CPK`).
        ogw_vfs::EngineGeneration::CpkAno => {
            upper == "ANO00_00_04_51"
                && (ev.message == "SE 223 not found"
                    || ev.message == "SE #223 not found in ACB/AWB")
        }
        _ => false,
    }
}

fn record_scene_error(
    rt: &SceneRuntime,
    message: &str,
    choice_path: &[usize],
    accumulator: &mut FindingAccumulator,
) -> Option<String> {
    // Avoid duplicating if the VM already logged the exact same error message as the latest event.
    if rt
        .diagnostics()
        .warnings_and_errors()
        .back()
        .is_some_and(|e| e.message == message)
    {
        return None;
    }
    accumulator.record_synthetic(
        AuditSeverity::Error,
        DiagnosticCategory::Vm,
        "scene_error",
        message,
        current_location(rt, choice_path),
        compact_trace_lines(rt.diagnostics().trace()),
    )
}

fn current_location(rt: &SceneRuntime, choice_path: &[usize]) -> FindingLocation {
    let vm = rt.vm().state();
    let stem = rt
        .host()
        .resolved_scripts()
        .get(vm.script_id)
        .map(|r| r.stem.clone())
        .unwrap_or_else(|| format!("script_{}", vm.script_id));
    FindingLocation {
        script_id: vm.script_id,
        script_stem: stem,
        pc: vm.pc,
        choice_path: choice_path.to_vec(),
    }
}

fn block_tag(block: &RuntimeBlock) -> &'static str {
    match block {
        RuntimeBlock::Ready => "Ready",
        RuntimeBlock::Dialogue => "Dialogue",
        RuntimeBlock::Choice => "Choice",
        RuntimeBlock::OisChoice => "OisChoice",
        RuntimeBlock::MpTopicMenu => "MpTopicMenu",
        RuntimeBlock::DocumentPopup => "DocumentPopup",
        RuntimeBlock::MapSelect => "MapSelect",
        RuntimeBlock::AaaChoice => "AaaChoice",
        RuntimeBlock::Tsukkomi => "Tsukkomi",
        RuntimeBlock::Movie => "Movie",
        RuntimeBlock::Wait { .. } => "Wait",
        RuntimeBlock::Halted => "Halted",
    }
}

/// Formats the trailing VM history into compact, clean-room-safe lines (never including
/// expanded IR dialogue strings).
fn compact_trace_lines(trace: &VecDeque<VmTraceEntry>) -> Vec<String> {
    const MAX_LINES: usize = 12;
    let skip = trace.len().saturating_sub(MAX_LINES);
    trace
        .iter()
        .skip(skip)
        .map(|entry| {
            let mut line = format!("{}:{}", entry.script_id, entry.pc);
            if let Some(op) = entry.opcode {
                line.push_str(&format!(" OP {op}"));
            }
            if let Some(v) = &entry.var_write {
                line.push_str(&format!(
                    " {:?}[{}] {}->{}",
                    v.scope, v.var_id, v.old_value, v.new_value
                ));
            } else if let Some(b) = &entry.branch {
                line.push_str(&format!(" branch={} -> {}", b.result, b.target_pc));
            }
            line
        })
        .collect()
}

struct FindingAccumulator {
    disc_id: String,
    game_title: Option<String>,
    generation: String,
    buckets: BTreeMap<String, BugFinding>,
}

impl FindingAccumulator {
    fn new(disc_id: &str, game_title: Option<&str>, generation: &str) -> Self {
        Self {
            disc_id: disc_id.to_string(),
            game_title: game_title.map(ToOwned::to_owned),
            generation: generation.to_string(),
            buckets: BTreeMap::new(),
        }
    }

    fn record_event(
        &mut self,
        event: &DiagnosticEvent,
        choice_path: &[usize],
        trace: &[String],
    ) -> Option<String> {
        self.record_raw(
            AuditSeverity::from(event.severity),
            event.category,
            &event.code,
            &event.message,
            FindingLocation {
                script_id: event.script_id,
                script_stem: event.script_stem.clone(),
                pc: event.pc,
                choice_path: choice_path.to_vec(),
            },
            trace.to_vec(),
        )
    }

    fn record_synthetic(
        &mut self,
        severity: AuditSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: &str,
        loc: FindingLocation,
        trace: Vec<String>,
    ) -> Option<String> {
        self.record_raw(severity, category, code, message, loc, trace)
    }

    fn record_raw(
        &mut self,
        severity: AuditSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: &str,
        loc: FindingLocation,
        trace: Vec<String>,
    ) -> Option<String> {
        let sanitized = sanitize_for_issue(message);
        let signature = normalize_finding_signature(code, &sanitized, &loc);
        let bug_key = compute_bug_key(&self.disc_id, category, code, &signature);
        let confidence = classify_confidence(severity, code);

        if let Some(existing) = self.buckets.get_mut(&bug_key) {
            existing.occurrences += 1;
            if severity > existing.severity {
                existing.severity = severity;
            }
            if confidence > existing.confidence {
                existing.confidence = confidence;
            }
            if !loc.script_stem.is_empty() && !existing.affected_scripts.contains(&loc.script_stem)
            {
                existing.affected_scripts.push(loc.script_stem.clone());
            }
            if existing.samples.len() < 5 && !existing.samples.contains(&loc) {
                existing.samples.push(loc);
            }
            if existing.sample_messages.len() < 5 && !existing.sample_messages.contains(&sanitized)
            {
                existing.sample_messages.push(sanitized);
            }
            return None;
        }

        let title = build_finding_title(&self.disc_id, code, &signature, &sanitized);
        let repro_command = build_repro_command(&loc);
        let affected_scripts = if loc.script_stem.is_empty() {
            Vec::new()
        } else {
            vec![loc.script_stem.clone()]
        };

        self.buckets.insert(
            bug_key.clone(),
            BugFinding {
                bug_key: bug_key.clone(),
                disc_id: self.disc_id.clone(),
                game_title: self.game_title.clone(),
                generation: self.generation.clone(),
                severity,
                confidence,
                category,
                code: code.to_string(),
                title,
                summary: sanitized.clone(),
                normalized_signature: signature,
                occurrences: 1,
                affected_scripts,
                samples: vec![loc],
                sample_messages: vec![sanitized],
                sample_trace: trace,
                screenshot_path: None,
                screenshot_url: None,
                repro_command,
            },
        );
        Some(bug_key)
    }

    fn into_findings(self, config: &AuditConfig) -> Vec<BugFinding> {
        let mut findings: Vec<BugFinding> = self
            .buckets
            .into_values()
            .filter(|f| f.severity >= config.min_severity)
            .filter(|f| {
                config.include_codes.is_empty()
                    || config
                        .include_codes
                        .iter()
                        .any(|c| c.eq_ignore_ascii_case(&f.code))
            })
            .filter(|f| {
                !config
                    .exclude_codes
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(&f.code))
            })
            .map(|mut f| {
                f.affected_scripts.sort();
                f
            })
            .collect();

        // Sort highest severity, highest confidence, then most frequent first.
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then_with(|| b.confidence.cmp(&a.confidence))
                .then_with(|| b.occurrences.cmp(&a.occurrences))
                .then_with(|| a.code.cmp(&b.code))
                .then_with(|| a.bug_key.cmp(&b.bug_key))
        });
        findings
    }
}

/// Classifies whether a diagnostic finding represents a concrete engine defect (`High`),
/// likely issue (`Medium`), or heuristic warning that may be intentional in a VN (`Low`).
pub fn classify_confidence(severity: AuditSeverity, code: &str) -> FindingConfidence {
    match code {
        "blank_dialogue" | "empty_dialogue" => FindingConfidence::Low,
        "unhandled_op"
        | "missing_asset"
        | "resolution_error"
        | "scene_error"
        | "script_load_error"
        | "branch_restore_error"
        | "stuck_loop"
        | "nan_transform"
        | "zero_scale"
        | "save_roundtrip_mismatch"
        | "broken_flowchart_ref" => FindingConfidence::High,
        "offscreen_portrait"
        | "infinite_cycle"
        | "flowchart_empty"
        | "broken_flowchart_edge"
        | "empty_gallery_cg" => FindingConfidence::Medium,
        _ => match severity {
            AuditSeverity::Error => FindingConfidence::High,
            AuditSeverity::Warn => FindingConfidence::Medium,
            AuditSeverity::Info => FindingConfidence::Low,
        },
    }
}

/// Computes a stable 16-hex-char SHA-256 fingerprint for deduplicating findings across runs.
pub fn compute_bug_key(
    disc_id: &str,
    category: DiagnosticCategory,
    code: &str,
    normalized_signature: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(disc_id.as_bytes());
    hasher.update(b"|");
    hasher.update(format!("{category:?}").as_bytes());
    hasher.update(b"|");
    hasher.update(code.as_bytes());
    hasher.update(b"|");
    hasher.update(normalized_signature.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Normalizes a diagnostic event into a grouping signature so systemic bugs collapse
/// into a single actionable finding rather than spamming one issue per line or ID.
pub fn normalize_finding_signature(
    code: &str,
    sanitized_message: &str,
    loc: &FindingLocation,
) -> String {
    match code {
        "blank_dialogue" | "empty_dialogue" | "flowchart_empty" | "save_roundtrip_mismatch" => {
            code.to_string()
        }
        "unhandled_op" => {
            // Preserve the exact opcode number and mnemonic (e.g. "Unhandled OP 1002 (SYS_SAVE_ALLOW)").
            sanitized_message.trim().to_string()
        }
        "stuck_loop" | "infinite_cycle" => {
            format!("{}:{}#{}", code, loc.script_stem, loc.pc)
        }
        "nan_transform" | "zero_scale" | "offscreen_portrait" => {
            let kind = sanitized_message
                .split_whitespace()
                .next()
                .unwrap_or("Actor");
            format!("{code}:{kind}")
        }
        "missing_asset" => normalize_missing_asset_message(sanitized_message),
        _ => normalize_numbers_in_message(sanitized_message),
    }
}

/// Normalizes named asset lookup failures (e.g. `.funi motion 通常 not found` or
/// `BustUp foo not found`) so systemic resolver gaps group into one issue with sample names.
fn normalize_missing_asset_message(msg: &str) -> String {
    const NAMED_PREFIXES: &[&str] = &[
        ".funi motion ",
        "MotionPortrait .funi ",
        "MotionPortrait v1 ",
        "BustUp ",
        "BG ",
        "BGM ",
        "SE ",
        "Voice ",
    ];
    if let Some(body) = msg.strip_suffix(" not found") {
        for prefix in NAMED_PREFIXES {
            if let Some(rest) = body.strip_prefix(prefix) {
                if !rest.is_empty() && !rest.starts_with("channel ") && !rest.contains(" channel ")
                {
                    return format!("{prefix}<NAME> not found");
                }
            }
        }
    }
    normalize_numbers_in_message(msg)
}

/// Replaces variable numeric IDs/offsets/floats in diagnostic messages with `<N>` so
/// e.g. `Voice 42 missing` and `Voice 43 missing` group into one systemic finding.
fn normalize_numbers_in_message(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let bytes = msg.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        // Handle 0xHEX tokens
        if b == b'0' && i + 2 < bytes.len() && matches!(bytes[i + 1], b'x' | b'X') {
            let start = i;
            i += 2;
            while i < bytes.len() && bytes[i].is_ascii_hexdigit() {
                i += 1;
            }
            if i > start + 2 {
                out.push_str("<HEX>");
                continue;
            }
            i = start;
        }
        // Replace standalone numeric tokens (including negative or decimal numbers),
        // while preserving digits embedded inside identifiers like `Gen2_0c` or `ULJS-00358`.
        let prev_is_ident = i > 0 && (bytes[i - 1].is_ascii_alphabetic() || bytes[i - 1] == b'_');
        let starts_num = b.is_ascii_digit()
            || (b == b'-' && i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit());
        if starts_num && !prev_is_ident {
            let start = i;
            if b == b'-' {
                i += 1;
            }
            while i < bytes.len() && (bytes[i].is_ascii_digit() || bytes[i] == b'.') {
                i += 1;
            }
            let next_is_ident = i < bytes.len() && bytes[i].is_ascii_alphabetic();
            if next_is_ident {
                out.push_str(&msg[start..i]);
            } else {
                out.push_str("<N>");
            }
            continue;
        }
        let ch = msg[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Redacts local filesystem paths and control characters so generated reports and
/// GitHub issues stay clean-room compliant and never leak local user directories.
pub fn sanitize_for_issue(input: &str) -> String {
    let mut cleaned = String::with_capacity(input.len().min(256));
    for word in input.split_whitespace() {
        if !cleaned.is_empty() {
            cleaned.push(' ');
        }
        if looks_like_local_path(word) {
            cleaned.push_str("<local-path>");
        } else {
            for ch in word.chars() {
                if !ch.is_control() {
                    cleaned.push(ch);
                }
            }
        }
    }
    if cleaned.chars().count() > 240 {
        let truncated: String = cleaned.chars().take(237).collect();
        format!("{truncated}...")
    } else {
        cleaned
    }
}

fn looks_like_local_path(token: &str) -> bool {
    let t = token.trim_matches(|c| matches!(c, '"' | '\'' | '(' | ')' | ',' | ';' | '`'));
    const UNIX_PREFIXES: &[&str] = &[
        "/Users/",
        "/Volumes/",
        "/home/",
        "/tmp/",
        "/var/",
        "/private/",
        "/opt/",
        "/mnt/",
    ];
    if UNIX_PREFIXES.iter().any(|p| t.starts_with(p)) {
        return true;
    }
    // Windows drive paths like C:\Users\... or D:/Games/...
    let bytes = t.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
}

fn build_finding_title(disc_id: &str, code: &str, signature: &str, sanitized: &str) -> String {
    let detail = match code {
        "unhandled_op" => sanitized.to_string(),
        "blank_dialogue" => "Dialogue rendered without visible background or CG".into(),
        "empty_dialogue" => "Dialogue line has no visible text".into(),
        "stuck_loop" => format!("Stuck scene loop ({signature})"),
        "infinite_cycle" => format!("Repeated PC cycle ({signature})"),
        "save_roundtrip_mismatch" => "Save/Load snapshot roundtrip mismatch".into(),
        "flowchart_empty" => "Route flowchart extracted 0 nodes".into(),
        _ => {
            if signature.len() <= 80 {
                format!("{code}: {signature}")
            } else {
                let short: String = signature.chars().take(77).collect();
                format!("{code}: {short}...")
            }
        }
    };
    let full = format!("[Audit][{disc_id}] {detail}");
    if full.chars().count() > 110 {
        let cut: String = full.chars().take(107).collect();
        format!("{cut}...")
    } else {
        full
    }
}

fn build_repro_command(loc: &FindingLocation) -> String {
    if loc.script_stem.is_empty() || loc.script_stem.starts_with('<') {
        "cargo run --release -p ogw-cli -- diagnose <path-to-iso>".to_string()
    } else {
        format!(
            "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script {} --steps 200 --trace-vm",
            loc.script_stem
        )
    }
}

/// Extracts an embedded `ogw-bug-key` marker from an existing GitHub issue body.
pub fn extract_bug_key_from_issue_body(body: &str) -> Option<&str> {
    let start = body.find(BUG_KEY_MARKER_PREFIX)? + BUG_KEY_MARKER_PREFIX.len();
    let rest = &body[start..];
    let end = rest.find(BUG_KEY_MARKER_SUFFIX)?;
    let key = rest[..end].trim();
    if key.is_empty() {
        None
    } else {
        Some(key)
    }
}

/// Formats a clean-room-compliant GitHub issue body for a [`BugFinding`], optionally
/// embedding a hosted screenshot URL when available.
pub fn format_finding_issue_body(finding: &BugFinding) -> String {
    format_finding_issue_body_with_image(finding, finding.screenshot_url.as_deref())
}

/// Same as [`format_finding_issue_body`], allowing the caller to supply an uploaded image URL.
pub fn format_finding_issue_body_with_image(
    finding: &BugFinding,
    image_url: Option<&str>,
) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let game_label = match &finding.game_title {
        Some(title) => format!("{title} (`{}` — `{}`)", finding.disc_id, finding.generation),
        None => format!("`{}` (`{}`)", finding.disc_id, finding.generation),
    };

    writeln!(out, "### Automated Audit Finding").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "| Field | Value |").unwrap();
    writeln!(out, "| :--- | :--- |").unwrap();
    writeln!(out, "| **Game** | {game_label} |").unwrap();
    writeln!(
        out,
        "| **Severity / Confidence** | `{:?}` / `{:?}` |",
        finding.severity, finding.confidence
    )
    .unwrap();
    writeln!(
        out,
        "| **Category / Code** | `{:?}` / `{}` |",
        finding.category, finding.code
    )
    .unwrap();
    writeln!(out, "| **Occurrences** | {} |", finding.occurrences).unwrap();
    writeln!(out, "| **Bug Key** | `{}` |", finding.bug_key).unwrap();
    writeln!(out).unwrap();

    if let Some(url) = image_url.filter(|u| !u.is_empty()) {
        writeln!(out, "### Screenshot").unwrap();
        writeln!(
            out,
            "![Audit screenshot ({} — {})]({url})",
            finding.disc_id, finding.code
        )
        .unwrap();
        writeln!(out).unwrap();
    }

    writeln!(out, "### Summary").unwrap();
    writeln!(out, "{}", finding.summary).unwrap();
    writeln!(out).unwrap();

    if finding.sample_messages.len() > 1 {
        writeln!(out, "### Sample Diagnostic Messages").unwrap();
        for msg in &finding.sample_messages {
            writeln!(out, "- `{msg}`").unwrap();
        }
        writeln!(out).unwrap();
    }

    if !finding.samples.is_empty() {
        writeln!(out, "### Sample Locations").unwrap();
        for loc in &finding.samples {
            if loc.choice_path.is_empty() {
                writeln!(
                    out,
                    "- `{}#{}` PC `{}`",
                    loc.script_stem, loc.script_id, loc.pc
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "- `{}#{}` PC `{}` (choices: `{:?}`)",
                    loc.script_stem, loc.script_id, loc.pc, loc.choice_path
                )
                .unwrap();
            }
        }
        writeln!(out).unwrap();
    }

    if !finding.affected_scripts.is_empty() {
        let shown: Vec<&str> = finding
            .affected_scripts
            .iter()
            .take(15)
            .map(String::as_str)
            .collect();
        let extra = finding.affected_scripts.len().saturating_sub(shown.len());
        writeln!(
            out,
            "### Affected Scripts ({})",
            finding.affected_scripts.len()
        )
        .unwrap();
        if extra > 0 {
            writeln!(out, "`{}` (+{extra} more)", shown.join("`, `")).unwrap();
        } else {
            writeln!(out, "`{}`", shown.join("`, `")).unwrap();
        }
        writeln!(out).unwrap();
    }

    if !finding.sample_trace.is_empty() {
        writeln!(out, "### Compact VM Trace (Before First Occurrence)").unwrap();
        writeln!(out, "```text").unwrap();
        for line in &finding.sample_trace {
            writeln!(out, "{line}").unwrap();
        }
        writeln!(out, "```").unwrap();
        writeln!(out).unwrap();
    }

    writeln!(out, "### Reproduction").unwrap();
    writeln!(out, "```bash").unwrap();
    writeln!(out, "{}", finding.repro_command).unwrap();
    writeln!(out, "```").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "> Generated automatically by `ogw-cli audit`. Contains structural metadata only (no copyrighted assets or dialogue)."
    )
    .unwrap();
    writeln!(
        out,
        "{}{}{}",
        BUG_KEY_MARKER_PREFIX, finding.bug_key, BUG_KEY_MARKER_SUFFIX
    )
    .unwrap();

    out
}

/// Formats a human-readable Markdown local triage report for an [`AuditBatchReport`].
pub fn format_batch_markdown(report: &AuditBatchReport) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    writeln!(out, "# OpenGuyzware Automated Bug Audit Report").unwrap();
    writeln!(out).unwrap();
    writeln!(out, "- **Games audited:** {}", report.games.len()).unwrap();
    writeln!(
        out,
        "- **Unique findings:** {} ({} errors, {} warnings; {} high-confidence)",
        report.total_findings,
        report.error_findings,
        report.warning_findings,
        report.high_confidence_findings
    )
    .unwrap();
    if !report.skipped_archives.is_empty() {
        writeln!(
            out,
            "- **Skipped compressed archives (extract to `.iso` to audit):** {}",
            report.skipped_archives.len()
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    writeln!(out, "## Per-Game Summary").unwrap();
    writeln!(out).unwrap();
    writeln!(
        out,
        "| Disc ID | Title | Gen | Scripts Crawled | Branches | Yields | Findings | Save RT | Duration |"
    )
    .unwrap();
    writeln!(
        out,
        "| :--- | :--- | :--- | ---: | ---: | ---: | ---: | :---: | ---: |"
    )
    .unwrap();
    for g in &report.games {
        let title = g.game_title.as_deref().unwrap_or(&g.source_label);
        let save_rt = if !g.save_roundtrip_checked {
            "—"
        } else if g.save_roundtrip_ok {
            "OK"
        } else {
            "FAIL"
        };
        writeln!(
            out,
            "| `{}` | {} | `{}` | {}/{} | {} | {} | {} | {} | {} ms |",
            g.disc_id,
            title,
            g.generation,
            g.scripts_crawled,
            g.scripts_total,
            g.branches_explored,
            g.total_yields,
            g.findings.len(),
            save_rt,
            g.duration_ms
        )
        .unwrap();
    }
    writeln!(out).unwrap();

    if !report.load_errors.is_empty() {
        writeln!(out, "## Load Errors").unwrap();
        for err in &report.load_errors {
            writeln!(out, "- {err}").unwrap();
        }
        writeln!(out).unwrap();
    }

    writeln!(out, "## Flagged Issues").unwrap();
    writeln!(out).unwrap();
    if report.total_findings == 0 {
        writeln!(
            out,
            "No anomalies flagged under the current filter settings."
        )
        .unwrap();
    } else {
        for g in &report.games {
            if g.findings.is_empty() {
                continue;
            }
            let title = g.game_title.as_deref().unwrap_or(&g.source_label);
            writeln!(out, "### {} (`{}` — `{}`)", title, g.disc_id, g.generation).unwrap();
            writeln!(out).unwrap();
            for f in &g.findings {
                writeln!(
                    out,
                    "- **[{:?} / {:?} / {:?}]** `{}` — {} (`{}×`, key `{}`)",
                    f.severity,
                    f.confidence,
                    f.category,
                    f.code,
                    f.summary,
                    f.occurrences,
                    f.bug_key
                )
                .unwrap();
                if let Some(first) = f.samples.first() {
                    writeln!(
                        out,
                        "  - First seen: `{}#{}` PC `{}` | Repro: `{}`",
                        first.script_stem, first.script_id, first.pc, f.repro_command
                    )
                    .unwrap();
                }
                if let Some(ref img) = f.screenshot_path {
                    writeln!(out, "  - Screenshot: `({img})`").unwrap();
                    writeln!(out, "  - ![Screenshot ({} — {})]({img})", f.disc_id, f.code).unwrap();
                }
            }
            writeln!(out).unwrap();
        }
    }

    out
}

/// Minimal representation of an existing GitHub issue used for deduplication.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExistingIssue {
    pub number: u64,
    pub title: String,
    pub state: String,
    pub bug_key: Option<String>,
}

/// Controls how findings are filtered and mapped to GitHub issues.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IssueSyncOptions {
    pub min_severity: AuditSeverity,
    pub min_confidence: FindingConfidence,
    pub max_issues: usize,
    pub refile_closed: bool,
    pub labels: Vec<String>,
}

impl Default for IssueSyncOptions {
    fn default() -> Self {
        Self {
            min_severity: AuditSeverity::Warn,
            min_confidence: FindingConfidence::Medium,
            max_issues: 20,
            refile_closed: false,
            labels: vec!["bug".to_string(), "automated-audit".to_string()],
        }
    }
}

/// Decision made by [`plan_issue_sync`] for a single finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueSyncDecision {
    Create {
        title: String,
        body: String,
        labels: Vec<String>,
    },
    SkipDuplicate {
        issue_number: u64,
        state: String,
    },
    SkipFiltered {
        reason: String,
    },
    SkipCapped,
}

/// Paired finding and planned GitHub issue action.
#[derive(Debug, Clone)]
pub struct PlannedIssueAction {
    pub bug_key: String,
    pub disc_id: String,
    pub code: String,
    pub screenshot_path: Option<String>,
    pub finding: BugFinding,
    pub decision: IssueSyncDecision,
}

/// Plans deduplicated GitHub issue creations without performing any network I/O.
pub fn plan_issue_sync(
    findings: &[BugFinding],
    existing: &[ExistingIssue],
    opts: &IssueSyncOptions,
) -> Vec<PlannedIssueAction> {
    let mut existing_by_key: BTreeMap<&str, &ExistingIssue> = BTreeMap::new();
    for issue in existing {
        if let Some(ref key) = issue.bug_key {
            // Prefer open issue match over closed if multiple exist.
            let replace = existing_by_key
                .get(key.as_str())
                .is_none_or(|prev| !prev.state.eq_ignore_ascii_case("OPEN"));
            if replace {
                existing_by_key.insert(key.as_str(), issue);
            }
        }
    }

    let mut seen_in_batch = BTreeSet::new();
    let mut planned = Vec::with_capacity(findings.len());
    let mut created_count = 0usize;

    for finding in findings {
        if !seen_in_batch.insert(finding.bug_key.clone()) {
            continue;
        }
        let decision = if finding.severity < opts.min_severity {
            IssueSyncDecision::SkipFiltered {
                reason: format!(
                    "severity {:?} below {:?}",
                    finding.severity, opts.min_severity
                ),
            }
        } else if finding.confidence < opts.min_confidence {
            IssueSyncDecision::SkipFiltered {
                reason: format!(
                    "confidence {:?} below {:?} (pass --include-low-confidence to include)",
                    finding.confidence, opts.min_confidence
                ),
            }
        } else if let Some(prev) = existing_by_key.get(finding.bug_key.as_str()) {
            let is_open = prev.state.eq_ignore_ascii_case("OPEN");
            if is_open || !opts.refile_closed {
                IssueSyncDecision::SkipDuplicate {
                    issue_number: prev.number,
                    state: prev.state.clone(),
                }
            } else if created_count >= opts.max_issues {
                IssueSyncDecision::SkipCapped
            } else {
                created_count += 1;
                let mut body = format_finding_issue_body(finding);
                body.push_str(&format!(
                    "\n> Note: Previously tracked in closed issue #{}.\n",
                    prev.number
                ));
                IssueSyncDecision::Create {
                    title: finding.title.clone(),
                    body,
                    labels: opts.labels.clone(),
                }
            }
        } else if created_count >= opts.max_issues {
            IssueSyncDecision::SkipCapped
        } else {
            created_count += 1;
            IssueSyncDecision::Create {
                title: finding.title.clone(),
                body: format_finding_issue_body(finding),
                labels: opts.labels.clone(),
            }
        };

        planned.push(PlannedIssueAction {
            bug_key: finding.bug_key.clone(),
            disc_id: finding.disc_id.clone(),
            code: finding.code.clone(),
            screenshot_path: finding.screenshot_path.clone(),
            finding: finding.clone(),
            decision,
        });
    }

    planned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_finding(
        disc_id: &str,
        severity: AuditSeverity,
        category: DiagnosticCategory,
        code: &str,
        message: &str,
    ) -> BugFinding {
        let mut acc = FindingAccumulator::new(disc_id, Some("Test Game"), "Gen2_0");
        acc.record_synthetic(
            severity,
            category,
            code,
            message,
            FindingLocation {
                script_id: 1,
                script_stem: "TEST_001".into(),
                pc: 42,
                choice_path: vec![0, 1],
            },
            vec!["1:40 OP 1002".into(), "1:42 OP 1002".into()],
        );
        acc.into_findings(&AuditConfig {
            min_severity: AuditSeverity::Info,
            ..Default::default()
        })
        .pop()
        .unwrap()
    }

    #[test]
    fn groups_systemic_asset_and_opcode_findings_deterministically() {
        let mut acc = FindingAccumulator::new("ULJS-00358", Some("Oreimo"), "Gen2_0");
        for (pc, voice_id) in [(10, 42), (20, 43), (30, 99)] {
            acc.record_synthetic(
                AuditSeverity::Error,
                DiagnosticCategory::Audio,
                "missing_asset",
                &format!("Voice {voice_id} missing in /Users/alice/roms/game.iso"),
                FindingLocation {
                    script_id: 1,
                    script_stem: "AKYO_0000A".into(),
                    pc,
                    choice_path: vec![],
                },
                vec![],
            );
        }
        acc.record_synthetic(
            AuditSeverity::Warn,
            DiagnosticCategory::Vm,
            "unhandled_op",
            "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
            FindingLocation {
                script_id: 0,
                script_stem: "AASTARTPOINT".into(),
                pc: 2,
                choice_path: vec![],
            },
            vec![],
        );
        acc.record_synthetic(
            AuditSeverity::Warn,
            DiagnosticCategory::Vm,
            "unhandled_op",
            "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
            FindingLocation {
                script_id: 2,
                script_stem: "AKYO_0010A".into(),
                pc: 15,
                choice_path: vec![],
            },
            vec![],
        );

        let findings = acc.into_findings(&AuditConfig::default());
        assert_eq!(findings.len(), 2);
        // Error comes before Warn.
        assert_eq!(findings[0].code, "missing_asset");
        assert_eq!(findings[0].occurrences, 3);
        assert!(!findings[0].summary.contains("/Users/alice"));
        assert!(findings[0].summary.contains("<local-path>"));
        assert_eq!(findings[1].code, "unhandled_op");
        assert_eq!(findings[1].occurrences, 2);
        assert_eq!(
            findings[1].affected_scripts,
            vec!["AASTARTPOINT", "AKYO_0010A"]
        );

        // Key is deterministic across runs.
        let key_again = compute_bug_key(
            "ULJS-00358",
            DiagnosticCategory::Vm,
            "unhandled_op",
            &findings[1].normalized_signature,
        );
        assert_eq!(findings[1].bug_key, key_again);
    }

    #[test]
    fn issue_body_embeds_extractable_bug_key_and_redacts_paths() {
        let finding = sample_finding(
            "ULJS-00459",
            AuditSeverity::Error,
            DiagnosticCategory::Asset,
            "missing_asset",
            "Failed to open /Volumes/SSD0/secret/game.iso texture #12",
        );
        let body = format_finding_issue_body(&finding);
        assert_eq!(
            extract_bug_key_from_issue_body(&body),
            Some(finding.bug_key.as_str())
        );
        assert!(!body.contains("/Volumes/SSD0"));
        assert!(body.contains("<local-path>"));
        assert!(body.contains("ogw-cli -- diagnose <path-to-iso> --script TEST_001"));
    }

    #[test]
    fn plan_issue_sync_deduplicates_filters_and_caps() {
        let f_err = sample_finding(
            "ULJS-00358",
            AuditSeverity::Error,
            DiagnosticCategory::Vm,
            "stuck_loop",
            "Scene stuck",
        );
        let f_op = sample_finding(
            "ULJS-00358",
            AuditSeverity::Warn,
            DiagnosticCategory::Vm,
            "unhandled_op",
            "Unhandled OP 1002 (SYS_SAVE_ALLOW)",
        );
        let f_blank = sample_finding(
            "ULJS-00358",
            AuditSeverity::Warn,
            DiagnosticCategory::Render,
            "blank_dialogue",
            "Dialogue without a visible background or CG",
        );
        let f_extra = sample_finding(
            "ULJS-00459",
            AuditSeverity::Error,
            DiagnosticCategory::Audio,
            "missing_asset",
            "BGM 9 missing",
        );

        let existing = vec![ExistingIssue {
            number: 12,
            title: f_op.title.clone(),
            state: "OPEN".into(),
            bug_key: Some(f_op.bug_key.clone()),
        }];

        let opts = IssueSyncOptions {
            max_issues: 1,
            ..Default::default()
        };
        let plan = plan_issue_sync(
            &[
                f_err.clone(),
                f_op.clone(),
                f_blank.clone(),
                f_extra.clone(),
            ],
            &existing,
            &opts,
        );
        assert_eq!(plan.len(), 4);
        assert!(matches!(plan[0].decision, IssueSyncDecision::Create { .. }));
        assert_eq!(
            plan[1].decision,
            IssueSyncDecision::SkipDuplicate {
                issue_number: 12,
                state: "OPEN".into()
            }
        );
        assert!(matches!(
            plan[2].decision,
            IssueSyncDecision::SkipFiltered { .. }
        ));
        assert_eq!(plan[3].decision, IssueSyncDecision::SkipCapped);
    }

    #[test]
    fn discover_game_sources_scans_isos_and_notes_archives() {
        let root = std::env::temp_dir().join(format!(
            "ogw-audit-discover-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("game_a.iso"), b"iso").unwrap();
        std::fs::write(root.join("game_b.7z"), b"7z").unwrap();
        let umd_dir = root.join("extracted_game");
        std::fs::create_dir_all(umd_dir.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(umd_dir.join("PSP_GAME/PARAM.SFO"), b"sfo").unwrap();

        let found = discover_game_sources(&root).unwrap();
        assert_eq!(found.sources.len(), 2);
        assert_eq!(found.skipped_archives, vec!["game_b.7z"]);

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn sanitize_redacts_windows_and_unix_paths() {
        let s = sanitize_for_issue(
            r#"Error reading C:\Users\bob\roms\game.iso and /Users/bob/Desktop/test.iso"#,
        );
        assert!(!s.contains("bob"));
        assert_eq!(s, "Error reading <local-path> and <local-path>");
    }

    #[test]
    fn issue_body_embeds_screenshot_when_url_supplied() {
        let mut finding = sample_finding(
            "ULJS-00358",
            AuditSeverity::Warn,
            DiagnosticCategory::Portrait,
            "offscreen_portrait",
            "Live2D #1 offscreen_portrait at (900, 10) scale (1, 1)",
        );
        finding.screenshot_path = Some("screenshots/ULJS-00358_deadbeef.png".into());
        let url = "https://github.com/lasscat/OpenGuyzware/releases/download/audit-screenshots/ULJS-00358_deadbeef.png";
        let body = format_finding_issue_body_with_image(&finding, Some(url));
        assert!(body.contains("### Screenshot"));
        assert!(body.contains(&format!(
            "![Audit screenshot (ULJS-00358 — offscreen_portrait)]({url})"
        )));
        assert_eq!(
            extract_bug_key_from_issue_body(&body),
            Some(finding.bug_key.as_str())
        );
    }

    #[test]
    fn finding_supports_screenshot_excludes_non_scene_findings() {
        let scene_loc = FindingLocation {
            script_id: 1,
            script_stem: "AKYO_0000A".into(),
            pc: 12,
            choice_path: vec![],
        };
        let flowchart_loc = FindingLocation {
            script_id: 0,
            script_stem: "<flowchart>".into(),
            pc: 0,
            choice_path: vec![],
        };
        assert!(finding_supports_screenshot(
            DiagnosticCategory::Portrait,
            "offscreen_portrait",
            &scene_loc
        ));
        assert!(!finding_supports_screenshot(
            DiagnosticCategory::Subsystem,
            "flowchart_empty",
            &flowchart_loc
        ));
        assert!(!finding_supports_screenshot(
            DiagnosticCategory::Vm,
            "script_load_error",
            &scene_loc
        ));
        assert_eq!(
            screenshot_filename("ULJS-00358/D1", "0123456789abcdef"),
            "ULJS-00358_D1_0123456789abcdef.png"
        );
    }

    #[test]
    fn groups_named_missing_assets_into_one_systemic_finding() {
        let mut acc = FindingAccumulator::new("ULJS-00371", Some("Tsuisou"), "Gen2_0b");
        for mot in ["微笑", "笑い", "通常", "驚き"] {
            acc.record_synthetic(
                AuditSeverity::Warn,
                DiagnosticCategory::Portrait,
                "missing_asset",
                &format!(".funi motion {mot} not found"),
                FindingLocation {
                    script_id: 1,
                    script_stem: "A01_0010".into(),
                    pc: 10,
                    choice_path: vec![],
                },
                vec![],
            );
        }
        let findings = acc.into_findings(&AuditConfig::default());
        assert_eq!(findings.len(), 1);
        assert_eq!(findings[0].occurrences, 4);
        assert_eq!(
            findings[0].normalized_signature,
            ".funi motion <NAME> not found"
        );
        assert_eq!(findings[0].sample_messages.len(), 4);
    }

    #[test]
    fn debug_menu_self_loop_steps_through_options_while_gameplay_flags_stuck_loop() {
        let unique = format!(
            "ogw_audit_debug_menu_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00358|0000000000000000|0001|G             |",
        )
        .unwrap();
        let make_choice = |target0: u32, target1: u32| -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(&2u32.to_le_bytes());
            for (t, label) in [(target0, "A"), (target1, "B")] {
                p.extend_from_slice(&t.to_le_bytes());
                let units: Vec<u16> = label.encode_utf16().collect();
                p.extend_from_slice(&(units.len() as u32).to_le_bytes());
                for u in units {
                    p.extend_from_slice(&u.to_le_bytes());
                }
                p.extend_from_slice(&0u32.to_le_bytes()); // no cond
            }
            p.extend_from_slice(&0u32.to_le_bytes()); // no cancel
            p
        };
        let pack_obj = |insns: &[(u16, &[u8])]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x30u32.to_le_bytes());
            let mut ts = [0u16; 20];
            for (i, u) in "2011/01/01".encode_utf16().enumerate() {
                ts[i] = u;
            }
            for u in ts {
                out.extend_from_slice(&u.to_le_bytes());
            }
            for (op, pay) in insns {
                let raw = 6 + pay.len();
                let rsz = raw.div_ceil(16) * 16;
                out.extend_from_slice(&(rsz as u32).to_le_bytes());
                out.extend_from_slice(&op.to_le_bytes());
                out.extend_from_slice(pay);
                out.resize(out.len() + (rsz - raw), 0);
            }
            out
        };
        let build_gpda = |entries: &[(&str, &[u8])]| -> Vec<u8> {
            let mut names = Vec::new();
            let mut offs = Vec::new();
            for (name, _) in entries {
                offs.push(names.len());
                names.extend_from_slice(&(name.len() as u32).to_le_bytes());
                names.extend_from_slice(name.as_bytes());
            }
            let tbl_sz = 16 + entries.len() * 16;
            let name_base = tbl_sz;
            let mut data_off = (name_base + names.len()).div_ceil(2048) * 2048;
            let mut data_offs = Vec::new();
            for (_, b) in entries {
                data_offs.push(data_off);
                data_off += b.len().div_ceil(2048) * 2048;
            }
            let mut out = vec![0u8; data_off.max(2048)];
            let out_len = out.len() as u32;
            out[..4].copy_from_slice(b"GPDA");
            out[4..8].copy_from_slice(&out_len.to_le_bytes());
            out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
            for (i, (name, b)) in entries.iter().enumerate() {
                let e = 16 + i * 16;
                out[e..e + 4].copy_from_slice(&(data_offs[i] as u32).to_le_bytes());
                out[e + 8..e + 12].copy_from_slice(&(b.len() as u32).to_le_bytes());
                out[e + 12..e + 16].copy_from_slice(&((name_base + offs[i]) as u32).to_le_bytes());
                out[data_offs[i]..data_offs[i] + b.len()].copy_from_slice(b);
                let _ = name;
            }
            out[name_base..name_base + names.len()].copy_from_slice(&names);
            out
        };
        let obj_debug = pack_obj(&[(105, &make_choice(0, 1)), (705, &[0; 4])]);
        let obj_play = pack_obj(&[(103, &make_choice(0, 1)), (705, &[0; 4])]);
        let empty_vp = build_gpda(&[]);
        let mut res = vec![0u8; 32768];
        res[2048..2048 + obj_debug.len()].copy_from_slice(&obj_debug);
        res[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
        res[10240..10240 + obj_play.len()].copy_from_slice(&obj_play);
        res[14336..14336 + empty_vp.len()].copy_from_slice(&empty_vp);
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &res).unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"CPK ").unwrap();
        let sm = format!(
            "resource.dat 0 32768 0 0 1 \r\n\
             \tscript.dat 2048 16384 0 0 1 \r\n\
             \t\tDBG.dat 2048 8192 0 0 2 \r\n\
             \t\t\tDBG.dat 2048 8192 0 0 2 \r\n\
             \t\t\t\tDBG.obj.gz 2048 {} 0 \r\n\
             \t\t\t\tDBG.dat.gz 6144 {} 0 \r\n\
             \t\tPLAY.dat 10240 8192 0 0 2 \r\n\
             \t\t\tPLAY.dat 10240 8192 0 0 2 \r\n\
             \t\t\t\tPLAY.obj.gz 10240 {} 0 \r\n\
             \t\t\t\tPLAY.dat.gz 14336 {} 0 \r\n",
            obj_debug.len(),
            empty_vp.len(),
            obj_play.len(),
            empty_vp.len()
        );
        let text_gpda = build_gpda(&[("scriptname.txt.gz", b"DBG.txt\r\nPLAY.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&2u32.to_le_bytes());
        z1.extend_from_slice(&2u32.to_le_bytes());
        z1.extend_from_slice(&2u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let z3 = 0u32.to_le_bytes().to_vec();
        let script_gpda = build_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first = build_gpda(&[
            ("seekmap.dat", sm.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();

        let run_script = |stem: &str| {
            let vfs = MountedVfs::open(&root).unwrap();
            let mut rt = SceneRuntime::open(vfs, Some(stem)).unwrap();
            struct Wrap<'a>(&'a mut SceneRuntime);
            impl AuditTarget for Wrap<'_> {
                fn runtime(&self) -> &SceneRuntime {
                    self.0
                }
                fn runtime_mut(&mut self) -> &mut SceneRuntime {
                    self.0
                }
                fn capture_png(&mut self) -> Option<Vec<u8>> {
                    None
                }
            }
            let mut acc = FindingAccumulator::new("ULJS-00358", None, "Gen2_0");
            let mut audio = NullAudioBackend::default();
            let mut cursor = 0usize;
            let mut checked = false;
            let mut ok = true;
            let cfg = AuditConfig {
                steps_per_script: 25,
                stuck_threshold: 5,
                branch_choices: false,
                ..Default::default()
            };
            crawl_script_with_branches(
                &mut Wrap(&mut rt),
                &cfg,
                &mut audio,
                &mut cursor,
                &mut acc,
                &mut checked,
                &mut ok,
                None,
            );
            acc.into_findings(&cfg)
        };
        assert!(run_script("DBG").iter().all(|f| f.code != "stuck_loop"));
        assert!(run_script("PLAY").iter().any(|f| f.code == "stuck_loop"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn debug_menu_and_dev_test_loop_classifiers_stay_scoped() {
        assert!(is_debug_menu_script("AASTARTPOINT"));
        assert!(is_debug_menu_script("StartPoint"));
        assert!(is_debug_menu_script("A00_00AA0"));
        assert!(is_debug_menu_script("ZZ_0003"));
        assert!(!is_debug_menu_script("_0021min9"));
        assert!(!is_debug_menu_script("s_a057ess0"));

        assert!(is_dev_test_loop_script(
            ogw_vfs::EngineGeneration::Gen2_2,
            "ZZ_0005"
        ));
        assert!(!is_dev_test_loop_script(
            ogw_vfs::EngineGeneration::Gen2_2,
            "A_K01_01"
        ));
        assert!(!is_dev_test_loop_script(
            ogw_vfs::EngineGeneration::Gen1_1,
            "ZZ_0005"
        ));
    }

    #[test]
    fn gag_choice_loop_tries_next_enabled_option_to_escape() {
        let unique = format!(
            "ogw_audit_gag_choice_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        );
        let root = std::env::temp_dir().join(&unique);
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"ULJS-00358|0000000000000000|0001|G             |",
        )
        .unwrap();
        let make_choice = |target0: u32, target1: u32| -> Vec<u8> {
            let mut p = Vec::new();
            p.extend_from_slice(&2u32.to_le_bytes());
            for (t, label) in [(target0, "Loop"), (target1, "Proceed")] {
                p.extend_from_slice(&t.to_le_bytes());
                let units: Vec<u16> = label.encode_utf16().collect();
                p.extend_from_slice(&(units.len() as u32).to_le_bytes());
                for u in units {
                    p.extend_from_slice(&u.to_le_bytes());
                }
                p.extend_from_slice(&0u32.to_le_bytes());
            }
            p.extend_from_slice(&0u32.to_le_bytes());
            p
        };
        let pack_obj = |insns: &[(u16, &[u8])]| -> Vec<u8> {
            let mut out = Vec::new();
            out.extend_from_slice(&(insns.len() as u32).to_le_bytes());
            out.extend_from_slice(&0x30u32.to_le_bytes());
            out.resize(0x30, 0);
            for (op, pay) in insns {
                let raw = 6 + pay.len();
                let rsz = raw.div_ceil(16) * 16;
                out.extend_from_slice(&(rsz as u32).to_le_bytes());
                out.extend_from_slice(&op.to_le_bytes());
                out.extend_from_slice(pay);
                out.resize(out.len() + (rsz - raw), 0);
            }
            out
        };
        let build_gpda = |entries: &[(&str, &[u8])]| -> Vec<u8> {
            let mut names = Vec::new();
            let mut offs = Vec::new();
            for (name, _) in entries {
                offs.push(names.len());
                names.extend_from_slice(&(name.len() as u32).to_le_bytes());
                names.extend_from_slice(name.as_bytes());
            }
            let tbl_sz = 16 + entries.len() * 16;
            let name_base = tbl_sz;
            let mut data_off = (name_base + names.len()).div_ceil(2048) * 2048;
            let mut data_offs = Vec::new();
            for (_, b) in entries {
                data_offs.push(data_off);
                data_off += b.len().div_ceil(2048) * 2048;
            }
            let mut out = vec![0u8; data_off.max(2048)];
            let out_len = out.len() as u32;
            out[..4].copy_from_slice(b"GPDA");
            out[4..8].copy_from_slice(&out_len.to_le_bytes());
            out[12..16].copy_from_slice(&(entries.len() as u32).to_le_bytes());
            for (i, (_, b)) in entries.iter().enumerate() {
                let e = 16 + i * 16;
                out[e..e + 4].copy_from_slice(&(data_offs[i] as u32).to_le_bytes());
                out[e + 8..e + 12].copy_from_slice(&(b.len() as u32).to_le_bytes());
                out[e + 12..e + 16].copy_from_slice(&((name_base + offs[i]) as u32).to_le_bytes());
                out[data_offs[i]..data_offs[i] + b.len()].copy_from_slice(b);
            }
            out[name_base..name_base + names.len()].copy_from_slice(&names);
            out
        };
        // Option 0 shows gag dialogue then jumps back to PC 0; option 1 halts cleanly at PC 3.
        let make_dlg = |txt: &str| -> Vec<u8> {
            let mut p = Vec::new();
            p.push(0); // Gen 2.0 leading wait flag
            p.extend_from_slice(&(-1i16).to_le_bytes());
            p.extend_from_slice(&(-1i16).to_le_bytes());
            let units: Vec<u16> = txt.encode_utf16().collect();
            p.extend_from_slice(&(units.len() as u32).to_le_bytes());
            for u in units {
                p.extend_from_slice(&u.to_le_bytes());
            }
            p
        };
        let gag_dlg = make_dlg("Nope!");
        let choice_pay = make_choice(1, 3);
        let jump_pay = 0u32.to_le_bytes();
        let obj = pack_obj(&[
            (103, &choice_pay),
            (100, &gag_dlg),
            (702, &jump_pay),
            (705, &[0; 4]),
        ]);
        let empty_vp = build_gpda(&[]);
        let mut res = vec![0u8; 16384];
        res[2048..2048 + obj.len()].copy_from_slice(&obj);
        res[6144..6144 + empty_vp.len()].copy_from_slice(&empty_vp);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &res).unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"CPK ").unwrap();
        let sm = format!(
            "resource.dat 0 16384 0 0 1 \r\n\
             \tscript.dat 2048 8192 0 0 1 \r\n\
             \t\tGAG.dat 2048 8192 0 0 2 \r\n\
             \t\t\tGAG.dat 2048 8192 0 0 2 \r\n\
             \t\t\t\tGAG.obj.gz 2048 {} 0 \r\n\
             \t\t\t\tGAG.dat.gz 6144 {} 0 \r\n",
            obj.len(),
            empty_vp.len()
        );
        let text_gpda = build_gpda(&[("scriptname.txt.gz", b"GAG.txt\r\n")]);
        let z1 = [1u32, 1]
            .into_iter()
            .flat_map(|v| v.to_le_bytes())
            .collect::<Vec<_>>();
        let script_gpda = build_gpda(&[
            ("zz1.tmp", &z1),
            ("zz2.tmp", &0u32.to_le_bytes()),
            ("zz3.tmp", &0u32.to_le_bytes()),
        ]);
        let first = build_gpda(&[
            ("seekmap.dat", sm.as_bytes()),
            ("text.dat", &text_gpda),
            ("script.dat", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let mut rt = SceneRuntime::open(vfs, Some("GAG")).unwrap();
        struct Wrap<'a>(&'a mut SceneRuntime);
        impl AuditTarget for Wrap<'_> {
            fn runtime(&self) -> &SceneRuntime {
                self.0
            }
            fn runtime_mut(&mut self) -> &mut SceneRuntime {
                self.0
            }
            fn capture_png(&mut self) -> Option<Vec<u8>> {
                None
            }
        }
        let mut acc = FindingAccumulator::new("ULJS-00358", None, "Gen2_0");
        let mut audio = NullAudioBackend::default();
        let mut cursor = 0usize;
        let mut checked = false;
        let mut ok = true;
        let cfg = AuditConfig {
            steps_per_script: 40,
            stuck_threshold: 5,
            branch_choices: false,
            ..Default::default()
        };
        crawl_script_with_branches(
            &mut Wrap(&mut rt),
            &cfg,
            &mut audio,
            &mut cursor,
            &mut acc,
            &mut checked,
            &mut ok,
            None,
        );
        let findings = acc.into_findings(&cfg);
        assert!(findings.iter().all(|f| f.code != "infinite_cycle"));
        assert_eq!(*rt.block(), RuntimeBlock::Halted);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn deferred_offscreen_sprite_slot_parser_and_cleanup() {
        assert_eq!(
            parse_offscreen_sprite_slot("Sprite #2 offscreen_portrait at (736, 0) scale (1, 1)"),
            Some(2)
        );
        assert_eq!(
            parse_offscreen_sprite_slot("Live2D #1 offscreen_portrait at (900, 10) scale (1, 1)"),
            None
        );
    }
}
