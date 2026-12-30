//! Targeted deterministic fix verification for human-flagged defects and confirmed audit findings.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{
    analyze_rendered_frame, compose_before_after_strip_rgba, diff_rgba_frames,
    downscale_rgba_bilinear, render_diff_overlay_rgba, FrameDiffMetrics, FrameDiffOptions,
    FrameQaContext,
};
use serde::{Deserialize, Serialize};

use super::report::sanitize_for_issue;
use super::review::{ReviewStatus, TriageDecisionSet};
use super::rules::should_suppress_stub_event;
use super::{AuditBatchReport, BugFinding};
use crate::{HumanBugFlag, PlayerOverlayMode, RuntimeBlock, SceneRuntime, VnPlayerCore};

/// Optional callback invoked to capture a raw RGBA8 frame `(width, height, rgba)` from a player.
pub type RgbaFrameCapturer<'a> =
    &'a mut dyn FnMut(&mut VnPlayerCore) -> Option<(u32, u32, Vec<u8>)>;

/// Outcome classification for a replayed fix-verification target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixVerificationStatus {
    Fixed,
    StillFailing,
    ChangedNeedsHumanSignOff,
}

impl FixVerificationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Fixed => "fixed",
            Self::StillFailing => "still_failing",
            Self::ChangedNeedsHumanSignOff => "changed_needs_human_sign_off",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Fixed => "Fixed",
            Self::StillFailing => "Still Failing",
            Self::ChangedNeedsHumanSignOff => "Changed (Needs Sign-Off)",
        }
    }
}

/// Clean-room specification of a single defect target to replay and verify.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FixVerificationTarget {
    pub bug_key: String,
    /// `"human_flag"` or `"confirmed_fix"`.
    pub source: String,
    pub disc_id: String,
    pub title: String,
    pub script_stem: String,
    pub pc: usize,
    #[serde(default)]
    pub choice_path: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlay_mode: Option<String>,
    #[serde(default)]
    pub expected_codes: Vec<String>,
    /// Relative clean-room path to the baseline image (never an absolute local filesystem path).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_image_path: Option<String>,
    /// Local filesystem path used by callers to load the baseline PNG bytes; never serialized.
    #[serde(skip)]
    pub before_image_file: Option<PathBuf>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub repro_command: String,
}

impl FixVerificationTarget {
    /// Builds a verification target from a live [`HumanBugFlag`] bundle.
    pub fn from_human_flag(flag: &HumanBugFlag, before_image_path: Option<String>) -> Self {
        let mut expected_codes = Vec::new();
        for code in &flag.qa_flag_codes {
            let clean = sanitize_for_issue(code);
            if !clean.is_empty() && !expected_codes.contains(&clean) {
                expected_codes.push(clean);
            }
        }
        let disc_id = sanitize_for_issue(&flag.disc_id);
        let script_stem = sanitize_for_issue(&flag.script_stem);
        let (rel_img, local_img) = split_before_image_hint(before_image_path);
        Self {
            bug_key: sanitize_for_issue(&flag.bug_key),
            source: "human_flag".to_string(),
            title: format!(
                "[Flag][{disc_id}] {} @ {script_stem}#{}",
                flag.category.label(),
                flag.pc
            ),
            disc_id,
            script_stem,
            pc: flag.pc,
            choice_path: Vec::new(),
            overlay_mode: Some(sanitize_for_issue(&flag.overlay_mode)),
            expected_codes,
            before_image_path: rel_img,
            before_image_file: local_img,
            note: sanitize_for_issue(&flag.note),
            repro_command: sanitize_for_issue(&flag.repro_command),
        }
    }

    /// Builds a verification target from an audit [`BugFinding`] marked `ConfirmedFix`.
    pub fn from_confirmed_finding(
        finding: &BugFinding,
        note: &str,
        before_image_path: Option<String>,
    ) -> Self {
        let sample = finding.samples.first();
        let script_stem = sample
            .map(|loc| sanitize_for_issue(&loc.script_stem))
            .unwrap_or_default();
        let pc = sample.map(|loc| loc.pc).unwrap_or(0);
        let choice_path = sample
            .map(|loc| loc.choice_path.clone())
            .unwrap_or_default();
        let code = sanitize_for_issue(&finding.code);
        let expected_codes = if code.is_empty() {
            Vec::new()
        } else {
            vec![code]
        };
        let (rel_img, local_img) = split_before_image_hint(before_image_path);
        Self {
            bug_key: sanitize_for_issue(&finding.bug_key),
            source: "confirmed_fix".to_string(),
            disc_id: sanitize_for_issue(&finding.disc_id),
            title: sanitize_for_issue(&finding.title),
            script_stem,
            pc,
            choice_path,
            overlay_mode: None,
            expected_codes,
            before_image_path: rel_img,
            before_image_file: local_img,
            note: sanitize_for_issue(note),
            repro_command: sanitize_for_issue(&finding.repro_command),
        }
    }
}

/// Replay and visual-diff configuration for [`verify_fix_target`].
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct FixVerificationConfig {
    pub max_steps: usize,
    pub diff_options: FrameDiffOptions,
    pub min_change_ratio_for_visual_change: f32,
    pub run_pixel_qa: bool,
}

impl Default for FixVerificationConfig {
    fn default() -> Self {
        Self {
            max_steps: 200,
            diff_options: FrameDiffOptions::default(),
            min_change_ratio_for_visual_change: 0.001,
            run_pixel_qa: true,
        }
    }
}

/// Serializable, clean-room result record for a single verified target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FixVerificationRecord {
    pub bug_key: String,
    pub source: String,
    pub disc_id: String,
    pub title: String,
    pub script_stem: String,
    pub target_pc: usize,
    pub reached_pc: usize,
    pub reached_target: bool,
    pub choice_path: Vec<usize>,
    pub status: FixVerificationStatus,
    pub reason: String,
    pub expected_codes: Vec<String>,
    pub remaining_codes: Vec<String>,
    pub new_codes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_metrics: Option<FrameDiffMetrics>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff_image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strip_image: Option<String>,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub repro_command: String,
}

/// Rendered RGBA8 outputs captured during [`verify_fix_target`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixVerificationArtifacts {
    pub after_width: u32,
    pub after_height: u32,
    pub after_rgba: Vec<u8>,
    pub diff_rgba: Option<(u32, u32, Vec<u8>)>,
    pub strip_rgba: Option<(u32, u32, Vec<u8>)>,
}

/// Aggregated batch report across one or more [`FixVerificationRecord`]s.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VerifyFixBatchReport {
    pub generated_at_unix_secs: u64,
    pub disc_id: String,
    pub total_targets: usize,
    pub fixed_count: usize,
    pub still_failing_count: usize,
    pub needs_signoff_count: usize,
    pub records: Vec<FixVerificationRecord>,
}

impl VerifyFixBatchReport {
    /// Summarizes verification records into a timestamped batch report.
    pub fn from_records(disc_id: impl Into<String>, records: Vec<FixVerificationRecord>) -> Self {
        let mut fixed_count = 0usize;
        let mut still_failing_count = 0usize;
        let mut needs_signoff_count = 0usize;
        for rec in &records {
            match rec.status {
                FixVerificationStatus::Fixed => fixed_count += 1,
                FixVerificationStatus::StillFailing => still_failing_count += 1,
                FixVerificationStatus::ChangedNeedsHumanSignOff => needs_signoff_count += 1,
            }
        }
        Self {
            generated_at_unix_secs: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_secs(),
            disc_id: sanitize_for_issue(&disc_id.into()),
            total_targets: records.len(),
            fixed_count,
            still_failing_count,
            needs_signoff_count,
            records,
        }
    }
}

/// Deterministic classifier mapping replay outcome, expected vs observed codes, and optional
/// frame-diff metrics into `(status, remaining_codes, new_codes, reason)`.
pub fn classify_fix_verification_status(
    reached_target: bool,
    expected_codes: &[String],
    observed_codes: &[String],
    diff_metrics: Option<&FrameDiffMetrics>,
    min_change_ratio: f32,
) -> (FixVerificationStatus, Vec<String>, Vec<String>, String) {
    let expected: BTreeSet<String> = expected_codes
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();
    let observed: BTreeSet<String> = observed_codes
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .collect();

    let remaining_codes: Vec<String> = expected.intersection(&observed).cloned().collect();
    let new_codes: Vec<String> = observed.difference(&expected).cloned().collect();

    if !reached_target {
        return (
            FixVerificationStatus::StillFailing,
            remaining_codes,
            new_codes,
            "Failed to reach target script PC during deterministic replay".to_string(),
        );
    }
    if !remaining_codes.is_empty() {
        let reason = format!(
            "Expected defect code(s) still present: {}",
            remaining_codes.join(", ")
        );
        return (
            FixVerificationStatus::StillFailing,
            remaining_codes,
            new_codes,
            reason,
        );
    }
    if !new_codes.is_empty() {
        let reason = if expected.is_empty() {
            format!(
                "New diagnostic/QA code(s) observed during replay: {}",
                new_codes.join(", ")
            )
        } else {
            format!(
                "Expected code(s) cleared, but new code(s) appeared: {}",
                new_codes.join(", ")
            )
        };
        return (
            FixVerificationStatus::ChangedNeedsHumanSignOff,
            remaining_codes,
            new_codes,
            reason,
        );
    }
    if !expected.is_empty() {
        let reason = format!(
            "All {} expected defect code(s) cleared with no new regressions",
            expected.len()
        );
        return (
            FixVerificationStatus::Fixed,
            remaining_codes,
            new_codes,
            reason,
        );
    }

    match diff_metrics {
        Some(m) if !m.dimensions_match => (
            FixVerificationStatus::ChangedNeedsHumanSignOff,
            remaining_codes,
            new_codes,
            "Rendered dimensions changed from baseline; human sign-off required".to_string(),
        ),
        Some(m) if m.changed_ratio >= min_change_ratio => (
            FixVerificationStatus::ChangedNeedsHumanSignOff,
            remaining_codes,
            new_codes,
            format!(
                "Frame changed visually ({:.3}% pixels >= {:.3}% threshold); human sign-off required",
                m.changed_ratio * 100.0,
                min_change_ratio * 100.0
            ),
        ),
        Some(m) => (
            FixVerificationStatus::StillFailing,
            remaining_codes,
            new_codes,
            format!(
                "Frame visually unchanged ({:.3}% pixels < {:.3}% threshold)",
                m.changed_ratio * 100.0,
                min_change_ratio * 100.0
            ),
        ),
        None => (
            FixVerificationStatus::ChangedNeedsHumanSignOff,
            remaining_codes,
            new_codes,
            "Replayed cleanly with no baseline image available for visual diff; human sign-off required"
                .to_string(),
        ),
    }
}

/// Loads deduplicated verification targets from a `human-flags/` directory and/or an
/// [`AuditBatchReport`] filtered through a [`TriageDecisionSet`].
///
/// - Human flag bundles are included unless their triage decision is `ApprovedFalsePositive` or
///   `Deferred`. Their resolved on-disk `clean.png` path is stored in `before_image_file` (skipped
///   during JSON serialization), while `before_image_path` holds only the clean relative path.
/// - Audit findings are included only when their status in `decisions` is `ConfirmedFix`. Their
///   relative `screenshot_path` is stored in `before_image_path`; callers resolving audit baseline
///   PNGs on disk should join it against the audit report's parent directory.
pub fn load_verification_targets(
    flags_dir: Option<&Path>,
    audit_report: Option<&AuditBatchReport>,
    decisions: Option<&TriageDecisionSet>,
    disc_id_filter: Option<&str>,
) -> Vec<FixVerificationTarget> {
    let filter = disc_id_filter.map(str::trim).filter(|s| !s.is_empty());
    let disc_matches = |disc_id: &str| match filter {
        Some(f) => disc_id.eq_ignore_ascii_case(f),
        None => true,
    };

    let mut targets = Vec::new();
    let mut seen_keys = BTreeSet::new();

    if let Some(dir) = flags_dir {
        if let Ok(read_dir) = std::fs::read_dir(dir) {
            let mut subdirs: Vec<PathBuf> = read_dir
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.is_dir())
                .collect();
            subdirs.sort();

            for bundle_dir in subdirs {
                let flag_path = bundle_dir.join("flag.json");
                let Ok(raw) = std::fs::read_to_string(&flag_path) else {
                    continue;
                };
                let Ok(flag) = serde_json::from_str::<HumanBugFlag>(&raw) else {
                    continue;
                };
                if !disc_matches(&flag.disc_id) {
                    continue;
                }
                if let Some(ds) = decisions {
                    let status = ds.status_for(&flag.bug_key);
                    if matches!(
                        status,
                        ReviewStatus::ApprovedFalsePositive
                            | ReviewStatus::Deferred
                            | ReviewStatus::VerifiedFixed
                    ) {
                        continue;
                    }
                }
                if !seen_keys.insert(flag.bug_key.clone()) {
                    continue;
                }

                let bundle_name = bundle_dir
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("flag");
                let img_name = if is_safe_single_filename(&flag.clean_screenshot) {
                    flag.clean_screenshot.as_str()
                } else {
                    "clean.png"
                };
                let img_full = bundle_dir.join(img_name);
                let (before_rel, before_file) = if img_full.is_file() {
                    (Some(format!("{bundle_name}/{img_name}")), Some(img_full))
                } else {
                    (None, None)
                };

                let mut target = FixVerificationTarget::from_human_flag(&flag, before_rel);
                target.before_image_file = before_file;
                if let Some(ds) = decisions {
                    let decision_note = ds.note_for(&flag.bug_key);
                    if !decision_note.is_empty() {
                        target.note = sanitize_for_issue(decision_note);
                    }
                }
                targets.push(target);
            }
        }
    }

    if let (Some(report), Some(ds)) = (audit_report, decisions) {
        for finding in report.all_findings() {
            if !disc_matches(&finding.disc_id) {
                continue;
            }
            if ds.status_for(&finding.bug_key) != ReviewStatus::ConfirmedFix {
                continue;
            }
            if !seen_keys.insert(finding.bug_key.clone()) {
                continue;
            }
            let note = ds.note_for(&finding.bug_key);
            let before_rel = finding
                .screenshot_path
                .as_deref()
                .and_then(sanitize_relative_image_path);
            let target = FixVerificationTarget::from_confirmed_finding(finding, note, before_rel);
            targets.push(target);
        }
    }

    targets.sort_by(|a, b| {
        a.disc_id
            .cmp(&b.disc_id)
            .then_with(|| a.script_stem.cmp(&b.script_stem))
            .then_with(|| a.pc.cmp(&b.pc))
            .then_with(|| a.bug_key.cmp(&b.bug_key))
    });
    targets
}

/// Deterministically resets `player` to `script_stem` and advances up to `max_steps` yields
/// following `choice_path` until reaching (or advancing past) `target_pc` in that script.
///
/// Returns `Ok((reached_pc, reached_target, observed_diagnostic_codes))`.
pub fn replay_target_state(
    player: &mut VnPlayerCore,
    script_stem: &str,
    target_pc: usize,
    choice_path: &[usize],
    max_steps: usize,
) -> Result<(usize, bool, Vec<String>), String> {
    player.overlay_mode = PlayerOverlayMode::InGame;
    player.debug_overlay_visible = false;
    player.runtime.diagnostics_mut().retain_all_warnings(true);

    let script_id = player
        .runtime
        .host()
        .find_script(script_stem)
        .map(|entry| entry.script_id)
        .ok_or_else(|| format!("script '{script_stem}' not found on mounted disc"))?;

    let mut journal_cursor = player.runtime.diagnostics().warnings_and_errors().len();
    player
        .runtime
        .reset_for_standalone_script(script_id)
        .map_err(|e| e.to_string())?;

    let mut observed_codes = BTreeSet::new();
    drain_diagnostic_codes(&player.runtime, &mut journal_cursor, &mut observed_codes);

    let mut choice_idx = 0usize;
    let mut last_pos: Option<(usize, usize, &'static str)> = None;
    let mut stuck_streak = 0usize;
    let mut reached_target = false;
    let mut reached_pc = player.runtime.vm().state().pc;

    for _ in 0..max_steps.max(1) {
        if player.runtime.update(0.05).is_err() {
            drain_diagnostic_codes(&player.runtime, &mut journal_cursor, &mut observed_codes);
            observed_codes.insert("scene_error".to_string());
            reached_pc = player.runtime.vm().state().pc;
            break;
        }
        let _ = player.runtime.drain_audio_cues();
        drain_diagnostic_codes(&player.runtime, &mut journal_cursor, &mut observed_codes);

        let cur_script_id = player.runtime.vm().state().script_id;
        let cur_pc = player.runtime.vm().state().pc;
        reached_pc = cur_pc;
        let tag = block_tag(player.runtime.block());

        if cur_script_id == script_id && cur_pc >= target_pc && choice_idx >= choice_path.len() {
            reached_target = true;
            break;
        }

        let pos = (cur_script_id, cur_pc, tag);
        if last_pos == Some(pos) {
            stuck_streak += 1;
            if stuck_streak >= 10 {
                observed_codes.insert("stuck_loop".to_string());
                break;
            }
        } else {
            last_pos = Some(pos);
            stuck_streak = 1;
        }

        let current_block = player.runtime.block().clone();
        let step_res = match current_block {
            RuntimeBlock::Dialogue => {
                if let Err(err) = player.runtime.update(0.10) {
                    Err(err)
                } else if let Err(err) = player.runtime.advance() {
                    Err(err)
                } else if *player.runtime.block() == RuntimeBlock::Dialogue {
                    player.runtime.advance()
                } else {
                    Ok(())
                }
            }
            RuntimeBlock::Choice => {
                let enabled: Vec<usize> = player
                    .runtime
                    .state()
                    .choice
                    .as_ref()
                    .map(|c| {
                        c.options
                            .iter()
                            .enumerate()
                            .filter(|(_, o)| o.enabled)
                            .map(|(i, _)| i)
                            .collect()
                    })
                    .unwrap_or_default();
                let chosen = if let Some(&requested) = choice_path.get(choice_idx) {
                    choice_idx += 1;
                    if enabled.contains(&requested) {
                        requested
                    } else {
                        return Ok((cur_pc, false, observed_codes.into_iter().collect()));
                    }
                } else {
                    enabled.first().copied().unwrap_or(0)
                };
                player.runtime.choose(chosen)
            }
            RuntimeBlock::OisChoice => {
                let count = player
                    .runtime
                    .state()
                    .ois_choice
                    .as_ref()
                    .map_or(1, |c| c.options.len().max(1));
                let chosen = if let Some(&requested) = choice_path.get(choice_idx) {
                    choice_idx += 1;
                    if requested < count {
                        requested
                    } else {
                        return Ok((cur_pc, false, observed_codes.into_iter().collect()));
                    }
                } else {
                    0
                };
                player.runtime.choose(chosen)
            }
            RuntimeBlock::MpTopicMenu => {
                player.runtime.expand_mp_topic(0);
                player.runtime.choose_mp_topic_option(0, 0).map(|_| ())
            }
            RuntimeBlock::DocumentPopup => player.runtime.advance(),
            RuntimeBlock::MapSelect => {
                let count = player
                    .runtime
                    .state()
                    .map_select
                    .as_ref()
                    .map_or(1, |m| m.places.len().max(1));
                let chosen = if let Some(&requested) = choice_path.get(choice_idx) {
                    choice_idx += 1;
                    if requested < count {
                        requested
                    } else {
                        return Ok((cur_pc, false, observed_codes.into_iter().collect()));
                    }
                } else {
                    0
                };
                player.runtime.select_map_place(chosen)
            }
            RuntimeBlock::AaaChoice => {
                let count = player
                    .runtime
                    .state()
                    .aaa_choice
                    .as_ref()
                    .map_or(0, |a| a.options.len());
                if count > 0 {
                    let chosen = if let Some(&requested) = choice_path.get(choice_idx) {
                        choice_idx += 1;
                        if requested < count {
                            requested
                        } else {
                            return Ok((cur_pc, false, observed_codes.into_iter().collect()));
                        }
                    } else {
                        0
                    };
                    player.runtime.resolve_aaa_choice(chosen)
                } else {
                    player.runtime.resolve_aaa_timeout()
                }
            }
            RuntimeBlock::Tsukkomi => {
                let hit = if let Some(&requested) = choice_path.get(choice_idx) {
                    choice_idx += 1;
                    requested != 0
                } else {
                    true
                };
                player.runtime.resolve_tsukkomi(hit)
            }
            RuntimeBlock::Movie => player.runtime.skip_movie(),
            RuntimeBlock::Wait { .. } => player.runtime.advance(),
            RuntimeBlock::Ready => Ok(()),
            RuntimeBlock::Halted => break,
        };

        drain_diagnostic_codes(&player.runtime, &mut journal_cursor, &mut observed_codes);
        if step_res.is_err() {
            observed_codes.insert("scene_error".to_string());
            reached_pc = player.runtime.vm().state().pc;
            break;
        }
    }

    Ok((
        reached_pc,
        reached_target,
        observed_codes.into_iter().collect(),
    ))
}

/// Replays a single [`FixVerificationTarget`], optionally runs pixel QA and RGBA frame diffing
/// against `before_rgba`, and returns both the clean-room record and rendered RGBA artifacts.
pub fn verify_fix_target(
    player: &mut VnPlayerCore,
    target: &FixVerificationTarget,
    before_rgba: Option<(u32, u32, &[u8])>,
    config: &FixVerificationConfig,
    capture_rgba: Option<RgbaFrameCapturer<'_>>,
) -> (FixVerificationRecord, Option<FixVerificationArtifacts>) {
    let before_image = target
        .before_image_path
        .as_deref()
        .and_then(sanitize_relative_image_path);

    let (reached_pc, reached_target, mut observed_codes) = match replay_target_state(
        player,
        &target.script_stem,
        target.pc,
        &target.choice_path,
        config.max_steps,
    ) {
        Ok(res) => res,
        Err(err) => {
            let clean_err = sanitize_for_issue(&err);
            let record = FixVerificationRecord {
                bug_key: sanitize_for_issue(&target.bug_key),
                source: sanitize_for_issue(&target.source),
                disc_id: sanitize_for_issue(&target.disc_id),
                title: sanitize_for_issue(&target.title),
                script_stem: sanitize_for_issue(&target.script_stem),
                target_pc: target.pc,
                reached_pc: player.runtime.vm().state().pc,
                reached_target: false,
                choice_path: target.choice_path.clone(),
                status: FixVerificationStatus::StillFailing,
                reason: format!("Replay failed: {clean_err}"),
                expected_codes: target
                    .expected_codes
                    .iter()
                    .map(|c| sanitize_for_issue(c))
                    .collect(),
                remaining_codes: target
                    .expected_codes
                    .iter()
                    .map(|c| sanitize_for_issue(c))
                    .collect(),
                new_codes: Vec::new(),
                diff_metrics: None,
                before_image,
                after_image: None,
                diff_image: None,
                strip_image: None,
                note: sanitize_for_issue(&target.note),
                repro_command: sanitize_for_issue(&target.repro_command),
            };
            return (record, None);
        }
    };

    let (after_w, after_h, after_rgba) =
        capture_rgba.and_then(|f| f(player)).unwrap_or_else(|| {
            let rgba = player.runtime.capture_thumbnail_rgba();
            (crate::SAVE_THUMB_WIDTH, crate::SAVE_THUMB_HEIGHT, rgba)
        });

    if config.run_pixel_qa && after_w > 0 && after_h > 0 && !after_rgba.is_empty() {
        let ctx = frame_qa_context_from_player(player);
        for flag in analyze_rendered_frame(after_w, after_h, &after_rgba, &ctx) {
            let code = sanitize_for_issue(&flag.code);
            if !code.is_empty() && !observed_codes.contains(&code) {
                observed_codes.push(code);
            }
        }
    }

    let mut diff_metrics = None;
    let mut diff_rgba = None;
    let mut strip_rgba = None;
    if let Some((bw, bh, b_rgba)) = before_rgba {
        let metrics = diff_rgba_frames(
            bw,
            bh,
            b_rgba,
            after_w,
            after_h,
            &after_rgba,
            config.diff_options,
        );
        let overlay = render_diff_overlay_rgba(
            bw,
            bh,
            b_rgba,
            after_w,
            after_h,
            &after_rgba,
            config.diff_options.channel_tolerance,
        );
        let strip = if after_w > 0 && after_h > 0 {
            let (sw, sh, sbytes) = if bw == after_w
                && bh == after_h
                && overlay.0 == after_w
                && overlay.1 == after_h
            {
                compose_before_after_strip_rgba(b_rgba, &after_rgba, &overlay.2, after_w, after_h)
            } else {
                let scaled_before = downscale_rgba_bilinear(bw, bh, b_rgba, after_w, after_h);
                let (_, _, display_diff) = render_diff_overlay_rgba(
                    after_w,
                    after_h,
                    &scaled_before,
                    after_w,
                    after_h,
                    &after_rgba,
                    config.diff_options.channel_tolerance,
                );
                compose_before_after_strip_rgba(
                    &scaled_before,
                    &after_rgba,
                    &display_diff,
                    after_w,
                    after_h,
                )
            };
            (sw > 0 && sh > 0 && !sbytes.is_empty()).then_some((sw, sh, sbytes))
        } else {
            None
        };
        diff_metrics = Some(metrics);
        if overlay.0 > 0 && overlay.1 > 0 && !overlay.2.is_empty() {
            diff_rgba = Some(overlay);
        }
        strip_rgba = strip;
    }

    let (status, remaining_codes, new_codes, reason) = classify_fix_verification_status(
        reached_target,
        &target.expected_codes,
        &observed_codes,
        diff_metrics.as_ref(),
        config.min_change_ratio_for_visual_change,
    );

    let record = FixVerificationRecord {
        bug_key: sanitize_for_issue(&target.bug_key),
        source: sanitize_for_issue(&target.source),
        disc_id: sanitize_for_issue(&target.disc_id),
        title: sanitize_for_issue(&target.title),
        script_stem: sanitize_for_issue(&target.script_stem),
        target_pc: target.pc,
        reached_pc,
        reached_target,
        choice_path: target.choice_path.clone(),
        status,
        reason: sanitize_for_issue(&reason),
        expected_codes: target
            .expected_codes
            .iter()
            .map(|c| sanitize_for_issue(c))
            .collect(),
        remaining_codes: remaining_codes
            .into_iter()
            .map(|c| sanitize_for_issue(&c))
            .collect(),
        new_codes: new_codes
            .into_iter()
            .map(|c| sanitize_for_issue(&c))
            .collect(),
        diff_metrics,
        before_image,
        after_image: None,
        diff_image: None,
        strip_image: None,
        note: sanitize_for_issue(&target.note),
        repro_command: sanitize_for_issue(&target.repro_command),
    };

    let artifacts = (after_w > 0 && after_h > 0 && !after_rgba.is_empty()).then_some(
        FixVerificationArtifacts {
            after_width: after_w,
            after_height: after_h,
            after_rgba,
            diff_rgba,
            strip_rgba,
        },
    );

    (record, artifacts)
}

fn frame_qa_context_from_player(player: &VnPlayerCore) -> FrameQaContext {
    let state = player.runtime.state();
    let (visible_layers, visible_portraits, visible_3d_actors) = player.current_scene_counts();
    let has_visible_dialogue = state.dialogue.as_ref().is_some_and(|d| d.total_chars > 0)
        && !player.runtime.ui_hidden
        && state.window_open
        && state.window_alpha > 0.05;
    let has_visible_bg = visible_layers > 0
        || state
            .gen3
            .stage_bundle
            .as_ref()
            .is_some_and(|b| !b.parts.is_empty())
        || state
            .gen3
            .chat_bg_slot
            .as_ref()
            .is_some_and(|p| p.visible && p.alpha > 0.01);
    let has_visible_actors = visible_portraits > 0 || visible_3d_actors > 0;
    let expects_visible_content = has_visible_dialogue || has_visible_bg || has_visible_actors;
    FrameQaContext {
        expects_visible_content,
        has_visible_dialogue,
        has_visible_bg,
        has_visible_actors,
        fade_alpha: state.screen_overlay.alpha,
        active_viewport_px: None,
    }
}

fn drain_diagnostic_codes(rt: &SceneRuntime, cursor: &mut usize, out: &mut BTreeSet<String>) {
    let journal = rt.diagnostics().warnings_and_errors();
    while *cursor < journal.len() {
        let ev = &journal[*cursor];
        *cursor += 1;
        if should_suppress_stub_event(rt, ev) {
            continue;
        }
        let code = sanitize_for_issue(&ev.code);
        if !code.is_empty() {
            out.insert(code);
        }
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

fn is_safe_single_filename(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && !name.contains('\0')
        && name != "."
        && name != ".."
}

fn sanitize_relative_image_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let normalized = trimmed.replace('\\', "/");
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

fn split_before_image_hint(raw: Option<String>) -> (Option<String>, Option<PathBuf>) {
    let Some(path_str) = raw.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
        return (None, None);
    };
    if let Some(rel) = sanitize_relative_image_path(&path_str) {
        (Some(rel), None)
    } else {
        (None, Some(PathBuf::from(path_str)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audit::rules::FindingAccumulator;
    use crate::audit::{AuditConfig, AuditSeverity, FindingLocation, TriageDecision};
    use crate::{DiagnosticCategory, HumanFlagCategory, HumanFlagSeverity};

    fn sample_metrics(changed_ratio: f32, dimensions_match: bool) -> FrameDiffMetrics {
        FrameDiffMetrics {
            baseline_width: 160,
            baseline_height: 90,
            candidate_width: if dimensions_match { 160 } else { 320 },
            candidate_height: if dimensions_match { 90 } else { 180 },
            dimensions_match,
            total_pixels: 14_400,
            changed_pixels: (changed_ratio * 14_400.0).round() as usize,
            changed_ratio,
            rmse: changed_ratio * 100.0,
            max_channel_delta: if changed_ratio > 0.0 { 42 } else { 0 },
            mean_abs_delta: changed_ratio * 10.0,
        }
    }

    fn make_audit_finding(disc_id: &str, code: &str, stem: &str, pc: usize) -> BugFinding {
        let mut acc = FindingAccumulator::new(disc_id, Some("Test Game"), "Gen2_0");
        acc.record_synthetic(
            AuditSeverity::Error,
            DiagnosticCategory::Render,
            code,
            "Sample finding message",
            FindingLocation {
                script_id: 1,
                script_stem: stem.to_string(),
                pc,
                choice_path: vec![0, 1],
            },
            vec![],
        );
        let mut finding = acc
            .into_findings(&AuditConfig {
                min_severity: AuditSeverity::Info,
                ..Default::default()
            })
            .pop()
            .unwrap();
        finding.screenshot_path = Some(format!("screenshots/{disc_id}_{}.png", finding.bug_key));
        finding
    }

    fn make_human_flag(
        bug_key: &str,
        disc_id: &str,
        stem: &str,
        pc: usize,
        qa_codes: Vec<String>,
        note: &str,
    ) -> HumanBugFlag {
        HumanBugFlag {
            bug_key: bug_key.to_string(),
            created_at_unix_secs: 1_700_000_000,
            disc_id: disc_id.to_string(),
            generation: "Gen2_0".to_string(),
            overlay_mode: "InGame".to_string(),
            script_id: 1,
            script_stem: stem.to_string(),
            pc,
            category: HumanFlagCategory::PortraitAlignment,
            severity: HumanFlagSeverity::High,
            note: note.to_string(),
            visible_layers: 1,
            visible_portraits: 1,
            visible_3d_actors: 0,
            qa_flag_codes: qa_codes,
            vm_trace_tail: vec![],
            repro_command: format!("diagnose <path-to-iso> --script {stem}"),
            clean_screenshot: "clean.png".to_string(),
            annotated_screenshot: "annotated.png".to_string(),
            title: None,
            status: crate::audit::ReviewStatus::Pending,
            updated_at_unix_secs: 1_700_000_000,
            ppsspp_screenshot: None,
            reference_emulator: None,
            compare_screenshot: None,
            github_issue_url: None,
        }
    }

    #[test]
    fn classify_covers_all_status_transitions() {
        let exp = vec!["pixel_solid_black_frame".to_string()];

        // Target not reached -> StillFailing.
        let (st, rem, new_c, _) = classify_fix_verification_status(false, &exp, &[], None, 0.001);
        assert_eq!(st, FixVerificationStatus::StillFailing);
        assert!(rem.is_empty());
        assert!(new_c.is_empty());

        // Expected code still present -> StillFailing.
        let (st, rem, new_c, _) = classify_fix_verification_status(
            true,
            &exp,
            &["pixel_solid_black_frame".to_string()],
            None,
            0.001,
        );
        assert_eq!(st, FixVerificationStatus::StillFailing);
        assert_eq!(rem, vec!["pixel_solid_black_frame"]);
        assert!(new_c.is_empty());

        // Expected code cleared, no new codes -> Fixed.
        let (st, rem, new_c, _) = classify_fix_verification_status(true, &exp, &[], None, 0.001);
        assert_eq!(st, FixVerificationStatus::Fixed);
        assert!(rem.is_empty());
        assert!(new_c.is_empty());

        // Expected code cleared, but new code introduced -> ChangedNeedsHumanSignOff.
        let (st, rem, new_c, _) = classify_fix_verification_status(
            true,
            &exp,
            &["pixel_padded_edge_bleed".to_string()],
            None,
            0.001,
        );
        assert_eq!(st, FixVerificationStatus::ChangedNeedsHumanSignOff);
        assert!(rem.is_empty());
        assert_eq!(new_c, vec!["pixel_padded_edge_bleed"]);

        // Visual human flag unchanged -> StillFailing.
        let unchanged = sample_metrics(0.0002, true);
        let (st, _, _, _) =
            classify_fix_verification_status(true, &[], &[], Some(&unchanged), 0.001);
        assert_eq!(st, FixVerificationStatus::StillFailing);

        // Visual human flag changed -> ChangedNeedsHumanSignOff.
        let changed = sample_metrics(0.02, true);
        let (st, _, _, _) = classify_fix_verification_status(true, &[], &[], Some(&changed), 0.001);
        assert_eq!(st, FixVerificationStatus::ChangedNeedsHumanSignOff);

        // Visual human flag with mismatched dimensions -> ChangedNeedsHumanSignOff.
        let mismatch = sample_metrics(0.0, false);
        let (st, _, _, _) =
            classify_fix_verification_status(true, &[], &[], Some(&mismatch), 0.001);
        assert_eq!(st, FixVerificationStatus::ChangedNeedsHumanSignOff);

        // Visual human flag without baseline image -> ChangedNeedsHumanSignOff.
        let (st, _, _, _) = classify_fix_verification_status(true, &[], &[], None, 0.001);
        assert_eq!(st, FixVerificationStatus::ChangedNeedsHumanSignOff);
    }

    #[test]
    fn batch_report_counts_and_json_roundtrip() {
        let mk_rec = |key: &str, status: FixVerificationStatus| FixVerificationRecord {
            bug_key: key.to_string(),
            source: "confirmed_fix".to_string(),
            disc_id: "ULJS-00358".to_string(),
            title: "Sample".to_string(),
            script_stem: "SC_001".to_string(),
            target_pc: 10,
            reached_pc: 10,
            reached_target: true,
            choice_path: vec![],
            status,
            reason: "reason".to_string(),
            expected_codes: vec!["unhandled_op".to_string()],
            remaining_codes: vec![],
            new_codes: vec![],
            diff_metrics: Some(sample_metrics(0.01, true)),
            before_image: Some("before/clean.png".to_string()),
            after_image: Some("after/clean.png".to_string()),
            diff_image: Some("diff/clean.png".to_string()),
            strip_image: Some("strip/clean.png".to_string()),
            note: String::new(),
            repro_command: "diagnose <path-to-iso>".to_string(),
        };

        let report = VerifyFixBatchReport::from_records(
            "ULJS-00358",
            vec![
                mk_rec("k1", FixVerificationStatus::Fixed),
                mk_rec("k2", FixVerificationStatus::Fixed),
                mk_rec("k3", FixVerificationStatus::StillFailing),
                mk_rec("k4", FixVerificationStatus::ChangedNeedsHumanSignOff),
            ],
        );
        assert_eq!(report.total_targets, 4);
        assert_eq!(report.fixed_count, 2);
        assert_eq!(report.still_failing_count, 1);
        assert_eq!(report.needs_signoff_count, 1);

        let json = serde_json::to_string(&report).expect("serialize batch report");
        let parsed: VerifyFixBatchReport =
            serde_json::from_str(&json).expect("deserialize batch report");
        assert_eq!(parsed, report);
        assert_eq!(FixVerificationStatus::Fixed.as_str(), "fixed");
        assert_eq!(FixVerificationStatus::StillFailing.label(), "Still Failing");
    }

    #[test]
    fn load_verification_targets_filters_deduplicates_and_keeps_paths_clean() {
        let tmp_root = std::env::temp_dir().join(format!(
            "ogw_verify_fix_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let flags_dir = tmp_root.join("human-flags");
        let bundle_keep = flags_dir.join("ULJS-00358_keep_pc12");
        let bundle_fp = flags_dir.join("ULJS-00358_fp_pc15");
        let bundle_def = flags_dir.join("ULJS-00358_def_pc16");
        let bundle_other = flags_dir.join("ULJS-00459_other_pc20");
        let bundle_dup = flags_dir.join("ULJS-00358_dup_pc99");
        for dir in [
            &bundle_keep,
            &bundle_fp,
            &bundle_def,
            &bundle_other,
            &bundle_dup,
        ] {
            std::fs::create_dir_all(dir).expect("create bundle dir");
        }

        let confirmed_audit =
            make_audit_finding("ULJS-00358", "pixel_solid_black_frame", "SC_02", 42);
        let pending_audit = make_audit_finding("ULJS-00358", "offscreen_portrait", "SC_03", 55);
        let other_disc_audit = make_audit_finding("ULJS-00459", "missing_asset", "SC_04", 66);
        let dup_audit = make_audit_finding("ULJS-00358", "pixel_flat_clipping", "SC_05", 77);

        let write_bundle = |dir: &Path, flag: &HumanBugFlag, with_png: bool| {
            std::fs::write(
                dir.join("flag.json"),
                serde_json::to_vec(flag).expect("serialize flag"),
            )
            .expect("write flag.json");
            if with_png {
                std::fs::write(dir.join("clean.png"), b"png").expect("write clean.png");
            }
        };

        write_bundle(
            &bundle_keep,
            &make_human_flag(
                "hf_keep",
                "ULJS-00358",
                "SC_01",
                12,
                vec![],
                "visual misalignment",
            ),
            true,
        );
        write_bundle(
            &bundle_fp,
            &make_human_flag("hf_fp", "ULJS-00358", "SC_01", 15, vec![], "false positive"),
            false,
        );
        write_bundle(
            &bundle_def,
            &make_human_flag("hf_def", "ULJS-00358", "SC_01", 16, vec![], "deferred"),
            false,
        );
        write_bundle(
            &bundle_other,
            &make_human_flag("hf_other", "ULJS-00459", "SC_09", 20, vec![], "other disc"),
            false,
        );
        // Shares the exact bug_key as `dup_audit` to exercise deduplication.
        write_bundle(
            &bundle_dup,
            &make_human_flag(
                &dup_audit.bug_key,
                "ULJS-00358",
                "SC_05",
                77,
                vec!["pixel_flat_clipping".to_string()],
                "duplicate human flag",
            ),
            true,
        );

        let game_report = crate::audit::GameAuditReport {
            disc_id: "ULJS-00358".to_string(),
            game_title: Some("Test".to_string()),
            series_id: "test".to_string(),
            generation: "Gen2_0".to_string(),
            source_label: "test.iso".to_string(),
            scripts_total: 10,
            scripts_crawled: 10,
            branches_explored: 10,
            total_yields: 100,
            audio_bgm_verified: 0,
            audio_se_verified: 0,
            audio_voice_verified: 0,
            save_roundtrip_checked: false,
            save_roundtrip_ok: true,
            flowchart_nodes: 0,
            flowchart_edges: 0,
            gallery_cg_groups: 0,
            gallery_bgm_tracks: 0,
            gallery_movies: 0,
            raw_events_seen: 0,
            findings: vec![
                confirmed_audit.clone(),
                pending_audit,
                other_disc_audit.clone(),
                dup_audit.clone(),
            ],
            duration_ms: 10,
        };
        let batch =
            AuditBatchReport::from_games(AuditConfig::default(), vec![game_report], vec![], vec![]);

        let mut decisions = TriageDecisionSet::default();
        decisions.upsert(TriageDecision {
            bug_key: "hf_fp".to_string(),
            status: ReviewStatus::ApprovedFalsePositive,
            note: "ignore".to_string(),
            updated_at_unix_secs: 10,
        });
        decisions.upsert(TriageDecision {
            bug_key: "hf_def".to_string(),
            status: ReviewStatus::Deferred,
            note: "later".to_string(),
            updated_at_unix_secs: 10,
        });
        decisions.upsert(TriageDecision {
            bug_key: confirmed_audit.bug_key.clone(),
            status: ReviewStatus::ConfirmedFix,
            note: "Fix black frame".to_string(),
            updated_at_unix_secs: 20,
        });
        decisions.upsert(TriageDecision {
            bug_key: other_disc_audit.bug_key.clone(),
            status: ReviewStatus::ConfirmedFix,
            note: "Other disc".to_string(),
            updated_at_unix_secs: 20,
        });
        decisions.upsert(TriageDecision {
            bug_key: dup_audit.bug_key.clone(),
            status: ReviewStatus::ConfirmedFix,
            note: "Audit dup".to_string(),
            updated_at_unix_secs: 20,
        });

        let targets = load_verification_targets(
            Some(&flags_dir),
            Some(&batch),
            Some(&decisions),
            Some("ULJS-00358"),
        );
        let keys: Vec<&str> = targets.iter().map(|t| t.bug_key.as_str()).collect();
        assert_eq!(targets.len(), 3);
        assert!(keys.contains(&"hf_keep"));
        assert!(keys.contains(&confirmed_audit.bug_key.as_str()));
        assert!(keys.contains(&dup_audit.bug_key.as_str()));
        assert!(!keys.contains(&"hf_fp"));
        assert!(!keys.contains(&"hf_def"));
        assert!(!keys.contains(&"hf_other"));
        assert!(!keys.contains(&other_disc_audit.bug_key.as_str()));

        // Duplicate bug_key keeps human flag entry with resolved local baseline path.
        let dup_target = targets
            .iter()
            .find(|t| t.bug_key == dup_audit.bug_key)
            .unwrap();
        assert_eq!(dup_target.source, "human_flag");
        assert!(dup_target.before_image_file.is_some());
        assert_eq!(
            dup_target.before_image_path.as_deref(),
            Some("ULJS-00358_dup_pc99/clean.png")
        );

        // Serialized target must never contain local absolute filesystem paths.
        let serialized = serde_json::to_string(&targets).expect("serialize targets");
        assert!(!serialized.contains(&tmp_root.to_string_lossy().into_owned()));

        let _ = std::fs::remove_dir_all(&tmp_root);
    }
}
