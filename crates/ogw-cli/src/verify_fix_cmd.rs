//! `ogw-cli verify-fix`: targeted deterministic fix verification for human-flagged defects
//! and confirmed audit findings, outputting before/after frames, diff strips, JSON, and review.html.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::Args;
use ogw_engine::{
    load_verification_targets, render_verify_fix_dashboard_html, verify_fix_target,
    AuditBatchReport, DiagnosticConfig, FixVerificationConfig, FixVerificationRecord,
    FixVerificationTarget, TriageDecisionSet, VerifyFixBatchReport, VnPlayerCore,
};
use ogw_gfx::{decode_png_rgba, encode_png_rgba, FrameDiffOptions};
use ogw_vfs::MultiDiscMount;

use crate::audit_cmd::HeadlessFrameCapturer;

#[derive(Args, Debug, Clone)]
pub struct VerifyFixArgs {
    /// Path to a .iso file or extracted PSP/PS3 game directory
    pub rom_path: PathBuf,
    /// Directory containing human flag bundles (e.g. diagnostics/human-flags)
    #[arg(long)]
    pub flags: Option<PathBuf>,
    /// Optional audit-report.json to pull `confirmed_fix` entries from
    #[arg(long)]
    pub audit: Option<PathBuf>,
    /// Optional triage-decisions.json exported from review.html
    #[arg(long)]
    pub decisions: Option<PathBuf>,
    /// Output directory for verify-fix-report.json, review.html, frames, and diffs
    #[arg(long, default_value = "diagnostics/verify-fix")]
    pub out_dir: PathBuf,
    /// Maximum interactive yields to advance per target during replay
    #[arg(long, default_value_t = 200)]
    pub steps: usize,
    /// Maximum allowed ratio of changed pixels (`0.0..=1.0`, default `0.005` = 0.5%)
    #[arg(long, default_value_t = 0.005)]
    pub threshold: f32,
    /// Per-channel absolute delta tolerance (`0..=255`) before a pixel counts as changed
    #[arg(long, default_value_t = 4)]
    pub tolerance: u8,
    /// Minimum changed-pixel ratio required to treat a baseline visual flag as changed
    #[arg(long, default_value_t = 0.001)]
    pub min_visual_change: f32,
    /// Capture width in pixels
    #[arg(long, default_value_t = 960)]
    pub width: u32,
    /// Capture height in pixels
    #[arg(long, default_value_t = 544)]
    pub height: u32,
    /// Disable pixel-level frame QA analysis during verification
    #[arg(long)]
    pub no_pixel_qa: bool,
}

fn safe_key(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "target".to_string()
    } else {
        trimmed.to_string()
    }
}

fn resolve_before_png_path(
    target: &FixVerificationTarget,
    audit_parent: Option<&Path>,
) -> Option<PathBuf> {
    if let Some(ref local) = target.before_image_file {
        if local.is_file() {
            return Some(local.clone());
        }
    }
    if target.source == "confirmed_fix" {
        if let (Some(parent), Some(rel)) = (audit_parent, target.before_image_path.as_deref()) {
            let candidate = parent.join(rel);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }
    None
}

fn truncate_cell(s: &str, max_len: usize) -> String {
    if s.chars().count() <= max_len {
        return s.to_string();
    }
    let keep = max_len.saturating_sub(3);
    let prefix: String = s.chars().take(keep).collect();
    format!("{prefix}...")
}

pub fn cmd_verify_fix(args: VerifyFixArgs) -> Result<ExitCode, Box<dyn std::error::Error>> {
    if args.flags.is_none() && args.audit.is_none() {
        return Err("specify at least --flags <DIR> or --audit <FILE> to verify".into());
    }
    if args.width == 0 || args.height == 0 {
        return Err("capture --width and --height must both be greater than 0".into());
    }

    let audit_report: Option<AuditBatchReport> = match &args.audit {
        Some(path) => {
            let raw = std::fs::read_to_string(path)?;
            Some(serde_json::from_str(&raw)?)
        }
        None => None,
    };
    let audit_parent = args.audit.as_deref().and_then(Path::parent);

    let decisions = match &args.decisions {
        Some(path) => Some(TriageDecisionSet::load_from_path(path)?),
        None => None,
    };

    let save_dir = std::env::temp_dir().join(format!(
        "ogw_verify_fix_saves_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::create_dir_all(&save_dir)?;

    let mount = MultiDiscMount::open_single(&args.rom_path, &[], false)?;
    let open_result = VnPlayerCore::open_with_diagnostics(
        mount,
        None,
        Some(&save_dir),
        false,
        DiagnosticConfig::default(),
    );
    let mut player = match open_result {
        Ok(p) => p,
        Err(err) => {
            let _ = std::fs::remove_dir_all(&save_dir);
            return Err(err.into());
        }
    };

    let disc_id = player.runtime.host().disc_id().to_string();
    let targets = load_verification_targets(
        args.flags.as_deref(),
        audit_report.as_ref(),
        decisions.as_ref(),
        Some(&disc_id),
    );

    let mut capturer = HeadlessFrameCapturer::try_new_with_size(args.width, args.height);
    if capturer.is_none() {
        eprintln!(
            "Note: headless wgpu adapter unavailable; falling back to software thumbnail capture."
        );
    }

    let before_dir = args.out_dir.join("frames").join("before");
    let after_dir = args.out_dir.join("frames").join("after");
    let diffs_dir = args.out_dir.join("diffs");
    std::fs::create_dir_all(&before_dir)?;
    std::fs::create_dir_all(&after_dir)?;
    std::fs::create_dir_all(&diffs_dir)?;

    let config = FixVerificationConfig {
        max_steps: args.steps.max(1),
        diff_options: FrameDiffOptions {
            channel_tolerance: args.tolerance,
            max_changed_ratio: args.threshold,
        },
        min_change_ratio_for_visual_change: args.min_visual_change,
        run_pixel_qa: !args.no_pixel_qa,
    };

    let mut records: Vec<FixVerificationRecord> = Vec::with_capacity(targets.len());
    for target in &targets {
        let before_path = resolve_before_png_path(target, audit_parent);
        let before_raw = before_path.as_deref().and_then(|p| std::fs::read(p).ok());
        let before_decoded = before_raw
            .as_deref()
            .and_then(|bytes| match decode_png_rgba(bytes) {
                Ok(img) => Some(img),
                Err(err) => {
                    eprintln!(
                        "Warning: failed to decode baseline PNG for {}: {err}",
                        target.bug_key
                    );
                    None
                }
            });
        let before_slice = before_decoded
            .as_ref()
            .map(|img| (img.width, img.height, img.rgba.as_slice()));

        let (mut record, artifacts) = if let Some(cap) = capturer.as_mut() {
            let mut closure = |p: &mut VnPlayerCore| cap.capture_rgba(p);
            verify_fix_target(
                &mut player,
                target,
                before_slice,
                &config,
                Some(&mut closure),
            )
        } else {
            verify_fix_target(&mut player, target, before_slice, &config, None)
        };

        let key = safe_key(&target.bug_key);
        if let Some(bytes) = before_raw {
            let rel = format!("frames/before/{key}.png");
            std::fs::write(args.out_dir.join(&rel), bytes)?;
            record.before_image = Some(rel);
        } else {
            record.before_image = None;
        }

        if let Some(art) = artifacts {
            let after_rel = format!("frames/after/{key}.png");
            let after_png = encode_png_rgba(art.after_width, art.after_height, &art.after_rgba)?;
            std::fs::write(args.out_dir.join(&after_rel), after_png)?;
            record.after_image = Some(after_rel);

            if let Some((dw, dh, drgba)) = art.diff_rgba {
                let diff_rel = format!("diffs/{key}_diff.png");
                let diff_png = encode_png_rgba(dw, dh, &drgba)?;
                std::fs::write(args.out_dir.join(&diff_rel), diff_png)?;
                record.diff_image = Some(diff_rel);
            }
            if let Some((sw, sh, srgba)) = art.strip_rgba {
                let strip_rel = format!("diffs/{key}_strip.png");
                let strip_png = encode_png_rgba(sw, sh, &srgba)?;
                std::fs::write(args.out_dir.join(&strip_rel), strip_png)?;
                record.strip_image = Some(strip_rel);
            }
        }

        records.push(record);
    }

    let _ = std::fs::remove_dir_all(&save_dir);

    let report = VerifyFixBatchReport::from_records(&disc_id, records);
    let json_path = args.out_dir.join("verify-fix-report.json");
    let html_path = args.out_dir.join("review.html");
    std::fs::write(&json_path, serde_json::to_vec_pretty(&report)?)?;

    let decisions_for_html = decisions.unwrap_or_default();
    let title = format!("OpenGuyzware Fix Verification — {disc_id}");
    let html = render_verify_fix_dashboard_html(&report, &decisions_for_html, &title, "");
    std::fs::write(&html_path, html)?;

    println!(
        "=== Fix Verification Summary ({disc_id}, {} target(s)) ===",
        report.total_targets
    );
    println!(
        "{:<18} | {:<18} | {:>5} | {:<28} | {:>8} | REASON",
        "BUG_KEY", "SCRIPT", "PC", "STATUS", "CHANGED%"
    );
    println!("{}", "-".repeat(118));
    for rec in &report.records {
        let changed = rec
            .diff_metrics
            .as_ref()
            .map(|m| format!("{:.3}%", m.changed_ratio * 100.0))
            .unwrap_or_else(|| "—".to_string());
        println!(
            "{:<18} | {:<18} | {:>5} | {:<28} | {:>8} | {}",
            truncate_cell(&rec.bug_key, 18),
            truncate_cell(&rec.script_stem, 18),
            rec.reached_pc,
            rec.status.as_str(),
            changed,
            rec.reason
        );
    }
    println!();
    println!(
        "Totals: {} fixed, {} still failing, {} needs sign-off",
        report.fixed_count, report.still_failing_count, report.needs_signoff_count
    );
    println!("Outputs written to:");
    println!("  JSON : {}", json_path.display());
    println!("  HTML : {}", html_path.display());

    if report.still_failing_count > 0 {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn parses_verify_fix_cli_flags() {
        let cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "verify-fix",
            "game.iso",
            "--flags",
            "diagnostics/human-flags",
            "--audit",
            "diagnostics/audit/audit-report.json",
            "--decisions",
            "diagnostics/review/triage-decisions.json",
            "--out-dir",
            "diagnostics/vf",
            "--steps",
            "350",
            "--threshold",
            "0.01",
            "--tolerance",
            "6",
            "--min-visual-change",
            "0.002",
            "--width",
            "480",
            "--height",
            "272",
            "--no-pixel-qa",
        ])
        .unwrap();
        let crate::Commands::VerifyFix(args) = cli.command else {
            panic!("expected VerifyFix subcommand");
        };
        assert_eq!(args.rom_path, PathBuf::from("game.iso"));
        assert_eq!(args.flags, Some(PathBuf::from("diagnostics/human-flags")));
        assert_eq!(
            args.audit,
            Some(PathBuf::from("diagnostics/audit/audit-report.json"))
        );
        assert_eq!(
            args.decisions,
            Some(PathBuf::from("diagnostics/review/triage-decisions.json"))
        );
        assert_eq!(args.out_dir, PathBuf::from("diagnostics/vf"));
        assert_eq!(args.steps, 350);
        assert!((args.threshold - 0.01).abs() < 1e-6);
        assert_eq!(args.tolerance, 6);
        assert!((args.min_visual_change - 0.002).abs() < 1e-6);
        assert_eq!(args.width, 480);
        assert_eq!(args.height, 272);
        assert!(args.no_pixel_qa);
    }

    #[test]
    fn verify_fix_requires_flags_or_audit() {
        let err = cmd_verify_fix(VerifyFixArgs {
            rom_path: PathBuf::from("missing.iso"),
            flags: None,
            audit: None,
            decisions: None,
            out_dir: PathBuf::from("diagnostics/vf"),
            steps: 200,
            threshold: 0.005,
            tolerance: 4,
            min_visual_change: 0.001,
            width: 960,
            height: 544,
            no_pixel_qa: false,
        })
        .unwrap_err();
        assert!(err.to_string().contains("--flags"));
        assert!(err.to_string().contains("--audit"));
    }
}
