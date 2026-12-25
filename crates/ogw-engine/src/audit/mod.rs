//! Automated bug-finding crawler, anomaly clustering, clean-room triage reports,
//! and deduplicated GitHub issue sync planning.

mod crawler;
mod github;
mod report;
mod review;
mod rules;
#[cfg(test)]
mod tests;
mod verify_fix;

use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::{DiagnosticCategory, DiagnosticSeverity};

pub use crawler::{
    discover_game_sources, finding_supports_screenshot, run_game_audit, run_game_audit_from_path,
    run_game_audit_player, screenshot_filename, DiscoveredGameSources, PlayerScreenshotCapturer,
};
pub use github::{
    plan_issue_sync, ExistingIssue, IssueSyncDecision, IssueSyncOptions, PlannedIssueAction,
};
pub use report::{
    extract_bug_key_from_issue_body, format_batch_markdown, format_finding_issue_body,
    format_finding_issue_body_with_image, sanitize_for_issue,
};
pub use review::{
    compute_frame_diff_bug_key, compute_relative_path, compute_relative_prefix,
    filter_findings_by_decisions, filter_report_by_decisions, format_fix_queue_markdown,
    infer_disc_id_from_filename, load_human_flags_from_dir, render_review_dashboard_html,
    render_review_dashboard_with_verify_fix_html, render_verify_fix_dashboard_html,
    FrameDiffBatchReport, FrameDiffEntry, LoadedHumanFlag, ReviewDashboardInput, ReviewStatus,
    TriageDecision, TriageDecisionSet,
};
pub use rules::{
    classify_confidence, compute_bug_key, is_debug_menu_script, is_dev_test_loop_script,
    normalize_finding_signature,
};
pub use verify_fix::{
    classify_fix_verification_status, load_verification_targets, replay_target_state,
    verify_fix_target, FixVerificationArtifacts, FixVerificationConfig, FixVerificationRecord,
    FixVerificationStatus, FixVerificationTarget, RgbaFrameCapturer, VerifyFixBatchReport,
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
