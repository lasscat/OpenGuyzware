//! Unified human review HTML dashboard, persistent triage decisions, visual diff
//! report types, and clean-room prioritized fix-queue Markdown export.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io;
use std::path::{Component, Path};

use ogw_gfx::FrameDiffMetrics;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::report::sanitize_for_issue;
use super::verify_fix::{FixVerificationRecord, FixVerificationStatus, VerifyFixBatchReport};
use super::{AuditBatchReport, AuditSeverity, BugFinding, FindingConfidence};
use crate::{HumanBugFlag, HumanFlagSeverity};

fn default_schema_version() -> u32 {
    1
}

/// Human reviewer triage status for a finding identified by its deterministic `bug_key`.
#[derive(
    Debug, Default, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum ReviewStatus {
    #[default]
    Pending,
    ConfirmedFix,
    ApprovedFalsePositive,
    Deferred,
    VerifiedFixed,
}

impl ReviewStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::ConfirmedFix => "confirmed_fix",
            Self::ApprovedFalsePositive => "approved_false_positive",
            Self::Deferred => "deferred",
            Self::VerifiedFixed => "verified_fixed",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pending => "Pending",
            Self::ConfirmedFix => "Confirmed Fix",
            Self::ApprovedFalsePositive => "Approved FP",
            Self::Deferred => "Deferred",
            Self::VerifiedFixed => "Signed Off Fixed",
        }
    }
}

/// Single persisted human triage decision for a finding.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageDecision {
    pub bug_key: String,
    pub status: ReviewStatus,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub updated_at_unix_secs: u64,
}

/// Collection of persisted triage decisions exported by `review.html` or CLI tooling.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TriageDecisionSet {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub decisions: BTreeMap<String, TriageDecision>,
}

impl Default for TriageDecisionSet {
    fn default() -> Self {
        Self {
            schema_version: default_schema_version(),
            decisions: BTreeMap::new(),
        }
    }
}

impl TriageDecisionSet {
    /// Loads a [`TriageDecisionSet`] from a JSON file.
    pub fn load_from_path(path: &Path) -> io::Result<Self> {
        let raw = std::fs::read_to_string(path)?;
        let mut parsed: Self = serde_json::from_str(&raw)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if parsed.schema_version == 0 {
            parsed.schema_version = default_schema_version();
        }
        for decision in parsed.decisions.values_mut() {
            decision.note = sanitize_for_issue(&decision.note);
        }
        Ok(parsed)
    }

    /// Saves this [`TriageDecisionSet`] as pretty-printed JSON, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent)?;
        }
        let json = serde_json::to_vec_pretty(self)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        std::fs::write(path, json)
    }

    /// Inserts or replaces a triage decision, sanitizing its reviewer note.
    pub fn upsert(&mut self, mut decision: TriageDecision) {
        decision.note = sanitize_for_issue(&decision.note);
        self.decisions.insert(decision.bug_key.clone(), decision);
    }

    /// Merges another decision set into `self`. Newer `updated_at_unix_secs` wins; when timestamps
    /// tie, a non-`Pending` status replaces `Pending`.
    pub fn merge(&mut self, other: &Self) {
        for (key, incoming) in &other.decisions {
            let mut clean = incoming.clone();
            clean.note = sanitize_for_issue(&clean.note);
            match self.decisions.get(key) {
                None => {
                    self.decisions.insert(key.clone(), clean);
                }
                Some(existing) => {
                    let newer = clean.updated_at_unix_secs > existing.updated_at_unix_secs;
                    let tie_breaks_pending = clean.updated_at_unix_secs
                        == existing.updated_at_unix_secs
                        && existing.status == ReviewStatus::Pending
                        && clean.status != ReviewStatus::Pending;
                    if newer || tie_breaks_pending {
                        self.decisions.insert(key.clone(), clean);
                    }
                }
            }
        }
    }

    /// Returns the recorded [`ReviewStatus`] for `bug_key`, defaulting to [`ReviewStatus::Pending`].
    pub fn status_for(&self, bug_key: &str) -> ReviewStatus {
        self.decisions
            .get(bug_key)
            .map(|d| d.status)
            .unwrap_or(ReviewStatus::Pending)
    }

    /// Returns the sanitized reviewer note for `bug_key`, if any.
    pub fn note_for(&self, bug_key: &str) -> &str {
        self.decisions
            .get(bug_key)
            .map(|d| d.note.as_str())
            .unwrap_or("")
    }

    /// Returns the timestamp for `bug_key`, or `0` if unrecorded.
    pub fn updated_at_for(&self, bug_key: &str) -> u64 {
        self.decisions
            .get(bug_key)
            .map(|d| d.updated_at_unix_secs)
            .unwrap_or(0)
    }
}

/// Computes a deterministic 16-hex-char SHA-256 key for a visual frame diff entry.
pub fn compute_frame_diff_bug_key(frame_name: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"frame_diff");
    hasher.update(b"|");
    hasher.update(frame_name.as_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for byte in &digest[..8] {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Infers a PSP/PS3 disc ID prefix (e.g. `ULJS-00293` or `BLJS-10238`) from a frame filename.
/// Returns `"UNKNOWN"` when no standard disc ID prefix is found.
pub fn infer_disc_id_from_filename(name: &str) -> String {
    let upper = name.to_ascii_uppercase();
    let bytes = upper.as_bytes();
    if bytes.len() >= 10 {
        for start in 0..=bytes.len() - 10 {
            let valid_prefix = bytes[start..start + 4].iter().all(u8::is_ascii_alphabetic);
            let valid_sep = bytes[start + 4] == b'-';
            let valid_digits = bytes[start + 5..start + 10].iter().all(u8::is_ascii_digit);
            if valid_prefix && valid_sep && valid_digits {
                let left_ok = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
                let right_ok =
                    start + 10 == bytes.len() || !bytes[start + 10].is_ascii_alphanumeric();
                if left_ok && right_ok {
                    return upper[start..start + 10].to_string();
                }
            }
        }
    }
    "UNKNOWN".to_string()
}

/// Single frame comparison result stored in `diff-report.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameDiffEntry {
    pub bug_key: String,
    pub frame_name: String,
    pub disc_id: String,
    /// One of `"pass"`, `"regressed"`, `"dimension_mismatch"`, `"missing_candidate"`, `"missing_baseline"`.
    pub status: String,
    pub regressed: bool,
    pub threshold: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metrics: Option<FrameDiffMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub candidate_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_by_side_image: Option<String>,
}

/// Batch golden-frame comparison report produced by `ogw-cli diff-frames`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FrameDiffBatchReport {
    pub generated_at_unix_secs: u64,
    pub threshold: f32,
    pub channel_tolerance: u8,
    pub total_frames: usize,
    pub regressed_frames: usize,
    pub missing_frames: usize,
    pub entries: Vec<FrameDiffEntry>,
}

/// Loaded human-flagged screenshot bundle from `diagnostics/human-flags/<bundle>/`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedHumanFlag {
    pub flag: HumanBugFlag,
    pub bundle_name: String,
    pub clean_image_rel: Option<String>,
    pub annotated_image_rel: Option<String>,
    pub ppsspp_image_rel: Option<String>,
    pub compare_image_rel: Option<String>,
}

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

fn normalize_path_components(path: &Path) -> Vec<Component<'_>> {
    let mut out = Vec::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.last(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    out
}

/// Computes a clean POSIX-separated relative path from directory `from_dir` to `target_path`.
/// Returns `None` if a relative path cannot be formed (e.g. mismatched roots/drives).
pub fn compute_relative_path(from_dir: &Path, target_path: &Path) -> Option<String> {
    let from_abs = std::fs::canonicalize(from_dir).unwrap_or_else(|_| from_dir.to_path_buf());
    let target_abs =
        std::fs::canonicalize(target_path).unwrap_or_else(|_| target_path.to_path_buf());

    let from_comps = normalize_path_components(&from_abs);
    let target_comps = normalize_path_components(&target_abs);

    // Require matching root/prefix so we never emit absolute paths.
    let same_root = match (from_comps.first(), target_comps.first()) {
        (Some(Component::Prefix(a)), Some(Component::Prefix(b))) => a == b,
        (Some(Component::RootDir), Some(Component::RootDir)) => true,
        (Some(Component::Normal(_)), Some(Component::Normal(_))) => true,
        (None, Some(Component::Normal(_))) | (Some(Component::Normal(_)), None) => true,
        (None, None) => true,
        _ => false,
    };
    if !same_root {
        return None;
    }

    let mut common = 0usize;
    while common < from_comps.len()
        && common < target_comps.len()
        && from_comps[common] == target_comps[common]
    {
        common += 1;
    }

    let mut parts: Vec<String> = Vec::new();
    for comp in &from_comps[common..] {
        if matches!(comp, Component::Normal(_) | Component::ParentDir) {
            parts.push("..".to_string());
        }
    }
    for comp in &target_comps[common..] {
        match comp {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::ParentDir => parts.push("..".to_string()),
            _ => {}
        }
    }

    if parts.is_empty() {
        Some(String::new())
    } else {
        Some(parts.join("/"))
    }
}

/// Computes a trailing-slash relative URL prefix from `from_dir` to `target_dir` (e.g. `"../audit/"`).
/// Returns `""` when both paths refer to the same directory or no relative prefix can be formed.
pub fn compute_relative_prefix(from_dir: &Path, target_dir: &Path) -> String {
    match compute_relative_path(from_dir, target_dir) {
        Some(rel) if !rel.is_empty() => format!("{rel}/"),
        _ => String::new(),
    }
}

/// Scans subdirectories of `dir` for `flag.json` bundles and resolves relative image paths.
pub fn load_human_flags_from_dir(dir: &Path, relative_to: Option<&Path>) -> Vec<LoadedHumanFlag> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut subdirs: Vec<_> = read_dir
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_dir())
        .collect();
    subdirs.sort();

    let mut out = Vec::new();
    for bundle_dir in subdirs {
        let flag_path = bundle_dir.join("flag.json");
        let Ok(raw) = std::fs::read_to_string(&flag_path) else {
            continue;
        };
        let Ok(flag) = serde_json::from_str::<HumanBugFlag>(&raw) else {
            continue;
        };
        let bundle_name = bundle_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("flag")
            .to_string();

        let resolve_img = |candidate: &str, fallback: &str| -> Option<String> {
            let fname = if is_safe_single_filename(candidate) {
                candidate
            } else {
                fallback
            };
            let full = bundle_dir.join(fname);
            if !full.is_file() {
                return None;
            }
            if let Some(base) = relative_to {
                if let Some(rel) = compute_relative_path(base, &full) {
                    return Some(rel);
                }
            }
            Some(format!("{bundle_name}/{fname}"))
        };

        let clean_image_rel = resolve_img(&flag.clean_screenshot, "clean.png");
        let annotated_image_rel = resolve_img(&flag.annotated_screenshot, "annotated.png");
        let ppsspp_image_rel = resolve_img(
            flag.ppsspp_screenshot.as_deref().unwrap_or("ppsspp.png"),
            "ppsspp.png",
        );
        let compare_image_rel = resolve_img(
            flag.compare_screenshot.as_deref().unwrap_or("compare.png"),
            "compare.png",
        );

        out.push(LoadedHumanFlag {
            flag,
            bundle_name,
            clean_image_rel,
            annotated_image_rel,
            ppsspp_image_rel,
            compare_image_rel,
        });
    }
    out
}

/// Filters a slice of [`BugFinding`]s using a [`TriageDecisionSet`].
/// Always suppresses `ApprovedFalsePositive` and `VerifiedFixed`; when `confirmed_only` is `true`,
/// keeps only `ConfirmedFix`.
pub fn filter_findings_by_decisions(
    findings: &[BugFinding],
    decisions: &TriageDecisionSet,
    confirmed_only: bool,
) -> Vec<BugFinding> {
    findings
        .iter()
        .filter(|f| {
            let status = decisions.status_for(&f.bug_key);
            if matches!(
                status,
                ReviewStatus::ApprovedFalsePositive | ReviewStatus::VerifiedFixed
            ) {
                return false;
            }
            if confirmed_only {
                return status == ReviewStatus::ConfirmedFix;
            }
            true
        })
        .cloned()
        .collect()
}

/// Filters an [`AuditBatchReport`] using a [`TriageDecisionSet`] and recomputes summary counters.
pub fn filter_report_by_decisions(
    report: &AuditBatchReport,
    decisions: &TriageDecisionSet,
    confirmed_only: bool,
) -> AuditBatchReport {
    let mut games = Vec::with_capacity(report.games.len());
    let mut total_findings = 0usize;
    let mut high_confidence_findings = 0usize;
    let mut error_findings = 0usize;
    let mut warning_findings = 0usize;

    for game in &report.games {
        let filtered_findings =
            filter_findings_by_decisions(&game.findings, decisions, confirmed_only);
        for f in &filtered_findings {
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
        let mut cloned_game = game.clone();
        cloned_game.findings = filtered_findings;
        games.push(cloned_game);
    }

    AuditBatchReport {
        generated_at_unix_secs: report.generated_at_unix_secs,
        config: report.config.clone(),
        games,
        skipped_archives: report.skipped_archives.clone(),
        load_errors: report.load_errors.clone(),
        total_findings,
        high_confidence_findings,
        error_findings,
        warning_findings,
    }
}

/// Inputs required to render the unified offline HTML review dashboard and `fix-queue.md`.
pub struct ReviewDashboardInput<'a> {
    pub audit_report: Option<&'a AuditBatchReport>,
    pub pixel_qa_findings: &'a [BugFinding],
    pub human_flags: &'a [LoadedHumanFlag],
    pub diff_report: Option<&'a FrameDiffBatchReport>,
    pub decisions: &'a TriageDecisionSet,
    pub title: &'a str,
    /// Relative URL prefix prepended to audit screenshot paths (e.g. `""` or `"../audit/"`).
    pub audit_image_prefix: &'a str,
    /// Relative URL prefix prepended to visual diff image paths (e.g. `""` or `"../diff/"`).
    pub diff_image_prefix: &'a str,
}

impl<'a> ReviewDashboardInput<'a> {
    pub fn new(title: &'a str, decisions: &'a TriageDecisionSet) -> Self {
        Self {
            audit_report: None,
            pixel_qa_findings: &[],
            human_flags: &[],
            diff_report: None,
            decisions,
            title,
            audit_image_prefix: "",
            diff_image_prefix: "",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct ReviewImages {
    #[serde(skip_serializing_if = "Option::is_none")]
    clean: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    annotated: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    diff: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    side_by_side: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct UnifiedReviewItem {
    bug_key: String,
    source: &'static str,
    source_label: &'static str,
    disc_id: String,
    severity: &'static str,
    severity_rank: u8,
    category: String,
    code: String,
    title: String,
    summary: String,
    script_stem: String,
    pc: Option<usize>,
    occurrences: usize,
    repro_command: String,
    is_visual_diff: bool,
    diff_status: Option<String>,
    diff_metrics: Option<String>,
    is_verify_fix: bool,
    verify_status: Option<String>,
    verify_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reference_emulator: Option<String>,
    images: ReviewImages,
    initial_status: &'static str,
    initial_note: String,
    updated_at_unix_secs: u64,
}

fn is_pixel_qa_code(code: &str) -> bool {
    code.starts_with("pixel_") || code.starts_with("ui_hit_") || code.starts_with("ui_quad_")
}

fn sanitize_relative_image_path(prefix: &str, raw: Option<&str>) -> Option<String> {
    let raw = raw?.trim();
    if raw.is_empty() {
        return None;
    }
    let combined = if prefix.is_empty() {
        raw.to_string()
    } else if prefix.ends_with('/') {
        format!("{prefix}{raw}")
    } else {
        format!("{prefix}/{raw}")
    };
    let normalized = combined.replace('\\', "/");
    let lower = normalized.to_ascii_lowercase();
    if lower.starts_with("http://")
        || lower.starts_with("https://")
        || lower.starts_with("data:")
        || lower.starts_with("javascript:")
        || lower.starts_with("file:")
        || normalized.starts_with('/')
        || normalized.chars().any(char::is_control)
    {
        return None;
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return None;
    }
    Some(normalized)
}

fn sanitize_rel_standalone(raw: Option<&str>) -> Option<String> {
    sanitize_relative_image_path("", raw)
}

fn severity_to_wire(sev: AuditSeverity) -> (&'static str, u8) {
    match sev {
        AuditSeverity::Error => ("error", 2),
        AuditSeverity::Warn => ("warn", 1),
        AuditSeverity::Info => ("info", 0),
    }
}

fn human_severity_to_wire(sev: HumanFlagSeverity) -> (&'static str, u8) {
    match sev {
        HumanFlagSeverity::High => ("error", 2),
        HumanFlagSeverity::Medium => ("warn", 1),
        HumanFlagSeverity::Low => ("info", 0),
    }
}

fn item_from_finding(
    f: &BugFinding,
    force_pixel_qa: bool,
    audit_image_prefix: &str,
    decisions: &TriageDecisionSet,
) -> UnifiedReviewItem {
    let is_pqa = force_pixel_qa || is_pixel_qa_code(&f.code);
    let (source, source_label) = if is_pqa {
        ("pixel_qa", "Pixel QA")
    } else {
        ("audit", "Audit")
    };
    let (severity, severity_rank) = severity_to_wire(f.severity);
    let first = f.samples.first();
    let img = sanitize_relative_image_path(audit_image_prefix, f.screenshot_path.as_deref());
    let status = decisions.status_for(&f.bug_key);
    UnifiedReviewItem {
        bug_key: f.bug_key.clone(),
        source,
        source_label,
        disc_id: sanitize_for_issue(&f.disc_id),
        severity,
        severity_rank,
        category: format!("{:?}", f.category).to_ascii_lowercase(),
        code: sanitize_for_issue(&f.code),
        title: sanitize_for_issue(&f.title),
        summary: sanitize_for_issue(&f.summary),
        script_stem: first
            .map(|l| sanitize_for_issue(&l.script_stem))
            .unwrap_or_default(),
        pc: first.map(|l| l.pc),
        occurrences: f.occurrences,
        repro_command: sanitize_for_issue(&f.repro_command),
        is_visual_diff: false,
        diff_status: None,
        diff_metrics: None,
        is_verify_fix: false,
        verify_status: None,
        verify_reason: None,
        reference_emulator: None,
        images: ReviewImages {
            clean: img,
            annotated: None,
            diff: None,
            baseline: None,
            side_by_side: None,
        },
        initial_status: status.as_str(),
        initial_note: sanitize_for_issue(decisions.note_for(&f.bug_key)),
        updated_at_unix_secs: decisions.updated_at_for(&f.bug_key),
    }
}

fn item_from_verify_fix(
    rec: &FixVerificationRecord,
    image_prefix: &str,
    decisions: &TriageDecisionSet,
) -> UnifiedReviewItem {
    let (severity, severity_rank) = match rec.status {
        FixVerificationStatus::StillFailing => ("error", 2),
        FixVerificationStatus::ChangedNeedsHumanSignOff => ("warn", 1),
        FixVerificationStatus::Fixed => ("info", 0),
    };
    let diff_metrics = rec.diff_metrics.as_ref().map(|m| {
        format!(
            "changed {:.3}% ({}/{} px) · RMSE {:.2} · maxΔ {} · dims {}",
            m.changed_ratio * 100.0,
            m.changed_pixels,
            m.total_pixels,
            m.rmse,
            m.max_channel_delta,
            if m.dimensions_match {
                "match"
            } else {
                "MISMATCH"
            }
        )
    });
    let clean_reason = sanitize_for_issue(&rec.reason);
    let mut summary_parts = vec![format!(
        "Verification: {} ({})",
        rec.status.label(),
        clean_reason
    )];
    if !rec.remaining_codes.is_empty() {
        summary_parts.push(format!(
            "Remaining: {}",
            rec.remaining_codes
                .iter()
                .map(|c| sanitize_for_issue(c))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !rec.new_codes.is_empty() {
        summary_parts.push(format!(
            "New: {}",
            rec.new_codes
                .iter()
                .map(|c| sanitize_for_issue(c))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let clean_title = sanitize_for_issue(&rec.title);
    let title = if clean_title.is_empty() {
        format!(
            "[Verify][{}] {} @ {}#{}",
            sanitize_for_issue(&rec.disc_id),
            rec.status.label(),
            sanitize_for_issue(&rec.script_stem),
            rec.target_pc
        )
    } else {
        clean_title
    };
    let before = sanitize_relative_image_path(image_prefix, rec.before_image.as_deref());
    let after = sanitize_relative_image_path(image_prefix, rec.after_image.as_deref());
    let diff = sanitize_relative_image_path(image_prefix, rec.diff_image.as_deref());
    let strip = sanitize_relative_image_path(image_prefix, rec.strip_image.as_deref());
    let status = decisions.status_for(&rec.bug_key);
    let decision_note = decisions.note_for(&rec.bug_key);
    let initial_note = if !decision_note.is_empty() {
        sanitize_for_issue(decision_note)
    } else {
        sanitize_for_issue(&rec.note)
    };
    UnifiedReviewItem {
        bug_key: sanitize_for_issue(&rec.bug_key),
        source: "verify_fix",
        source_label: "Verify Fix",
        disc_id: sanitize_for_issue(&rec.disc_id),
        severity,
        severity_rank,
        category: "verify_fix".to_string(),
        code: format!("verify_{}", rec.status.as_str()),
        title,
        summary: summary_parts.join(" · "),
        script_stem: sanitize_for_issue(&rec.script_stem),
        pc: Some(rec.reached_pc),
        occurrences: 1,
        repro_command: sanitize_for_issue(&rec.repro_command),
        is_visual_diff: false,
        diff_status: None,
        diff_metrics,
        is_verify_fix: true,
        verify_status: Some(rec.status.as_str().to_string()),
        verify_reason: Some(clean_reason),
        reference_emulator: None,
        images: ReviewImages {
            clean: after,
            annotated: strip.clone(),
            diff,
            baseline: before,
            side_by_side: strip,
        },
        initial_status: status.as_str(),
        initial_note,
        updated_at_unix_secs: decisions.updated_at_for(&rec.bug_key),
    }
}

fn collect_unified_items(input: &ReviewDashboardInput<'_>) -> Vec<UnifiedReviewItem> {
    collect_unified_items_with_verify_fix(input, None, "")
}

fn collect_unified_items_with_verify_fix(
    input: &ReviewDashboardInput<'_>,
    verify_fix_report: Option<&VerifyFixBatchReport>,
    verify_fix_image_prefix: &str,
) -> Vec<UnifiedReviewItem> {
    let mut items = Vec::new();
    let mut seen_keys = BTreeSet::new();

    if let Some(vf_report) = verify_fix_report {
        for rec in &vf_report.records {
            let clean_key = sanitize_for_issue(&rec.bug_key);
            if seen_keys.insert(clean_key) {
                items.push(item_from_verify_fix(
                    rec,
                    verify_fix_image_prefix,
                    input.decisions,
                ));
            }
        }
    }

    if let Some(report) = input.audit_report {
        for f in report.all_findings() {
            if seen_keys.insert(f.bug_key.clone()) {
                items.push(item_from_finding(
                    f,
                    false,
                    input.audit_image_prefix,
                    input.decisions,
                ));
            }
        }
    }

    for f in input.pixel_qa_findings {
        if seen_keys.insert(f.bug_key.clone()) {
            items.push(item_from_finding(
                f,
                true,
                input.audit_image_prefix,
                input.decisions,
            ));
        }
    }

    if let Some(diff_report) = input.diff_report {
        for entry in &diff_report.entries {
            if !seen_keys.insert(entry.bug_key.clone()) {
                continue;
            }
            let (severity, severity_rank) = if entry.regressed {
                ("error", 2)
            } else {
                ("info", 0)
            };
            let diff_metrics = entry.metrics.as_ref().map(|m| {
                format!(
                    "changed {:.3}% ({}/{} px) · RMSE {:.2} · maxΔ {} · dims {}",
                    m.changed_ratio * 100.0,
                    m.changed_pixels,
                    m.total_pixels,
                    m.rmse,
                    m.max_channel_delta,
                    if m.dimensions_match {
                        "match"
                    } else {
                        "MISMATCH"
                    }
                )
            });
            let clean_name = sanitize_for_issue(&entry.frame_name);
            let clean_status = sanitize_for_issue(&entry.status);
            let summary = match &diff_metrics {
                Some(m) => format!(
                    "Frame {clean_name} status={clean_status} (threshold {:.3}%): {m}",
                    entry.threshold * 100.0
                ),
                None => format!(
                    "Frame {clean_name} status={clean_status} (threshold {:.3}%)",
                    entry.threshold * 100.0
                ),
            };
            let cand = sanitize_relative_image_path(
                input.diff_image_prefix,
                entry.candidate_image.as_deref(),
            );
            let base = sanitize_relative_image_path(
                input.diff_image_prefix,
                entry.baseline_image.as_deref(),
            );
            let diff =
                sanitize_relative_image_path(input.diff_image_prefix, entry.diff_image.as_deref());
            let sbs = sanitize_relative_image_path(
                input.diff_image_prefix,
                entry.side_by_side_image.as_deref(),
            );
            let status = input.decisions.status_for(&entry.bug_key);
            items.push(UnifiedReviewItem {
                bug_key: entry.bug_key.clone(),
                source: "visual_diff",
                source_label: "Visual Diff",
                disc_id: sanitize_for_issue(&entry.disc_id),
                severity,
                severity_rank,
                category: "visual_diff".to_string(),
                code: format!("frame_diff_{clean_status}"),
                title: format!("[Diff][{}] {clean_name} ({clean_status})", sanitize_for_issue(&entry.disc_id)),
                summary,
                script_stem: clean_name.clone(),
                pc: None,
                occurrences: 1,
                repro_command: format!(
                    "cargo run --release -p ogw-cli -- diff-frames <baseline-dir> <candidate-dir> --threshold {}",
                    entry.threshold
                ),
                is_visual_diff: true,
                diff_status: Some(clean_status),
                diff_metrics,
                is_verify_fix: false,
                verify_status: None,
                verify_reason: None,
                reference_emulator: None,
                images: ReviewImages {
                    clean: cand.clone().or_else(|| base.clone()),
                    annotated: sbs.clone(),
                    diff,
                    baseline: base,
                    side_by_side: sbs,
                },
                initial_status: status.as_str(),
                initial_note: sanitize_for_issue(input.decisions.note_for(&entry.bug_key)),
                updated_at_unix_secs: input.decisions.updated_at_for(&entry.bug_key),
            });
        }
    }

    for loaded in input.human_flags {
        let flag = &loaded.flag;
        if !seen_keys.insert(flag.bug_key.clone()) {
            continue;
        }
        let (severity, severity_rank) = human_severity_to_wire(flag.severity);
        let decision_status = input.decisions.status_for(&flag.bug_key);
        let status =
            if decision_status == ReviewStatus::Pending && flag.status != ReviewStatus::Pending {
                flag.status
            } else {
                decision_status
            };
        let decision_ts = input.decisions.updated_at_for(&flag.bug_key);
        let updated_at_unix_secs = if decision_ts > 0 {
            decision_ts
        } else {
            flag.updated_at_unix_secs
        };
        let clean_title = flag
            .title
            .as_deref()
            .map(sanitize_for_issue)
            .unwrap_or_default();
        let title = if clean_title.is_empty() {
            format!(
                "[Flag][{}] {} @ {}#{}",
                sanitize_for_issue(&flag.disc_id),
                flag.category.label(),
                sanitize_for_issue(&flag.script_stem),
                flag.pc
            )
        } else {
            clean_title
        };
        let clean_note = sanitize_for_issue(&flag.note);
        let initial_note = if !input.decisions.note_for(&flag.bug_key).is_empty() {
            sanitize_for_issue(input.decisions.note_for(&flag.bug_key))
        } else {
            clean_note.clone()
        };
        let summary = if clean_note.is_empty() {
            format!(
                "Human flag ({}) at {} PC {} (layers={}, portraits={}, 3d={})",
                flag.category.label(),
                sanitize_for_issue(&flag.script_stem),
                flag.pc,
                flag.visible_layers,
                flag.visible_portraits,
                flag.visible_3d_actors
            )
        } else {
            clean_note
        };
        let reference_emulator = flag
            .effective_reference_emulator()
            .and_then(crate::normalize_reference_emulator_label)
            .or_else(|| {
                loaded
                    .ppsspp_image_rel
                    .as_ref()
                    .map(|_| "PPSSPP".to_string())
            });
        items.push(UnifiedReviewItem {
            bug_key: flag.bug_key.clone(),
            source: "human_flag",
            source_label: "Human Flag",
            disc_id: sanitize_for_issue(&flag.disc_id),
            severity,
            severity_rank,
            category: flag.category.slug().to_string(),
            code: format!("human_{}", flag.category.slug()),
            title,
            summary,
            script_stem: sanitize_for_issue(&flag.script_stem),
            pc: Some(flag.pc),
            occurrences: 1,
            repro_command: sanitize_for_issue(&flag.repro_command),
            is_visual_diff: false,
            diff_status: None,
            diff_metrics: None,
            is_verify_fix: false,
            verify_status: None,
            verify_reason: None,
            reference_emulator,
            images: ReviewImages {
                clean: sanitize_rel_standalone(loaded.clean_image_rel.as_deref()),
                annotated: sanitize_rel_standalone(loaded.annotated_image_rel.as_deref()),
                diff: None,
                baseline: sanitize_rel_standalone(loaded.ppsspp_image_rel.as_deref()),
                side_by_side: sanitize_rel_standalone(loaded.compare_image_rel.as_deref()),
            },
            initial_status: status.as_str(),
            initial_note,
            updated_at_unix_secs,
        });
    }

    items.sort_by(|a, b| {
        b.severity_rank
            .cmp(&a.severity_rank)
            .then_with(|| a.disc_id.cmp(&b.disc_id))
            .then_with(|| a.bug_key.cmp(&b.bug_key))
    });
    items
}

fn escape_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Encodes JSON safely for embedding inside an HTML `<script>` element, preventing
/// `</script>` breakout, HTML comment injection, and JS line-separator syntax errors.
fn encode_json_for_script_tag<T: Serialize>(value: &T) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_string());
    let mut out = String::with_capacity(raw.len() + 32);
    for ch in raw.chars() {
        match ch {
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            _ => out.push(ch),
        }
    }
    out
}

/// Formats a clean-room prioritized `fix-queue.md` Markdown checklist from confirmed fixes.
pub fn format_fix_queue_markdown(input: &ReviewDashboardInput<'_>) -> String {
    let items = collect_unified_items(input);
    let mut confirmed = Vec::new();
    let mut pending_count = 0usize;
    let mut fp_count = 0usize;
    let mut deferred_count = 0usize;
    let mut verified_fixed_count = 0usize;

    for item in &items {
        match input.decisions.status_for(&item.bug_key) {
            ReviewStatus::ConfirmedFix => confirmed.push(item),
            ReviewStatus::Pending => pending_count += 1,
            ReviewStatus::ApprovedFalsePositive => fp_count += 1,
            ReviewStatus::Deferred => deferred_count += 1,
            ReviewStatus::VerifiedFixed => verified_fixed_count += 1,
        }
    }

    confirmed.sort_by(|a, b| {
        b.severity_rank
            .cmp(&a.severity_rank)
            .then_with(|| a.disc_id.cmp(&b.disc_id))
            .then_with(|| a.bug_key.cmp(&b.bug_key))
    });

    let mut out = String::new();
    let clean_title = sanitize_for_issue(input.title);
    let _ = writeln!(out, "# {clean_title} — Prioritized Fix Queue");
    let _ = writeln!(out);
    let _ = writeln!(
        out,
        "- **Confirmed Fixes:** {} | **Signed Off Fixed:** {} | **Pending:** {} | **Approved FP:** {} | **Deferred:** {} | **Total Items:** {}",
        confirmed.len(),
        verified_fixed_count,
        pending_count,
        fp_count,
        deferred_count,
        items.len()
    );
    let _ = writeln!(out);

    if confirmed.is_empty() {
        let _ = writeln!(
            out,
            "No items are currently marked `confirmed_fix`. Triage items in `review.html` and export `triage-decisions.json` to populate this queue."
        );
        return out;
    }

    for item in confirmed {
        let ref_suffix = item
            .reference_emulator
            .as_deref()
            .map(|emu| format!(" · Ref: {}", sanitize_for_issue(emu)))
            .unwrap_or_default();
        let _ = writeln!(
            out,
            "- [ ] **[{} / {}]** `{}` `{}` (`{}` / `{}`){ref_suffix} — {}",
            item.severity.to_ascii_uppercase(),
            item.source_label,
            item.disc_id,
            item.bug_key,
            item.category,
            item.code,
            sanitize_for_issue(&item.title)
        );
        let note = sanitize_for_issue(input.decisions.note_for(&item.bug_key));
        if !note.is_empty() {
            let _ = writeln!(out, "  - Note: {note}");
        }
        if !item.repro_command.is_empty() {
            let _ = writeln!(
                out,
                "  - Repro: `{}`",
                sanitize_for_issue(&item.repro_command)
            );
        }
    }

    out
}

#[derive(Serialize)]
struct DashboardPayload<'a> {
    title: String,
    items: Vec<UnifiedReviewItem>,
    initial_decisions: &'a TriageDecisionSet,
}

fn render_dashboard_from_items(
    title: &str,
    items: Vec<UnifiedReviewItem>,
    initial_decisions: &TriageDecisionSet,
) -> String {
    let clean_title = sanitize_for_issue(title);
    let escaped_title = escape_html(&clean_title);
    let payload = DashboardPayload {
        title: clean_title,
        items,
        initial_decisions,
    };
    let json_payload = encode_json_for_script_tag(&payload);

    let mut html = String::with_capacity(28 * 1024 + json_payload.len());
    html.push_str(DASHBOARD_HEAD_PREFIX);
    html.push_str(&escaped_title);
    html.push_str(DASHBOARD_HEAD_MID);
    html.push_str(&escaped_title);
    html.push_str(DASHBOARD_BODY_BEFORE_JSON);
    html.push_str(&json_payload);
    html.push_str(DASHBOARD_AFTER_JSON);
    html
}

/// Renders a 100% offline, self-contained single-file HTML human review dashboard.
/// Contains zero external URLs or CDN references and safely escapes all embedded data.
pub fn render_review_dashboard_html(input: &ReviewDashboardInput<'_>) -> String {
    let items = collect_unified_items(input);
    render_dashboard_from_items(input.title, items, input.decisions)
}

/// Renders the unified offline HTML review dashboard including optional fix-verification records
/// (with interactive Before/After wipe slider and final sign-off controls).
pub fn render_review_dashboard_with_verify_fix_html(
    input: &ReviewDashboardInput<'_>,
    verify_fix_report: Option<&VerifyFixBatchReport>,
    verify_fix_image_prefix: &str,
) -> String {
    let items =
        collect_unified_items_with_verify_fix(input, verify_fix_report, verify_fix_image_prefix);
    render_dashboard_from_items(input.title, items, input.decisions)
}

/// Renders a standalone offline HTML dashboard focused on a [`VerifyFixBatchReport`].
pub fn render_verify_fix_dashboard_html(
    report: &VerifyFixBatchReport,
    decisions: &TriageDecisionSet,
    title: &str,
    image_prefix: &str,
) -> String {
    let input = ReviewDashboardInput::new(title, decisions);
    render_review_dashboard_with_verify_fix_html(&input, Some(report), image_prefix)
}

const DASHBOARD_HEAD_PREFIX: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>"#;

const DASHBOARD_HEAD_MID: &str = r#"</title>
<style>
:root{
  --bg:#0d1117;
  --panel:#161b22;
  --panel-alt:#1c232d;
  --border:#30363d;
  --text:#e6edf3;
  --muted:#8b949e;
  --accent:#58a6ff;
  --err:#f85149;
  --warn:#d29922;
  --info:#58a6ff;
  --ok:#3fb950;
  --defer:#a371f7;
  --fp:#7d8590;
}
*{box-sizing:border-box}
body{
  margin:0;
  background:var(--bg);
  color:var(--text);
  font-family:-apple-system,BlinkMacSystemFont,"Segoe UI",Roboto,Helvetica,Arial,sans-serif;
  line-height:1.45;
}
header{
  position:sticky;
  top:0;
  z-index:20;
  background:rgba(13,17,23,0.96);
  border-bottom:1px solid var(--border);
  padding:14px 20px 10px;
  backdrop-filter:blur(6px);
}
.header-top{
  display:flex;
  flex-wrap:wrap;
  align-items:center;
  justify-content:space-between;
  gap:12px;
}
h1{margin:0;font-size:18px;font-weight:650;letter-spacing:-0.01em}
.actions{display:flex;flex-wrap:wrap;gap:8px}
button,select,input[type="search"],textarea{
  background:var(--panel);
  color:var(--text);
  border:1px solid var(--border);
  border-radius:6px;
  font:inherit;
}
button{
  padding:6px 11px;
  cursor:pointer;
  font-size:12px;
  font-weight:600;
  transition:border-color .12s,background .12s;
}
button:hover{border-color:var(--accent);background:var(--panel-alt)}
button.primary{border-color:#2f81f7;background:#1f6feb;color:#fff}
button.primary:hover{background:#388bfd}
button.btn-fix.active{background:#9e2a2b;border-color:var(--err);color:#fff}
button.btn-verified.active{background:#1f6f3b;border-color:#2ea043;color:#fff}
button.btn-fp.active{background:#238636;border-color:var(--ok);color:#fff}
button.btn-defer.active{background:#6e40c9;border-color:var(--defer);color:#fff}
button.btn-pending.active{background:#30363d;border-color:var(--muted);color:#fff}
button.view-btn.active{background:#1f6feb;border-color:#58a6ff;color:#fff}
.kpis{
  display:grid;
  grid-template-columns:repeat(auto-fit,minmax(120px,1fr));
  gap:8px;
  margin-top:10px;
}
.kpi{
  background:var(--panel);
  border:1px solid var(--border);
  border-radius:8px;
  padding:8px 12px;
}
.kpi-label{font-size:11px;color:var(--muted);text-transform:uppercase;letter-spacing:0.04em}
.kpi-val{font-size:20px;font-weight:700;font-variant-numeric:tabular-nums}
.kpi-val.err{color:var(--err)}
.kpi-val.ok{color:var(--ok)}
.kpi-val.defer{color:var(--defer)}
.kpi-val.warn{color:var(--warn)}
.kpi-val.info{color:var(--info)}
.filters{
  display:flex;
  flex-wrap:wrap;
  align-items:center;
  gap:8px;
  margin-top:10px;
}
.filters input[type="search"]{
  flex:1 1 220px;
  min-width:180px;
  padding:6px 10px;
  font-size:13px;
}
.filters select{padding:6px 8px;font-size:12px}
.check-wrap{
  display:inline-flex;
  align-items:center;
  gap:6px;
  font-size:12px;
  color:var(--muted);
  padding:5px 8px;
  border:1px solid var(--border);
  border-radius:6px;
  background:var(--panel);
  cursor:pointer;
}
.shortcuts{
  margin-top:6px;
  font-size:11px;
  color:var(--muted);
}
kbd{
  display:inline-block;
  padding:1px 5px;
  border:1px solid var(--border);
  border-bottom-width:2px;
  border-radius:4px;
  background:var(--panel);
  color:var(--text);
  font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  font-size:10px;
}
main{padding:16px 20px 60px;max-width:1400px;margin:0 auto}
.list{display:flex;flex-direction:column;gap:14px}
.empty{
  padding:40px;
  text-align:center;
  color:var(--muted);
  background:var(--panel);
  border:1px dashed var(--border);
  border-radius:10px;
}
.card{
  background:var(--panel);
  border:1px solid var(--border);
  border-radius:10px;
  padding:14px;
  display:grid;
  grid-template-columns:minmax(280px,460px) 1fr;
  gap:16px;
  scroll-margin-top:190px;
}
.card.no-img{grid-template-columns:1fr}
.card.active-card{
  border-color:var(--accent);
  box-shadow:0 0 0 1px rgba(88,166,255,0.45);
}
@media (max-width:900px){
  .card{grid-template-columns:1fr}
}
.media{display:flex;flex-direction:column;gap:8px}
.media-bar{display:flex;flex-wrap:wrap;gap:6px}
.img-frame{
  background:#05070a;
  border:1px solid var(--border);
  border-radius:6px;
  min-height:140px;
  display:flex;
  align-items:center;
  justify-content:center;
  overflow:hidden;
  cursor:zoom-in;
}
.img-frame img{display:block;width:100%;height:auto;max-height:320px;object-fit:contain}
.img-missing{font-size:12px;color:var(--muted);padding:24px}
.wipe-wrap{
  --wipe:50%;
  position:relative;
  background:#05070a;
  border:1px solid var(--border);
  border-radius:6px;
  overflow:hidden;
  user-select:none;
  touch-action:none;
  cursor:ew-resize;
  line-height:0;
}
.wipe-after{
  display:block;
  width:100%;
  height:auto;
  max-height:320px;
  object-fit:contain;
  pointer-events:none;
}
.wipe-before-clip{
  position:absolute;
  inset:0;
  clip-path:inset(0 calc(100% - var(--wipe)) 0 0);
  pointer-events:none;
}
.wipe-before-img{
  display:block;
  width:100%;
  height:100%;
  object-fit:contain;
}
.wipe-line{
  position:absolute;
  top:0;
  bottom:0;
  left:var(--wipe);
  width:2px;
  background:#39d0d8;
  box-shadow:0 0 6px rgba(57,208,216,0.85);
  transform:translateX(-1px);
  pointer-events:none;
}
.wipe-handle{
  position:absolute;
  top:50%;
  left:50%;
  width:26px;
  height:26px;
  border-radius:999px;
  background:rgba(13,17,23,0.92);
  border:2px solid #39d0d8;
  color:#e6edf3;
  font-size:11px;
  font-weight:700;
  line-height:22px;
  text-align:center;
  transform:translate(-50%,-50%);
  box-shadow:0 2px 8px rgba(0,0,0,0.55);
}
.wipe-label{
  position:absolute;
  top:8px;
  padding:2px 7px;
  border-radius:999px;
  background:rgba(13,17,23,0.82);
  border:1px solid rgba(255,255,255,0.2);
  color:#fff;
  font-size:10px;
  font-weight:700;
  letter-spacing:0.06em;
  line-height:1.3;
  pointer-events:none;
}
.wipe-label-before{left:8px}
.wipe-label-after{right:8px}
.wipe-range{
  width:100%;
  margin:4px 0 0;
  accent-color:#39d0d8;
  cursor:ew-resize;
}
.details{display:flex;flex-direction:column;gap:9px;min-width:0}
.badges{display:flex;flex-wrap:wrap;gap:6px;align-items:center}
.badge{
  font-size:11px;
  font-weight:600;
  padding:2px 7px;
  border-radius:999px;
  border:1px solid var(--border);
  background:var(--panel-alt);
  color:var(--text);
}
.badge.sev-error{border-color:var(--err);color:var(--err)}
.badge.sev-warn{border-color:var(--warn);color:var(--warn)}
.badge.sev-info{border-color:var(--info);color:var(--info)}
.badge.st-confirmed_fix{border-color:var(--err);background:rgba(248,81,73,0.16);color:#ff9b96}
.badge.st-verified_fixed{border-color:#2ea043;background:rgba(46,160,67,0.22);color:#7ee787}
.badge.st-approved_false_positive{border-color:var(--ok);background:rgba(63,185,80,0.16);color:#7ee787}
.badge.st-deferred{border-color:var(--defer);background:rgba(163,113,247,0.16);color:#d2a8ff}
.badge.st-pending{color:var(--muted)}
.badge.vf-fixed{border-color:var(--ok);background:rgba(63,185,80,0.18);color:#7ee787}
.badge.vf-still_failing{border-color:var(--err);background:rgba(248,81,73,0.18);color:#ff9b96}
.badge.vf-changed_needs_human_sign_off{border-color:var(--warn);background:rgba(210,153,34,0.18);color:#f2cc60}
.badge.ref-emu{border-color:#39d0d8;background:rgba(57,208,216,0.14);color:#79e2e8}
.ref-chips{display:inline-flex;flex-wrap:wrap;align-items:center;gap:4px}
button.chip-btn{padding:4px 9px;border-radius:999px;font-size:11px;font-weight:600;color:var(--muted)}
button.chip-btn.active{background:#1f6feb;border-color:#58a6ff;color:#fff}
.vf-reason{
  font-size:12px;
  color:#e6edf3;
  background:rgba(57,208,216,0.08);
  border:1px solid rgba(57,208,216,0.32);
  border-radius:6px;
  padding:5px 8px;
}
.card-title{margin:0;font-size:15px;font-weight:650;word-break:break-word}
.summary{margin:0;font-size:13px;color:#c9d1d9;word-break:break-word}
.metrics{
  font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  font-size:11.5px;
  color:var(--warn);
  background:rgba(210,153,34,0.08);
  border:1px solid rgba(210,153,34,0.3);
  border-radius:6px;
  padding:5px 8px;
}
.repro{
  font-family:ui-monospace,SFMono-Regular,Menlo,Consolas,monospace;
  font-size:11.5px;
  color:var(--muted);
  background:#0d1117;
  border:1px solid var(--border);
  border-radius:6px;
  padding:6px 8px;
  overflow-x:auto;
  white-space:pre-wrap;
  word-break:break-all;
}
.triage-row{display:flex;flex-wrap:wrap;gap:6px}
textarea.note-box{
  width:100%;
  min-height:54px;
  padding:7px 9px;
  font-size:12.5px;
  resize:vertical;
}
.toast{
  position:fixed;
  bottom:18px;
  right:18px;
  background:#1f6feb;
  color:#fff;
  padding:8px 14px;
  border-radius:8px;
  font-size:12.5px;
  font-weight:600;
  opacity:0;
  pointer-events:none;
  transition:opacity .18s;
  z-index:50;
}
.toast.show{opacity:1}
.lightbox{
  position:fixed;
  inset:0;
  background:rgba(0,0,0,0.92);
  display:none;
  align-items:center;
  justify-content:center;
  padding:24px;
  z-index:60;
  cursor:zoom-out;
}
.lightbox.open{display:flex}
.lightbox img{max-width:96vw;max-height:92vh;object-fit:contain;border:1px solid var(--border);border-radius:6px}
</style>
</head>
<body>
<header>
  <div class="header-top">
    <h1>"#;

const DASHBOARD_BODY_BEFORE_JSON: &str = r#"</h1>
    <div class="actions">
      <button type="button" class="primary" id="btn-export-json">Export triage-decisions.json</button>
      <button type="button" id="btn-copy-queue">Copy fix-queue.md</button>
      <button type="button" id="btn-download-queue">Download fix-queue.md</button>
    </div>
  </div>
  <div class="kpis">
    <div class="kpi"><div class="kpi-label">Total</div><div class="kpi-val" id="kpi-total">0</div></div>
    <div class="kpi"><div class="kpi-label">Pending</div><div class="kpi-val warn" id="kpi-pending">0</div></div>
    <div class="kpi"><div class="kpi-label">Confirmed Fix</div><div class="kpi-val err" id="kpi-fix">0</div></div>
    <div class="kpi"><div class="kpi-label">Signed Off Fixed</div><div class="kpi-val ok" id="kpi-verified">0</div></div>
    <div class="kpi"><div class="kpi-label">Approved FP</div><div class="kpi-val ok" id="kpi-fp">0</div></div>
    <div class="kpi"><div class="kpi-label">Deferred</div><div class="kpi-val defer" id="kpi-defer">0</div></div>
    <div class="kpi"><div class="kpi-label">Visual Diffs</div><div class="kpi-val info" id="kpi-diffs">0</div></div>
  </div>
  <div class="filters">
    <input type="search" id="f-search" placeholder="Search bug key, disc, script, code, message, note...">
    <select id="f-status" aria-label="Filter status">
      <option value="all">Status: All</option>
      <option value="pending">Pending</option>
      <option value="confirmed_fix">Confirmed Fix</option>
      <option value="verified_fixed">Signed Off Fixed</option>
      <option value="approved_false_positive">Approved FP</option>
      <option value="deferred">Deferred</option>
    </select>
    <select id="f-severity" aria-label="Filter severity">
      <option value="all">Severity: All</option>
      <option value="error">Error</option>
      <option value="warn">Warn</option>
      <option value="info">Info</option>
    </select>
    <select id="f-disc" aria-label="Filter disc ID"><option value="all">Disc: All</option></select>
    <select id="f-category" aria-label="Filter category"><option value="all">Category: All</option></select>
    <div class="ref-chips" id="f-ref-chips" role="group" aria-label="Filter reference emulator">
      <button type="button" class="chip-btn active" data-ref="all" aria-pressed="true">All</button>
      <button type="button" class="chip-btn" data-ref="any" aria-pressed="false">Any Ref</button>
      <button type="button" class="chip-btn" data-ref="PPSSPP" aria-pressed="false">PPSSPP</button>
      <button type="button" class="chip-btn" data-ref="RPCS3" aria-pressed="false">RPCS3</button>
      <button type="button" class="chip-btn" data-ref="Vita3K" aria-pressed="false">Vita3K</button>
    </div>
    <label class="check-wrap"><input type="checkbox" id="f-diff-only"> Visual Diff Only</label>
  </div>
  <div class="shortcuts">
    Hotkeys: <kbd>F</kbd> Confirm Fix / Reopen &middot; <kbd>S</kbd> Sign Off Fixed &middot; <kbd>A</kbd> Approved FP &middot; <kbd>D</kbd> Defer &middot; <kbd>J</kbd>/<kbd>K</kbd> Next/Prev &middot; <kbd>Space</kbd> Cycle View &middot; <kbd>Esc</kbd> Close Zoom
  </div>
</header>
<main>
  <div id="list" class="list"></div>
</main>
<div id="lightbox" class="lightbox" role="dialog" aria-label="Zoomed image"><img id="lightbox-img" alt="Zoomed screenshot"></div>
<div id="toast" class="toast"></div>
<script id="ogw-review-data" type="application/json">"#;

const DASHBOARD_AFTER_JSON: &str = r##"</script>
<script>
(function(){
  "use strict";
  const STORAGE_KEY = "ogw_triage_decisions_v1";
  const dataEl = document.getElementById("ogw-review-data");
  const payload = JSON.parse(dataEl.textContent || "{}");
  const items = Array.isArray(payload.items) ? payload.items : [];
  const dashboardTitle = typeof payload.title === "string" ? payload.title : "OpenGuyzware Review";

  const decisions = Object.create(null);
  function ingestDecision(d){
    if (!d || typeof d.bug_key !== "string") return;
    const status = typeof d.status === "string" ? d.status : "pending";
    const note = typeof d.note === "string" ? d.note : "";
    const ts = typeof d.updated_at_unix_secs === "number" ? d.updated_at_unix_secs : 0;
    const cur = decisions[d.bug_key];
    if (!cur || ts > cur.updated_at_unix_secs || (ts === cur.updated_at_unix_secs && cur.status === "pending" && status !== "pending")) {
      decisions[d.bug_key] = { bug_key: d.bug_key, status: status, note: note, updated_at_unix_secs: ts };
    }
  }

  if (payload.initial_decisions && payload.initial_decisions.decisions) {
    Object.values(payload.initial_decisions.decisions).forEach(ingestDecision);
  }
  try {
    const rawSaved = window.localStorage.getItem(STORAGE_KEY);
    if (rawSaved) {
      const parsed = JSON.parse(rawSaved);
      if (parsed && parsed.decisions) {
        Object.values(parsed.decisions).forEach(ingestDecision);
      }
    }
  } catch (_) {}

  items.forEach(function(it){
    if (!decisions[it.bug_key]) {
      decisions[it.bug_key] = {
        bug_key: it.bug_key,
        status: it.initial_status || "pending",
        note: it.initial_note || "",
        updated_at_unix_secs: it.updated_at_unix_secs || 0
      };
    }
  });

  function persistDecisions(){
    const out = buildDecisionSet();
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(out));
    } catch (_) {}
  }

  function buildDecisionSet(){
    const map = {};
    Object.keys(decisions).sort().forEach(function(k){
      const d = decisions[k];
      if (d.status !== "pending" || (d.note && d.note.trim().length > 0)) {
        map[k] = {
          bug_key: d.bug_key,
          status: d.status,
          note: d.note || "",
          updated_at_unix_secs: d.updated_at_unix_secs || Math.floor(Date.now() / 1000)
        };
      }
    });
    return { schema_version: 1, decisions: map };
  }

  function showToast(msg){
    const el = document.getElementById("toast");
    el.textContent = msg;
    el.classList.add("show");
    clearTimeout(showToast._t);
    showToast._t = setTimeout(function(){ el.classList.remove("show"); }, 1800);
  }

  function downloadFile(name, text, mime){
    const blob = new Blob([text], { type: mime });
    const url = URL.createObjectURL(blob);
    const a = document.createElement("a");
    a.href = url;
    a.download = name;
    document.body.appendChild(a);
    a.click();
    document.body.removeChild(a);
    setTimeout(function(){ URL.revokeObjectURL(url); }, 1000);
  }

  function buildFixQueueMarkdown(){
    let pending = 0, fp = 0, deferred = 0, verified = 0;
    const confirmed = [];
    items.forEach(function(it){
      const d = decisions[it.bug_key];
      const st = d ? d.status : "pending";
      if (st === "confirmed_fix") confirmed.push(it);
      else if (st === "verified_fixed") verified++;
      else if (st === "approved_false_positive") fp++;
      else if (st === "deferred") deferred++;
      else pending++;
    });
    confirmed.sort(function(a, b){
      if (b.severity_rank !== a.severity_rank) return b.severity_rank - a.severity_rank;
      if (a.disc_id !== b.disc_id) return a.disc_id.localeCompare(b.disc_id);
      return a.bug_key.localeCompare(b.bug_key);
    });
    const lines = [
      "# " + dashboardTitle + " — Prioritized Fix Queue",
      "",
      "- **Confirmed Fixes:** " + confirmed.length + " | **Signed Off Fixed:** " + verified + " | **Pending:** " + pending + " | **Approved FP:** " + fp + " | **Deferred:** " + deferred + " | **Total Items:** " + items.length,
      ""
    ];
    if (confirmed.length === 0) {
      lines.push("No items are currently marked `confirmed_fix`. Triage items in `review.html` and export `triage-decisions.json` to populate this queue.");
      return lines.join("\n") + "\n";
    }
    confirmed.forEach(function(it){
      const refSuffix = it.reference_emulator ? " · Ref: " + it.reference_emulator : "";
      lines.push("- [ ] **[" + it.severity.toUpperCase() + " / " + it.source_label + "]** `" + it.disc_id + "` `" + it.bug_key + "` (`" + it.category + "` / `" + it.code + "`)" + refSuffix + " — " + it.title);
      const note = decisions[it.bug_key] ? (decisions[it.bug_key].note || "").trim() : "";
      if (note) lines.push("  - Note: " + note.replace(/\s+/g, " "));
      if (it.repro_command) lines.push("  - Repro: `" + it.repro_command + "`");
    });
    return lines.join("\n") + "\n";
  }

  function statusLabel(st){
    if (st === "confirmed_fix") return "Confirmed Fix";
    if (st === "verified_fixed") return "Signed Off Fixed";
    if (st === "approved_false_positive") return "Approved FP";
    if (st === "deferred") return "Deferred";
    return "Pending";
  }

  function verifyStatusLabel(st){
    if (st === "fixed") return "Fixed";
    if (st === "still_failing") return "Still Failing";
    if (st === "changed_needs_human_sign_off") return "Needs Sign-Off";
    return st || "Unknown";
  }

  const activeViews = Object.create(null);
  const wipePositions = Object.create(null);
  function availableViews(it){
    const views = [];
    const im = it.images || {};
    const hasPair = Boolean(im.baseline && im.clean);
    if (it.is_verify_fix) {
      if (hasPair) views.push({ key: "slider", label: "Before / After Slider", before: im.baseline, after: im.clean });
      if (im.side_by_side || im.annotated) views.push({ key: "side_by_side", label: "3-Up Strip", src: im.side_by_side || im.annotated });
      if (im.baseline) views.push({ key: "baseline", label: "Before", src: im.baseline });
      if (im.clean) views.push({ key: "clean", label: "After", src: im.clean });
      if (im.diff) views.push({ key: "diff", label: "Diff", src: im.diff });
      return views;
    }
    if (it.source === "human_flag") {
      const refLabel = it.reference_emulator || "PPSSPP";
      if (hasPair) views.push({ key: "slider", label: "Wipe Slider", before: im.baseline, after: im.clean, beforeLabel: refLabel, afterLabel: "OGW" });
      if (im.clean) views.push({ key: "clean", label: "Clean", src: im.clean });
      if (im.annotated) views.push({ key: "annotated", label: "Annotated", src: im.annotated });
      if (im.baseline) views.push({ key: "baseline", label: refLabel, src: im.baseline });
      if (im.side_by_side) views.push({ key: "side_by_side", label: "Side-by-Side", src: im.side_by_side });
      return views;
    }
    if (hasPair) views.push({ key: "slider", label: "Before / After Slider", before: im.baseline, after: im.clean });
    if (im.clean) views.push({ key: "clean", label: hasPair ? "After" : "Clean", src: im.clean });
    if (im.diff) views.push({ key: "diff", label: "Diff", src: im.diff });
    if (im.annotated) views.push({ key: "annotated", label: hasPair ? "3-Up Strip" : "Annotated", src: im.annotated });
    if (im.baseline) views.push({ key: "baseline", label: hasPair ? "Before" : "Baseline", src: im.baseline });
    if (im.side_by_side && !im.annotated) views.push({ key: "side_by_side", label: "Side-by-Side", src: im.side_by_side });
    return views;
  }

  function currentViewFor(it){
    const views = availableViews(it);
    if (views.length === 0) return null;
    const saved = activeViews[it.bug_key];
    return views.find(function(v){ return v.key === saved; }) || views[0];
  }

  function populateDropdown(id, label, values){
    const sel = document.getElementById(id);
    const prev = sel.value;
    sel.innerHTML = "";
    const allOpt = document.createElement("option");
    allOpt.value = "all";
    allOpt.textContent = label + ": All";
    sel.appendChild(allOpt);
    Array.from(values).sort().forEach(function(val){
      const opt = document.createElement("option");
      opt.value = val;
      opt.textContent = val;
      sel.appendChild(opt);
    });
    if (values.has(prev)) sel.value = prev;
  }

  const discSet = new Set();
  const catSet = new Set();
  items.forEach(function(it){
    if (it.disc_id) discSet.add(it.disc_id);
    if (it.category) catSet.add(it.category);
  });
  populateDropdown("f-disc", "Disc", discSet);
  populateDropdown("f-category", "Category", catSet);

  let visibleItems = [];
  let activeIndex = 0;
  let refFilter = "all";

  function updateKpis(){
    let pending = 0, fix = 0, verified = 0, fp = 0, defer = 0, diffs = 0;
    items.forEach(function(it){
      if (it.is_visual_diff) diffs++;
      const st = decisions[it.bug_key] ? decisions[it.bug_key].status : "pending";
      if (st === "confirmed_fix") fix++;
      else if (st === "verified_fixed") verified++;
      else if (st === "approved_false_positive") fp++;
      else if (st === "deferred") defer++;
      else pending++;
    });
    document.getElementById("kpi-total").textContent = String(items.length);
    document.getElementById("kpi-pending").textContent = String(pending);
    document.getElementById("kpi-fix").textContent = String(fix);
    document.getElementById("kpi-verified").textContent = String(verified);
    document.getElementById("kpi-fp").textContent = String(fp);
    document.getElementById("kpi-defer").textContent = String(defer);
    document.getElementById("kpi-diffs").textContent = String(diffs);
  }

  function filteredItems(){
    const q = document.getElementById("f-search").value.trim().toLowerCase();
    const stFilter = document.getElementById("f-status").value;
    const sevFilter = document.getElementById("f-severity").value;
    const discFilter = document.getElementById("f-disc").value;
    const catFilter = document.getElementById("f-category").value;
    const diffOnly = document.getElementById("f-diff-only").checked;

    return items.filter(function(it){
      const d = decisions[it.bug_key];
      const st = d ? d.status : "pending";
      const note = d ? (d.note || "") : "";
      if (stFilter !== "all" && st !== stFilter) return false;
      if (sevFilter !== "all" && it.severity !== sevFilter) return false;
      if (discFilter !== "all" && it.disc_id !== discFilter) return false;
      if (catFilter !== "all" && it.category !== catFilter) return false;
      if (refFilter === "any" && !it.reference_emulator) return false;
      if (refFilter !== "all" && refFilter !== "any") {
        if ((it.reference_emulator || "").toLowerCase() !== refFilter.toLowerCase()) return false;
      }
      if (diffOnly && !it.is_visual_diff) return false;
      if (q) {
        const hay = [it.bug_key, it.disc_id, it.source_label, it.reference_emulator || "", it.category, it.code, it.title, it.summary, it.script_stem, note].join(" ").toLowerCase();
        if (hay.indexOf(q) === -1) return false;
      }
      return true;
    });
  }

  function el(tag, cls, text){
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function setStatus(bugKey, status){
    const cur = decisions[bugKey] || { bug_key: bugKey, status: "pending", note: "", updated_at_unix_secs: 0 };
    cur.status = status;
    cur.updated_at_unix_secs = Math.floor(Date.now() / 1000);
    decisions[bugKey] = cur;
    persistDecisions();
    updateKpis();
    renderList(false);
    showToast(bugKey + " -> " + statusLabel(status));
  }

  function cycleView(it){
    const views = availableViews(it);
    if (views.length < 2) return;
    const cur = currentViewFor(it);
    const idx = views.findIndex(function(v){ return v.key === cur.key; });
    const next = views[(idx + 1) % views.length];
    activeViews[it.bug_key] = next.key;
    renderList(false);
  }

  function openLightbox(src){
    if (!src) return;
    document.getElementById("lightbox-img").src = src;
    document.getElementById("lightbox").classList.add("open");
  }

  function renderList(scrollActive){
    visibleItems = filteredItems();
    if (activeIndex >= visibleItems.length) activeIndex = Math.max(0, visibleItems.length - 1);
    const list = document.getElementById("list");
    list.innerHTML = "";
    if (visibleItems.length === 0) {
      list.appendChild(el("div", "empty", "No review items match the active filters."));
      return;
    }

    visibleItems.forEach(function(it, idx){
      const d = decisions[it.bug_key];
      const st = d ? d.status : "pending";
      const views = availableViews(it);
      const activeView = currentViewFor(it);

      const card = el("article", "card" + (views.length === 0 ? " no-img" : "") + (idx === activeIndex ? " active-card" : ""));
      card.dataset.index = String(idx);
      card.addEventListener("click", function(){
        if (activeIndex !== idx) {
          activeIndex = idx;
          Array.from(list.children).forEach(function(c, ci){
            c.classList.toggle("active-card", ci === activeIndex);
          });
        }
      });

      if (views.length > 0) {
        const media = el("div", "media");
        const bar = el("div", "media-bar");
        views.forEach(function(v){
          const btn = el("button", "view-btn" + (activeView && activeView.key === v.key ? " active" : ""), v.label);
          btn.type = "button";
          btn.addEventListener("click", function(ev){
            ev.stopPropagation();
            activeViews[it.bug_key] = v.key;
            renderList(false);
          });
          bar.appendChild(btn);
        });
        media.appendChild(bar);
        if (activeView && activeView.key === "slider") {
          const savedPct = typeof wipePositions[it.bug_key] === "number" ? wipePositions[it.bug_key] : 50;
          const wrap = el("div", "wipe-wrap");
          wrap.style.setProperty("--wipe", savedPct + "%");

          const afterImg = document.createElement("img");
          afterImg.className = "wipe-after";
          afterImg.loading = "lazy";
          afterImg.draggable = false;
          afterImg.src = activeView.after;
          afterImg.alt = it.title + " (After)";

          const clip = el("div", "wipe-before-clip");
          const beforeImg = document.createElement("img");
          beforeImg.className = "wipe-before-img";
          beforeImg.loading = "lazy";
          beforeImg.draggable = false;
          beforeImg.src = activeView.before;
          beforeImg.alt = it.title + " (Before)";
          clip.appendChild(beforeImg);

          const line = el("div", "wipe-line");
          line.appendChild(el("div", "wipe-handle", "↔"));

          const lblBefore = el("span", "wipe-label wipe-label-before", activeView.beforeLabel || "BEFORE");
          const lblAfter = el("span", "wipe-label wipe-label-after", activeView.afterLabel || "AFTER");

          const range = document.createElement("input");
          range.type = "range";
          range.className = "wipe-range";
          range.min = "0";
          range.max = "100";
          range.value = String(savedPct);
          range.setAttribute("aria-label", "Before and after wipe position");

          const applyWipe = function(pct){
            const clamped = Math.max(0, Math.min(100, Math.round(pct)));
            wipePositions[it.bug_key] = clamped;
            wrap.style.setProperty("--wipe", clamped + "%");
            range.value = String(clamped);
          };

          const updateFromPointer = function(ev){
            const rect = wrap.getBoundingClientRect();
            if (rect.width > 0) {
              applyWipe(((ev.clientX - rect.left) / rect.width) * 100);
            }
          };

          let dragging = false;
          wrap.addEventListener("pointerdown", function(ev){
            ev.stopPropagation();
            dragging = true;
            if (wrap.setPointerCapture) {
              try { wrap.setPointerCapture(ev.pointerId); } catch (_) {}
            }
            updateFromPointer(ev);
          });
          wrap.addEventListener("pointermove", function(ev){
            if (!dragging) return;
            ev.stopPropagation();
            updateFromPointer(ev);
          });
          wrap.addEventListener("pointerup", function(ev){
            dragging = false;
            ev.stopPropagation();
          });
          wrap.addEventListener("pointercancel", function(){ dragging = false; });
          wrap.addEventListener("click", function(ev){ ev.stopPropagation(); });
          wrap.addEventListener("dblclick", function(ev){
            ev.stopPropagation();
            openLightbox(activeView.after);
          });

          range.addEventListener("input", function(ev){
            ev.stopPropagation();
            applyWipe(Number(range.value));
          });
          range.addEventListener("click", function(ev){ ev.stopPropagation(); });

          const onErr = function(src){
            wrap.innerHTML = "";
            wrap.style.cursor = "default";
            wrap.appendChild(el("div", "img-missing", "Image unavailable: " + src));
          };
          afterImg.addEventListener("error", function(){ onErr(activeView.after); });
          beforeImg.addEventListener("error", function(){ onErr(activeView.before); });

          wrap.appendChild(afterImg);
          wrap.appendChild(clip);
          wrap.appendChild(line);
          wrap.appendChild(lblBefore);
          wrap.appendChild(lblAfter);
          media.appendChild(wrap);
          media.appendChild(range);
        } else {
          const frame = el("div", "img-frame");
          const img = document.createElement("img");
          img.loading = "lazy";
          img.src = activeView.src;
          img.alt = it.title + " (" + activeView.label + ")";
          img.addEventListener("error", function(){
            frame.innerHTML = "";
            frame.appendChild(el("div", "img-missing", "Image unavailable: " + activeView.src));
          });
          frame.addEventListener("click", function(ev){
            ev.stopPropagation();
            openLightbox(activeView.src);
          });
          frame.appendChild(img);
          media.appendChild(frame);
        }
        card.appendChild(media);
      }

      const details = el("div", "details");
      const badges = el("div", "badges");
      badges.appendChild(el("span", "badge sev-" + it.severity, it.severity.toUpperCase()));
      badges.appendChild(el("span", "badge st-" + st, statusLabel(st)));
      if (it.is_verify_fix && it.verify_status) {
        badges.appendChild(el("span", "badge vf-" + it.verify_status, verifyStatusLabel(it.verify_status)));
      }
      badges.appendChild(el("span", "badge", it.source_label));
      if (it.reference_emulator) {
        badges.appendChild(el("span", "badge ref-emu", "Ref: " + it.reference_emulator));
      }
      badges.appendChild(el("span", "badge", it.disc_id));
      badges.appendChild(el("span", "badge", it.category + " / " + it.code));
      if (it.script_stem) {
        const loc = it.pc !== null && it.pc !== undefined ? it.script_stem + " PC " + it.pc : it.script_stem;
        badges.appendChild(el("span", "badge", loc));
      }
      if (it.occurrences > 1) badges.appendChild(el("span", "badge", it.occurrences + "x"));
      badges.appendChild(el("span", "badge", "key:" + it.bug_key));
      details.appendChild(badges);

      details.appendChild(el("h2", "card-title", it.title));
      details.appendChild(el("p", "summary", it.summary));
      if (it.is_verify_fix && it.verify_reason) details.appendChild(el("div", "vf-reason", it.verify_reason));
      if (it.diff_metrics) details.appendChild(el("div", "metrics", it.diff_metrics));

      const triageRow = el("div", "triage-row");
      const triageButtons = it.is_verify_fix ? [
        { key: "verified_fixed", label: "Sign Off Fixed", cls: "btn-verified" },
        { key: "confirmed_fix", label: "Reopen", cls: "btn-fix" },
        { key: "deferred", label: "Defer (D)", cls: "btn-defer" },
        { key: "pending", label: "Reset Pending", cls: "btn-pending" }
      ] : [
        { key: "confirmed_fix", label: "Confirm Fix (F)", cls: "btn-fix" },
        { key: "verified_fixed", label: "Sign Off Fixed (S)", cls: "btn-verified" },
        { key: "approved_false_positive", label: "Approved FP (A)", cls: "btn-fp" },
        { key: "deferred", label: "Defer (D)", cls: "btn-defer" },
        { key: "pending", label: "Reset Pending", cls: "btn-pending" }
      ];
      triageButtons.forEach(function(opt){
        const btn = el("button", opt.cls + (st === opt.key ? " active" : ""), opt.label);
        btn.type = "button";
        btn.addEventListener("click", function(ev){
          ev.stopPropagation();
          setStatus(it.bug_key, opt.key);
        });
        triageRow.appendChild(btn);
      });
      details.appendChild(triageRow);

      const noteBox = document.createElement("textarea");
      noteBox.className = "note-box";
      noteBox.placeholder = "Reviewer note (saved automatically in browser storage; included in export & fix-queue.md)";
      noteBox.value = d ? (d.note || "") : "";
      noteBox.addEventListener("input", function(){
        const cur = decisions[it.bug_key] || { bug_key: it.bug_key, status: "pending", note: "", updated_at_unix_secs: 0 };
        cur.note = noteBox.value;
        cur.updated_at_unix_secs = Math.floor(Date.now() / 1000);
        decisions[it.bug_key] = cur;
        persistDecisions();
      });
      details.appendChild(noteBox);

      if (it.repro_command) details.appendChild(el("div", "repro", it.repro_command));
      card.appendChild(details);
      list.appendChild(card);

      if (scrollActive && idx === activeIndex) {
        card.scrollIntoView({ behavior: "smooth", block: "nearest" });
      }
    });
  }

  document.getElementById("btn-export-json").addEventListener("click", function(){
    const text = JSON.stringify(buildDecisionSet(), null, 2) + "\n";
    downloadFile("triage-decisions.json", text, "application/json");
    showToast("Exported triage-decisions.json");
  });

  document.getElementById("btn-copy-queue").addEventListener("click", function(){
    const md = buildFixQueueMarkdown();
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(md).then(function(){
        showToast("Copied fix-queue.md to clipboard");
      }).catch(function(){
        downloadFile("fix-queue.md", md, "text/markdown");
        showToast("Downloaded fix-queue.md");
      });
    } else {
      downloadFile("fix-queue.md", md, "text/markdown");
      showToast("Downloaded fix-queue.md");
    }
  });

  document.getElementById("btn-download-queue").addEventListener("click", function(){
    downloadFile("fix-queue.md", buildFixQueueMarkdown(), "text/markdown");
    showToast("Downloaded fix-queue.md");
  });

  ["f-search", "f-status", "f-severity", "f-disc", "f-category", "f-diff-only"].forEach(function(id){
    const evName = id === "f-search" ? "input" : "change";
    document.getElementById(id).addEventListener(evName, function(){
      activeIndex = 0;
      renderList(false);
    });
  });

  const refChips = Array.from(document.querySelectorAll("#f-ref-chips button.chip-btn"));
  refChips.forEach(function(btn){
    btn.addEventListener("click", function(){
      refFilter = btn.dataset.ref || "all";
      refChips.forEach(function(other){
        const isActive = other === btn;
        other.classList.toggle("active", isActive);
        other.setAttribute("aria-pressed", isActive ? "true" : "false");
      });
      activeIndex = 0;
      renderList(false);
    });
  });

  const lightbox = document.getElementById("lightbox");
  lightbox.addEventListener("click", function(){ lightbox.classList.remove("open"); });

  document.addEventListener("keydown", function(ev){
    if (ev.key === "Escape" && lightbox.classList.contains("open")) {
      lightbox.classList.remove("open");
      return;
    }
    const target = ev.target;
    const tag = target && target.tagName ? target.tagName.toUpperCase() : "";
    if (tag === "TEXTAREA" || tag === "INPUT" || tag === "SELECT" || (target && target.isContentEditable)) {
      return;
    }
    if (ev.ctrlKey || ev.metaKey || ev.altKey) return;
    if (visibleItems.length === 0) return;

    const active = visibleItems[activeIndex];
    const key = ev.key.toLowerCase();
    if (key === "j") {
      activeIndex = Math.min(visibleItems.length - 1, activeIndex + 1);
      renderList(true);
    } else if (key === "k") {
      activeIndex = Math.max(0, activeIndex - 1);
      renderList(true);
    } else if (key === "f") {
      setStatus(active.bug_key, "confirmed_fix");
    } else if (key === "s") {
      setStatus(active.bug_key, "verified_fixed");
    } else if (key === "a") {
      setStatus(active.bug_key, "approved_false_positive");
    } else if (key === "d") {
      setStatus(active.bug_key, "deferred");
    } else if (ev.code === "Space" || ev.key === " ") {
      ev.preventDefault();
      cycleView(active);
    }
  });

  updateKpis();
  renderList(false);
})();
</script>
</body>
</html>
"##;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::{AuditConfig, FindingLocation, GameAuditReport};
    use crate::{DiagnosticCategory, HumanFlagCategory};

    fn sample_finding(
        bug_key: &str,
        disc_id: &str,
        severity: AuditSeverity,
        code: &str,
        summary: &str,
    ) -> BugFinding {
        BugFinding {
            bug_key: bug_key.to_string(),
            disc_id: disc_id.to_string(),
            game_title: None,
            generation: "Gen2_0b".to_string(),
            severity,
            confidence: FindingConfidence::High,
            category: DiagnosticCategory::Render,
            code: code.to_string(),
            title: format!("[Audit][{disc_id}] {code}"),
            summary: summary.to_string(),
            normalized_signature: code.to_string(),
            occurrences: 2,
            affected_scripts: vec!["SCR_01".to_string()],
            samples: vec![FindingLocation {
                script_id: 1,
                script_stem: "SCR_01".to_string(),
                pc: 42,
                choice_path: Vec::new(),
            }],
            sample_messages: vec![summary.to_string()],
            sample_trace: Vec::new(),
            screenshot_path: Some(format!("screenshots/{disc_id}_{bug_key}.png")),
            screenshot_url: None,
            repro_command:
                "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script SCR_01"
                    .to_string(),
        }
    }

    fn sample_batch(findings: Vec<BugFinding>) -> AuditBatchReport {
        AuditBatchReport::from_games(
            AuditConfig::default(),
            vec![GameAuditReport {
                disc_id: "ULJS-00293".to_string(),
                game_title: Some("Sample Title".to_string()),
                series_id: "SAMPLE".to_string(),
                generation: "Gen2_0b".to_string(),
                source_label: "sample.iso".to_string(),
                scripts_total: 10,
                scripts_crawled: 5,
                branches_explored: 5,
                total_yields: 50,
                audio_bgm_verified: 1,
                audio_se_verified: 1,
                audio_voice_verified: 1,
                save_roundtrip_checked: true,
                save_roundtrip_ok: true,
                flowchart_nodes: 10,
                flowchart_edges: 9,
                gallery_cg_groups: 5,
                gallery_bgm_tracks: 3,
                gallery_movies: 1,
                raw_events_seen: 12,
                findings,
                duration_ms: 100,
            }],
            Vec::new(),
            Vec::new(),
        )
    }

    #[test]
    fn triage_decision_set_roundtrip_and_merge_precedence() {
        let tmp = std::env::temp_dir().join(format!(
            "ogw_triage_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = tmp.join("triage-decisions.json");

        let mut set = TriageDecisionSet::default();
        set.upsert(TriageDecision {
            bug_key: "aaaa1111bbbb2222".to_string(),
            status: ReviewStatus::ConfirmedFix,
            note: "Path /Users/alice/secret/game.iso needs crop".to_string(),
            updated_at_unix_secs: 100,
        });
        set.upsert(TriageDecision {
            bug_key: "cccc3333dddd4444".to_string(),
            status: ReviewStatus::Pending,
            note: String::new(),
            updated_at_unix_secs: 200,
        });
        set.save_to_path(&path).unwrap();

        let loaded = TriageDecisionSet::load_from_path(&path).unwrap();
        assert_eq!(loaded.schema_version, 1);
        assert_eq!(
            loaded.status_for("aaaa1111bbbb2222"),
            ReviewStatus::ConfirmedFix
        );
        assert!(!loaded.note_for("aaaa1111bbbb2222").contains("/Users/alice"));

        let mut merged = loaded.clone();
        let mut incoming = TriageDecisionSet::default();
        // Older timestamp loses.
        incoming.upsert(TriageDecision {
            bug_key: "aaaa1111bbbb2222".to_string(),
            status: ReviewStatus::Deferred,
            note: "older".to_string(),
            updated_at_unix_secs: 50,
        });
        // Equal timestamp non-Pending replaces Pending.
        incoming.upsert(TriageDecision {
            bug_key: "cccc3333dddd4444".to_string(),
            status: ReviewStatus::ApprovedFalsePositive,
            note: "intentional fade".to_string(),
            updated_at_unix_secs: 200,
        });
        merged.merge(&incoming);

        assert_eq!(
            merged.status_for("aaaa1111bbbb2222"),
            ReviewStatus::ConfirmedFix
        );
        assert_eq!(
            merged.status_for("cccc3333dddd4444"),
            ReviewStatus::ApprovedFalsePositive
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn filter_report_suppresses_fp_and_supports_confirmed_only() {
        let report = sample_batch(vec![
            sample_finding(
                "k1",
                "ULJS-00293",
                AuditSeverity::Error,
                "missing_asset",
                "err",
            ),
            sample_finding(
                "k2",
                "ULJS-00293",
                AuditSeverity::Warn,
                "blank_dialogue",
                "warn",
            ),
            sample_finding(
                "k3",
                "ULJS-00293",
                AuditSeverity::Warn,
                "offscreen_portrait",
                "warn",
            ),
        ]);
        let mut decisions = TriageDecisionSet::default();
        decisions.upsert(TriageDecision {
            bug_key: "k1".to_string(),
            status: ReviewStatus::ConfirmedFix,
            note: String::new(),
            updated_at_unix_secs: 10,
        });
        decisions.upsert(TriageDecision {
            bug_key: "k2".to_string(),
            status: ReviewStatus::ApprovedFalsePositive,
            note: String::new(),
            updated_at_unix_secs: 10,
        });

        let filtered = filter_report_by_decisions(&report, &decisions, false);
        assert_eq!(filtered.total_findings, 2);
        assert_eq!(filtered.error_findings, 1);
        assert_eq!(filtered.warning_findings, 1);
        assert_eq!(filtered.high_confidence_findings, 2);

        let confirmed = filter_report_by_decisions(&report, &decisions, true);
        assert_eq!(confirmed.total_findings, 1);
        assert_eq!(confirmed.games[0].findings[0].bug_key, "k1");
        assert_eq!(confirmed.error_findings, 1);
        assert_eq!(confirmed.warning_findings, 0);
    }

    #[test]
    fn html_dashboard_escapes_xss_is_offline_and_unifies_all_sources() {
        let xss_payload = "</script><script>alert(1)</script> /Users/bob/rom.iso";
        let audit = sample_batch(vec![sample_finding(
            "audit001",
            "ULJS-00293",
            AuditSeverity::Error,
            "pixel_solid_black_frame",
            xss_payload,
        )]);
        let human_flags = vec![LoadedHumanFlag {
            flag: HumanBugFlag {
                bug_key: "human001".to_string(),
                created_at_unix_secs: 123,
                disc_id: "BLJS-10238".to_string(),
                generation: "Gen3_0".to_string(),
                overlay_mode: "InGame".to_string(),
                script_id: 2,
                script_stem: "S02".to_string(),
                pc: 9,
                category: HumanFlagCategory::PortraitAlignment,
                severity: HumanFlagSeverity::High,
                note: "Clipped edge C:\\Users\\bob\\game".to_string(),
                visible_layers: 1,
                visible_portraits: 1,
                visible_3d_actors: 0,
                qa_flag_codes: vec!["ui_quad_oob".to_string()],
                vm_trace_tail: Vec::new(),
                repro_command: "cargo run --release -p ogw-cli -- diagnose <path-to-iso>"
                    .to_string(),
                clean_screenshot: "clean.png".to_string(),
                annotated_screenshot: "annotated.png".to_string(),
                title: None,
                status: ReviewStatus::Pending,
                updated_at_unix_secs: 123,
                ppsspp_screenshot: None,
                reference_emulator: None,
                compare_screenshot: None,
                github_issue_url: None,
            },
            bundle_name: "BLJS-10238_S02_pc9_123".to_string(),
            clean_image_rel: Some("flags/BLJS-10238_S02_pc9_123/clean.png".to_string()),
            annotated_image_rel: Some("flags/BLJS-10238_S02_pc9_123/annotated.png".to_string()),
            ppsspp_image_rel: None,
            compare_image_rel: None,
        }];
        let diff_report = FrameDiffBatchReport {
            generated_at_unix_secs: 123,
            threshold: 0.005,
            channel_tolerance: 4,
            total_frames: 1,
            regressed_frames: 1,
            missing_frames: 0,
            entries: vec![FrameDiffEntry {
                bug_key: compute_frame_diff_bug_key("ULJS-00293_TITLE.png"),
                frame_name: "ULJS-00293_TITLE.png".to_string(),
                disc_id: infer_disc_id_from_filename("ULJS-00293_TITLE.png"),
                status: "regressed".to_string(),
                regressed: true,
                threshold: 0.005,
                metrics: None,
                baseline_image: Some("frames/baseline/ULJS-00293_TITLE.png".to_string()),
                candidate_image: Some("frames/candidate/ULJS-00293_TITLE.png".to_string()),
                diff_image: Some("diffs/ULJS-00293_TITLE_diff.png".to_string()),
                side_by_side_image: Some("diffs/ULJS-00293_TITLE_sbs.png".to_string()),
            }],
        };

        let decisions = TriageDecisionSet::default();
        let input = ReviewDashboardInput {
            audit_report: Some(&audit),
            pixel_qa_findings: &[],
            human_flags: &human_flags,
            diff_report: Some(&diff_report),
            decisions: &decisions,
            title: "QA Dashboard <script>",
            audit_image_prefix: "../audit/",
            diff_image_prefix: "../diff/",
        };

        let html = render_review_dashboard_html(&input);
        assert!(
            !html.contains("http://"),
            "must not contain external http:// links"
        );
        assert!(
            !html.contains("https://"),
            "must not contain external https:// links"
        );
        assert!(
            !html.contains("/Users/bob"),
            "must not leak local Unix paths"
        );
        assert!(
            !html.contains("C:\\Users\\bob"),
            "must not leak local Windows paths"
        );
        assert!(
            !html.contains("<script>alert(1)</script>"),
            "must escape embedded script tags"
        );
        assert!(html.contains("\\u003c/script\\u003e"));
        assert!(html.contains("triage-decisions.json"));
        assert!(html.contains("fix-queue.md"));
        assert!(html.contains("confirmed_fix"));
        assert!(html.contains("approved_false_positive"));
        assert!(html.contains("deferred"));
        assert!(html.contains("audit001"));
        assert!(html.contains("human001"));
        assert!(html.contains("ULJS-00293_TITLE.png"));
        assert!(html.contains("../audit/screenshots/ULJS-00293_audit001.png"));
        assert!(html.contains("../diff/diffs/ULJS-00293_TITLE_diff.png"));
    }

    #[test]
    fn fix_queue_markdown_orders_by_severity_and_filters_confirmed_only() {
        let audit = sample_batch(vec![
            sample_finding(
                "warn_k",
                "ULJS-00293",
                AuditSeverity::Warn,
                "ui_hit_overlap",
                "minor overlap",
            ),
            sample_finding(
                "err_b",
                "ULJS-00358",
                AuditSeverity::Error,
                "missing_asset",
                "err b",
            ),
            sample_finding(
                "err_a",
                "BLJS-10238",
                AuditSeverity::Error,
                "pixel_solid_black_frame",
                "err a",
            ),
            sample_finding(
                "fp_k",
                "ULJS-00293",
                AuditSeverity::Error,
                "blank_dialogue",
                "fp",
            ),
        ]);
        let mut decisions = TriageDecisionSet::default();
        for (k, st, note) in [
            ("warn_k", ReviewStatus::ConfirmedFix, "fix later"),
            ("err_b", ReviewStatus::ConfirmedFix, "check /Users/dev/path"),
            ("err_a", ReviewStatus::ConfirmedFix, "urgent"),
            ("fp_k", ReviewStatus::ApprovedFalsePositive, "ignore"),
        ] {
            decisions.upsert(TriageDecision {
                bug_key: k.to_string(),
                status: st,
                note: note.to_string(),
                updated_at_unix_secs: 100,
            });
        }
        let input = ReviewDashboardInput {
            audit_report: Some(&audit),
            pixel_qa_findings: &[],
            human_flags: &[],
            diff_report: None,
            decisions: &decisions,
            title: "Milestone 20 QA",
            audit_image_prefix: "",
            diff_image_prefix: "",
        };
        let md = format_fix_queue_markdown(&input);
        let pos_a = md.find("err_a").unwrap();
        let pos_b = md.find("err_b").unwrap();
        let pos_w = md.find("warn_k").unwrap();
        assert!(pos_a < pos_b, "errors should sort by disc_id ascending");
        assert!(pos_b < pos_w, "errors should appear before warnings");
        assert!(!md.contains("fp_k"), "approved FP must be excluded");
        assert!(
            !md.contains("/Users/dev/path"),
            "local paths must be sanitized"
        );
        assert!(md.contains("**Confirmed Fixes:** 3"));
        assert!(md.contains("**Approved FP:** 1"));
    }

    #[test]
    fn infer_disc_id_handles_standard_and_unknown_names() {
        assert_eq!(
            infer_disc_id_from_filename("ULJS-00293_TITLE.png"),
            "ULJS-00293"
        );
        assert_eq!(
            infer_disc_id_from_filename("bljs-10238_ui_sns.png"),
            "BLJS-10238"
        );
        assert_eq!(infer_disc_id_from_filename("frame_01.png"), "UNKNOWN");
    }

    #[test]
    fn verify_fix_dashboard_has_wipe_slider_signoff_xss_escaping_and_verified_fixed_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "ogw_vf_review_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path = tmp.join("triage-decisions.json");

        let mut decisions = TriageDecisionSet::default();
        decisions.upsert(TriageDecision {
            bug_key: "vf_signed".to_string(),
            status: ReviewStatus::VerifiedFixed,
            note: "Signed off cleanly".to_string(),
            updated_at_unix_secs: 500,
        });
        decisions.upsert(TriageDecision {
            bug_key: "vf_open".to_string(),
            status: ReviewStatus::ConfirmedFix,
            note: "Still needs work".to_string(),
            updated_at_unix_secs: 500,
        });
        decisions.save_to_path(&path).unwrap();
        let reloaded = TriageDecisionSet::load_from_path(&path).unwrap();
        assert_eq!(
            reloaded.status_for("vf_signed"),
            ReviewStatus::VerifiedFixed
        );
        assert_eq!(ReviewStatus::VerifiedFixed.as_str(), "verified_fixed");
        assert_eq!(ReviewStatus::VerifiedFixed.label(), "Signed Off Fixed");
        let _ = std::fs::remove_dir_all(&tmp);

        let audit = sample_batch(vec![
            sample_finding(
                "vf_signed",
                "ULJS-00293",
                AuditSeverity::Error,
                "pixel_solid_black_frame",
                "older audit",
            ),
            sample_finding(
                "vf_open",
                "ULJS-00293",
                AuditSeverity::Warn,
                "offscreen_portrait",
                "still broken",
            ),
        ]);
        // VerifiedFixed is suppressed just like ApprovedFalsePositive.
        let filtered = filter_report_by_decisions(&audit, &reloaded, false);
        assert_eq!(filtered.total_findings, 1);
        assert_eq!(filtered.games[0].findings[0].bug_key, "vf_open");
        let confirmed = filter_report_by_decisions(&audit, &reloaded, true);
        assert_eq!(confirmed.total_findings, 1);
        assert_eq!(confirmed.games[0].findings[0].bug_key, "vf_open");

        let md = format_fix_queue_markdown(&ReviewDashboardInput {
            audit_report: Some(&audit),
            pixel_qa_findings: &[],
            human_flags: &[],
            diff_report: None,
            decisions: &reloaded,
            title: "Verify Queue",
            audit_image_prefix: "",
            diff_image_prefix: "",
        });
        assert!(md.contains("**Confirmed Fixes:** 1"));
        assert!(md.contains("**Signed Off Fixed:** 1"));
        assert!(!md.contains("vf_signed"));

        let xss_reason = "</script><script>alert('vf')</script> /Users/alice/secret.iso";
        let vf_report = VerifyFixBatchReport::from_records(
            "ULJS-00293",
            vec![
                FixVerificationRecord {
                    bug_key: "vf_signed".to_string(),
                    source: "human_flag".to_string(),
                    disc_id: "ULJS-00293".to_string(),
                    title: "Portrait crop <script>".to_string(),
                    script_stem: "SCR_01".to_string(),
                    target_pc: 42,
                    reached_pc: 42,
                    reached_target: true,
                    choice_path: vec![],
                    status: FixVerificationStatus::ChangedNeedsHumanSignOff,
                    reason: xss_reason.to_string(),
                    expected_codes: vec![],
                    remaining_codes: vec![],
                    new_codes: vec![],
                    diff_metrics: None,
                    before_image: Some("frames/before/vf_signed.png".to_string()),
                    after_image: Some("frames/after/vf_signed.png".to_string()),
                    diff_image: Some("diffs/vf_signed_diff.png".to_string()),
                    strip_image: Some("diffs/vf_signed_strip.png".to_string()),
                    note: "Check edge C:\\Users\\alice\\rom.iso".to_string(),
                    repro_command: "cargo run --release -p ogw-cli -- verify-fix <iso>".to_string(),
                },
                FixVerificationRecord {
                    bug_key: "vf_fail".to_string(),
                    source: "confirmed_fix".to_string(),
                    disc_id: "ULJS-00293".to_string(),
                    title: "Still failing".to_string(),
                    script_stem: "SCR_02".to_string(),
                    target_pc: 10,
                    reached_pc: 10,
                    reached_target: true,
                    choice_path: vec![],
                    status: FixVerificationStatus::StillFailing,
                    reason: "Expected defect code(s) still present".to_string(),
                    expected_codes: vec!["pixel_solid_black_frame".to_string()],
                    remaining_codes: vec!["pixel_solid_black_frame".to_string()],
                    new_codes: vec![],
                    diff_metrics: None,
                    before_image: Some("frames/before/vf_fail.png".to_string()),
                    after_image: Some("frames/after/vf_fail.png".to_string()),
                    diff_image: Some("diffs/vf_fail_diff.png".to_string()),
                    strip_image: Some("diffs/vf_fail_strip.png".to_string()),
                    note: String::new(),
                    repro_command: String::new(),
                },
            ],
        );

        let html =
            render_verify_fix_dashboard_html(&vf_report, &reloaded, "Verify Fix Dashboard", "");
        assert!(html.contains("wipe-wrap"));
        assert!(html.contains("wipe-range"));
        assert!(html.contains("Before / After Slider"));
        assert!(html.contains("Sign Off Fixed"));
        assert!(html.contains("Reopen"));
        assert!(html.contains("verified_fixed"));
        assert!(html.contains("frames/before/vf_signed.png"));
        assert!(html.contains("frames/after/vf_signed.png"));
        assert!(html.contains("diffs/vf_signed_strip.png"));
        assert!(!html.contains("http://") && !html.contains("https://"));
        assert!(!html.contains("<script>alert('vf')</script>"));
        assert!(html.contains("\\u003c/script\\u003e"));
        assert!(!html.contains("/Users/alice"));
        assert!(!html.contains("C:\\Users\\alice"));

        let combined = render_review_dashboard_with_verify_fix_html(
            &ReviewDashboardInput {
                audit_report: Some(&audit),
                pixel_qa_findings: &[],
                human_flags: &[],
                diff_report: None,
                decisions: &reloaded,
                title: "Combined Review",
                audit_image_prefix: "../audit/",
                diff_image_prefix: "",
            },
            Some(&vf_report),
            "../vf/",
        );
        assert!(combined.contains("../vf/frames/before/vf_signed.png"));
        assert!(combined.contains("\"source\":\"verify_fix\""));
        assert!(!combined.contains("http://") && !combined.contains("https://"));
        // Verify deduplication inside embedded `items`: `vf_signed` appears once as `verify_fix`.
        let marker = "<script id=\"ogw-review-data\" type=\"application/json\">";
        let json_start = combined.find(marker).unwrap() + marker.len();
        let json_end = combined[json_start..].find("</script>").unwrap() + json_start;
        let parsed: serde_json::Value =
            serde_json::from_str(&combined[json_start..json_end]).unwrap();
        let items = parsed["items"].as_array().unwrap();
        let vf_matches: Vec<&serde_json::Value> = items
            .iter()
            .filter(|it| it["bug_key"] == "vf_signed")
            .collect();
        assert_eq!(vf_matches.len(), 1);
        assert_eq!(vf_matches[0]["source"], "verify_fix");
    }

    #[test]
    fn review_dashboard_renders_human_flag_ppsspp_compare_custom_title_and_status() {
        let tmp = std::env::temp_dir().join(format!(
            "ogw_human_flag_review_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let flags_dir = tmp.join("human-flags");
        let review_dir = tmp.join("review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let flag = HumanBugFlag {
            bug_key: "hflag_ref_0001".to_string(),
            created_at_unix_secs: 777,
            disc_id: "ULJS-00293".to_string(),
            generation: "Gen2_0b".to_string(),
            overlay_mode: "InGame".to_string(),
            script_id: 3,
            script_stem: "SCR_03".to_string(),
            pc: 17,
            category: HumanFlagCategory::MissingLayerBg,
            severity: HumanFlagSeverity::High,
            note: "Missing sky layer /Users/alice/secret.iso".to_string(),
            visible_layers: 1,
            visible_portraits: 0,
            visible_3d_actors: 0,
            qa_flag_codes: vec!["pixel_solid_black_frame".to_string()],
            vm_trace_tail: vec!["3:17 OP 12".to_string()],
            repro_command: "cargo run --release -p ogw-cli -- diagnose <path-to-iso>".to_string(),
            clean_screenshot: "clean.png".to_string(),
            annotated_screenshot: "annotated.png".to_string(),
            title: Some("Sky layer missing /Users/alice/rom.iso".to_string()),
            status: ReviewStatus::ConfirmedFix,
            updated_at_unix_secs: 888,
            ppsspp_screenshot: None,
            reference_emulator: None,
            compare_screenshot: None,
            github_issue_url: None,
        };
        crate::write_human_flag_bundle_with_reference(
            &flags_dir,
            &flag,
            b"clean",
            b"annotated",
            Some(b"ppsspp"),
            Some(b"compare"),
        )
        .unwrap();

        let loaded = load_human_flags_from_dir(&flags_dir, Some(&review_dir));
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0]
            .ppsspp_image_rel
            .as_deref()
            .is_some_and(|p| p.ends_with("/ppsspp.png")));
        assert!(loaded[0]
            .compare_image_rel
            .as_deref()
            .is_some_and(|p| p.ends_with("/compare.png")));

        let decisions = TriageDecisionSet::default();
        let input = ReviewDashboardInput {
            audit_report: None,
            pixel_qa_findings: &[],
            human_flags: &loaded,
            diff_report: None,
            decisions: &decisions,
            title: "Human Flag Reference Review",
            audit_image_prefix: "",
            diff_image_prefix: "",
        };
        let html = render_review_dashboard_html(&input);
        assert!(!html.contains("/Users/alice"));
        assert!(html.contains("Wipe Slider"));
        assert!(html.contains("PPSSPP"));
        assert!(html.contains("Side-by-Side"));
        assert!(html.contains("beforeLabel"));
        assert!(html.contains("afterLabel"));

        let marker = "<script id=\"ogw-review-data\" type=\"application/json\">";
        let json_start = html.find(marker).unwrap() + marker.len();
        let json_end = html[json_start..].find("</script>").unwrap() + json_start;
        let parsed: serde_json::Value = serde_json::from_str(&html[json_start..json_end]).unwrap();
        let item = &parsed["items"][0];
        assert_eq!(item["source"], "human_flag");
        assert_eq!(item["title"], "Sky layer missing <local-path>");
        assert_eq!(item["initial_status"], "confirmed_fix");
        assert_eq!(item["updated_at_unix_secs"], 888);
        assert!(item["images"]["clean"]
            .as_str()
            .is_some_and(|s| s.ends_with("/clean.png")));
        assert!(item["images"]["annotated"]
            .as_str()
            .is_some_and(|s| s.ends_with("/annotated.png")));
        assert!(item["images"]["baseline"]
            .as_str()
            .is_some_and(|s| s.ends_with("/ppsspp.png")));
        assert!(item["images"]["side_by_side"]
            .as_str()
            .is_some_and(|s| s.ends_with("/compare.png")));
        assert_eq!(item["reference_emulator"], "PPSSPP");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn review_dashboard_renders_reference_emulators_chips_dynamic_labels_and_fix_queue() {
        let tmp = std::env::temp_dir().join(format!(
            "ogw_ref_emu_review_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let flags_dir = tmp.join("human-flags");
        let review_dir = tmp.join("review");
        std::fs::create_dir_all(&review_dir).unwrap();

        let base_flag = |bug_key: &str,
                         disc_id: &str,
                         created_at: u64,
                         emu: Option<&str>,
                         status: ReviewStatus| HumanBugFlag {
            bug_key: bug_key.to_string(),
            created_at_unix_secs: created_at,
            disc_id: disc_id.to_string(),
            generation: "Gen3_0".to_string(),
            overlay_mode: "InGame".to_string(),
            script_id: 1,
            script_stem: "SCR_01".to_string(),
            pc: 10,
            category: HumanFlagCategory::Rig3dShading,
            severity: HumanFlagSeverity::High,
            note: "Reference emulator check".to_string(),
            visible_layers: 1,
            visible_portraits: 0,
            visible_3d_actors: 1,
            qa_flag_codes: Vec::new(),
            vm_trace_tail: Vec::new(),
            repro_command: "cargo run --release -p ogw-cli -- diagnose <path-to-iso>".to_string(),
            clean_screenshot: "clean.png".to_string(),
            annotated_screenshot: "annotated.png".to_string(),
            title: Some(format!("Flag {bug_key}")),
            status,
            updated_at_unix_secs: created_at,
            ppsspp_screenshot: Some("ppsspp.png".to_string()),
            reference_emulator: emu.map(str::to_string),
            compare_screenshot: Some("compare.png".to_string()),
            github_issue_url: None,
        };

        let rpcs3_flag = base_flag(
            "ref_rpcs3_key",
            "BLJS-10238",
            100,
            Some("rpcs3"),
            ReviewStatus::ConfirmedFix,
        );
        let vita3k_flag = base_flag(
            "ref_vita3k_key",
            "PCSG-00100",
            200,
            Some("vita3k"),
            ReviewStatus::ConfirmedFix,
        );
        let legacy_flag = base_flag(
            "ref_legacy_key",
            "ULJS-00293",
            300,
            None,
            ReviewStatus::ConfirmedFix,
        );

        for flag in [&rpcs3_flag, &vita3k_flag, &legacy_flag] {
            crate::write_human_flag_bundle_with_reference(
                &flags_dir,
                flag,
                b"clean",
                b"annotated",
                Some(b"ppsspp"),
                Some(b"compare"),
            )
            .unwrap();
        }

        let loaded = load_human_flags_from_dir(&flags_dir, Some(&review_dir));
        assert_eq!(loaded.len(), 3);

        let mut decisions = TriageDecisionSet::default();
        for key in ["ref_rpcs3_key", "ref_vita3k_key", "ref_legacy_key"] {
            decisions.upsert(TriageDecision {
                bug_key: key.to_string(),
                status: ReviewStatus::ConfirmedFix,
                note: String::new(),
                updated_at_unix_secs: 500,
            });
        }

        let input = ReviewDashboardInput {
            audit_report: None,
            pixel_qa_findings: &[],
            human_flags: &loaded,
            diff_report: None,
            decisions: &decisions,
            title: "Companion Emulator Review",
            audit_image_prefix: "",
            diff_image_prefix: "",
        };

        let html = render_review_dashboard_html(&input);
        assert!(html.contains("data-ref=\"all\""));
        assert!(html.contains("data-ref=\"any\""));
        assert!(html.contains("data-ref=\"PPSSPP\""));
        assert!(html.contains("data-ref=\"RPCS3\""));
        assert!(html.contains("data-ref=\"Vita3K\""));
        assert!(html.contains("const refLabel = it.reference_emulator || \"PPSSPP\";"));
        assert!(html.contains("beforeLabel: refLabel, afterLabel: \"OGW\""));
        assert!(html.contains("label: refLabel, src: im.baseline"));
        assert!(html.contains("Ref: \" + it.reference_emulator"));
        assert!(html.contains("refFilter"));

        let marker = "<script id=\"ogw-review-data\" type=\"application/json\">";
        let json_start = html.find(marker).unwrap() + marker.len();
        let json_end = html[json_start..].find("</script>").unwrap() + json_start;
        let parsed: serde_json::Value = serde_json::from_str(&html[json_start..json_end]).unwrap();
        let items = parsed["items"].as_array().unwrap();
        assert_eq!(items.len(), 3);
        let emu_for = |key: &str| {
            items
                .iter()
                .find(|it| it["bug_key"] == key)
                .and_then(|it| it["reference_emulator"].as_str())
                .map(str::to_string)
        };
        assert_eq!(emu_for("ref_rpcs3_key").as_deref(), Some("RPCS3"));
        assert_eq!(emu_for("ref_vita3k_key").as_deref(), Some("Vita3K"));
        assert_eq!(emu_for("ref_legacy_key").as_deref(), Some("PPSSPP"));

        let md = format_fix_queue_markdown(&input);
        assert!(md.contains("· Ref: RPCS3"));
        assert!(md.contains("· Ref: Vita3K"));
        assert!(md.contains("· Ref: PPSSPP"));

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
