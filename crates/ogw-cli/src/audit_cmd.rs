//! `ogw-cli audit` and `ogw-cli file-issues`: automated headless game crawler,
//! GPU screenshot capture, local triage report writer, and deduplicated GitHub
//! issue creation via the `gh` CLI.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use clap::Args;
use ogw_engine::{
    classify_confidence, compute_bug_key, discover_game_sources, extract_bug_key_from_issue_body,
    filter_findings_by_decisions, filter_report_by_decisions, format_batch_markdown,
    format_finding_issue_body_with_image, format_fix_queue_markdown, plan_issue_sync,
    render_review_dashboard_html, run_game_audit_player, sanitize_for_issue, screenshot_filename,
    AuditBatchReport, AuditConfig, AuditSeverity, BugFinding, DiagnosticCategory, DiagnosticConfig,
    DiagnosticSeverity, ExistingIssue, FindingConfidence, FindingLocation, IssueSyncDecision,
    IssueSyncOptions, ReviewDashboardInput, RuntimeBlock, TriageDecisionSet, VnPlayerCore,
};
use ogw_gfx::{
    analyze_rendered_frame, lint_ui_layout, FrameQaContext, SceneCompositor, VisualQaFlag,
    VisualQaSeverity,
};
use ogw_vfs::MultiDiscMount;
use serde::Deserialize;

use crate::capture_cmd::{
    apply_cli_scene_sharpen_args, apply_cli_ui_upscale_args, CliSceneSharpenFilter, CliUiMode,
    CliUiUpscaleMethod,
};

const SCREENSHOT_WIDTH: u32 = 960;
const SCREENSHOT_HEIGHT: u32 = 544;

#[derive(Args, Debug, Clone)]
pub struct AuditArgs {
    /// Path to a .iso file, extracted UMD directory, or a directory containing multiple ROMs
    pub path: PathBuf,
    /// Focus on a single script stem, filename, or numeric script ID
    #[arg(long)]
    pub script: Option<String>,
    /// Maximum number of scripts to crawl per game (ignored when --all-scripts is set)
    #[arg(long, default_value_t = 25)]
    pub max_scripts: usize,
    /// Crawl every script on each disc (overrides --max-scripts)
    #[arg(long)]
    pub all_scripts: bool,
    /// Maximum interactive yields to step per script branch
    #[arg(long, default_value_t = 80)]
    pub steps: usize,
    /// Disable exploring alternate choice branches via save-snapshot rollback
    #[arg(long)]
    pub no_branch_choices: bool,
    /// Maximum branches explored per starting script when choice branching is enabled
    #[arg(long, default_value_t = 3)]
    pub max_branches: usize,
    /// Minimum severity included in the triage report
    #[arg(long, default_value = "warn", value_parser = ["info", "warn", "error"])]
    pub min_severity: String,
    /// Only include specific diagnostic codes (repeatable)
    #[arg(long = "include-code")]
    pub include_codes: Vec<String>,
    /// Exclude specific diagnostic codes (repeatable)
    #[arg(long = "exclude-code")]
    pub exclude_codes: Vec<String>,
    /// Output directory for audit-report.json, audit-report.md, and screenshots/
    #[arg(long, default_value = "diagnostics/audit")]
    pub out_dir: PathBuf,
    /// Skip capturing scene screenshots for flagged issues
    #[arg(long)]
    pub no_screenshots: bool,
    /// Run pixel-level frame QA and UI layout linting on captured frames
    #[arg(long)]
    pub pixel_qa: bool,
    /// In-game UI rendering mode: native game textures (legacy, default) or OpenGuyzware procedural UI (modern)
    #[arg(long, value_enum, default_value_t = CliUiMode::Legacy)]
    pub ui_mode: CliUiMode,
    /// Optional loose-file mod / translation / HD UI pack override directory (repeatable; later wins)
    #[arg(long = "override-dir")]
    pub override_dirs: Vec<PathBuf>,
    /// Legacy UI texture upscaling method (off, auto, lanczos, crisp-anime, hd-pack)
    #[arg(long = "ui-upscale", value_enum)]
    pub ui_upscale: Option<CliUiUpscaleMethod>,
    /// Target integer upscale factor (1..=4) for algorithmic Legacy UI upscaling
    #[arg(long = "ui-upscale-scale")]
    pub ui_upscale_scale: Option<u8>,
    /// Disable loading loose HD UI replacement packs from override directories
    #[arg(long = "no-loose-hd-packs")]
    pub no_loose_hd_packs: bool,
    /// Real-time GPU scene sharpening filter (off, cas, anime-crisp)
    #[arg(long = "scene-sharpen", value_enum)]
    pub scene_sharpen: Option<CliSceneSharpenFilter>,
    /// Real-time GPU scene sharpening strength (0.0..=1.0)
    #[arg(long = "scene-sharpen-strength")]
    pub scene_sharpen_strength: Option<f32>,
    /// Write an offline single-file review.html dashboard and fix-queue.md into --out-dir
    #[arg(long)]
    pub review_html: bool,
    /// Suppress findings marked approved_false_positive in the given triage-decisions.json
    #[arg(long)]
    pub ignore_decisions: Option<PathBuf>,
    /// Create deduplicated GitHub issues for flagged bugs via `gh` CLI
    #[arg(long)]
    pub file_issues: bool,
    #[command(flatten)]
    pub gh: GitHubSyncArgs,
}

#[derive(Args, Debug, Clone)]
pub struct FileIssuesArgs {
    /// Path to a saved audit-report.json produced by `ogw-cli audit`
    pub report: PathBuf,
    /// Skip uploading and embedding screenshots even if present next to the report
    #[arg(long)]
    pub no_screenshots: bool,
    /// Load triage-decisions.json and suppress findings marked approved_false_positive
    #[arg(long)]
    pub decisions: Option<PathBuf>,
    /// Retain ONLY findings marked confirmed_fix (requires --decisions)
    #[arg(long)]
    pub confirmed_only: bool,
    #[command(flatten)]
    pub gh: GitHubSyncArgs,
}

#[derive(Args, Debug, Clone)]
pub struct GitHubSyncArgs {
    /// Preview GitHub issue creations and screenshot uploads without modifying GitHub
    #[arg(long)]
    pub dry_run: bool,
    /// Target GitHub repository in OWNER/REPO format (auto-detected from `gh` if omitted)
    #[arg(long)]
    pub repo: Option<String>,
    /// Safety cap on maximum new GitHub issues created in a single run
    #[arg(long, default_value_t = 20)]
    pub max_issues: usize,
    /// Minimum severity to file on GitHub
    #[arg(long, default_value = "warn", value_parser = ["info", "warn", "error"])]
    pub issue_min_severity: String,
    /// Also file low-confidence heuristic warnings (e.g. blank_dialogue)
    #[arg(long)]
    pub include_low_confidence: bool,
    /// Re-file an issue if a matching bug_key was previously tracked in a closed issue
    #[arg(long)]
    pub refile_closed: bool,
    /// Labels applied to newly created GitHub issues (repeatable; default: bug, automated-audit)
    #[arg(long = "label")]
    pub labels: Vec<String>,
    /// Prerelease tag on GitHub used to host uploaded issue screenshot PNGs
    #[arg(long, default_value = "audit-screenshots")]
    pub screenshot_release_tag: String,
}

fn parse_severity(s: &str) -> AuditSeverity {
    match s.to_ascii_lowercase().as_str() {
        "error" => AuditSeverity::Error,
        "info" => AuditSeverity::Info,
        _ => AuditSeverity::Warn,
    }
}

/// Headless wgpu renderer that captures crisp PNG frames from [`VnPlayerCore`]
/// without opening a window.
pub(crate) struct HeadlessFrameCapturer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    compositor: SceneCompositor,
    target: wgpu::Texture,
    staging: wgpu::Buffer,
    stride: u32,
    width: u32,
    height: u32,
}

impl HeadlessFrameCapturer {
    pub(crate) fn try_new() -> Option<Self> {
        Self::try_new_with_size(SCREENSHOT_WIDTH, SCREENSHOT_HEIGHT)
    }

    pub(crate) fn try_new_with_size(width: u32, height: u32) -> Option<Self> {
        let width = width.max(16);
        let height = height.max(16);
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::LowPower,
            compatible_surface: None,
            force_fallback_adapter: false,
        }))?;
        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("ogw-headless-device"),
                ..Default::default()
            },
            None,
        ))
        .ok()?;

        let format = wgpu::TextureFormat::Rgba8UnormSrgb;
        let compositor = SceneCompositor::new(&device, &queue, format);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("ogw-headless-screenshot-rt"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let stride = (width * 4).div_ceil(align) * align;
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("ogw-headless-screenshot-staging"),
            size: u64::from(stride) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        Some(Self {
            device,
            queue,
            compositor,
            target,
            staging,
            stride,
            width,
            height,
        })
    }

    pub(crate) fn refresh_thumbnail(&self, player: &mut VnPlayerCore) {
        player.refresh_gpu_thumbnail(&self.device, &self.queue, &self.compositor);
    }

    pub(crate) fn capture_rgba(
        &mut self,
        player: &mut VnPlayerCore,
    ) -> Option<(u32, u32, Vec<u8>)> {
        let view = self
            .target
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-headless-screenshot-encoder"),
            });
        player.render_scene(
            &self.device,
            &self.queue,
            &mut encoder,
            &view,
            &mut self.compositor,
            self.width,
            self.height,
            0.0,
        );
        encoder.copy_texture_to_buffer(
            self.target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &self.staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(self.stride),
                    rows_per_image: None,
                },
            },
            self.target.size(),
        );
        self.queue.submit(std::iter::once(encoder.finish()));

        let slice = self.staging.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        self.device.poll(wgpu::Maintain::Wait);
        if rx.recv().ok()?.is_err() {
            return None;
        }
        let mapped = slice.get_mapped_range();
        let row_bytes = (self.width * 4) as usize;
        let mut rgba = Vec::with_capacity(row_bytes * self.height as usize);
        for row in mapped.chunks_exact(self.stride as usize) {
            rgba.extend_from_slice(&row[..row_bytes]);
        }
        drop(mapped);
        self.staging.unmap();
        Some((self.width, self.height, rgba))
    }

    pub(crate) fn capture_png(&mut self, player: &mut VnPlayerCore) -> Option<Vec<u8>> {
        let (width, height, rgba) = self.capture_rgba(player)?;
        ogw_gfx::encode_png_rgba(width, height, &rgba).ok()
    }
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

fn run_pixel_qa_on_frame(
    player: &VnPlayerCore,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Vec<VisualQaFlag> {
    let ctx = frame_qa_context_from_player(player);
    let mut flags = analyze_rendered_frame(width, height, rgba, &ctx);
    let mut active_hits = Vec::new();
    if matches!(
        player.runtime.block(),
        RuntimeBlock::Choice
            | RuntimeBlock::OisChoice
            | RuntimeBlock::MapSelect
            | RuntimeBlock::AaaChoice
    ) {
        active_hits.extend_from_slice(&player.choice_hit_rects);
    }
    if player.runtime.backlog_open {
        active_hits.extend_from_slice(&player.backlog_hit_rects);
    }
    flags.extend(lint_ui_layout(&[], &active_hits));
    flags
}

fn record_pixel_qa_flags(
    player: &VnPlayerCore,
    flags: Vec<VisualQaFlag>,
    png_bytes: &[u8],
    config: &AuditConfig,
    screenshot_dir: Option<&Path>,
    buckets: &mut BTreeMap<String, BugFinding>,
) {
    if flags.is_empty() {
        return;
    }
    let vm = player.runtime.vm().state();
    let host = player.runtime.host();
    let disc_id = host.disc_id().to_string();
    let generation = format!("{:?}", host.generation());
    let game_title = player
        .runtime
        .disc_slots()
        .get(player.runtime.active_disc_index())
        .and_then(|s| s.title.clone())
        .or_else(|| ogw_engine::lookup_known_game(&disc_id).map(|g| g.title.to_string()));
    let script_id = vm.script_id;
    let script_stem = host
        .resolved_scripts()
        .get(script_id)
        .map(|r| r.stem.clone())
        .unwrap_or_else(|| format!("script_{script_id}"));
    let loc = FindingLocation {
        script_id,
        script_stem: script_stem.clone(),
        pc: vm.pc,
        choice_path: Vec::new(),
    };

    for flag in flags {
        let severity = match flag.severity {
            VisualQaSeverity::Error => AuditSeverity::Error,
            VisualQaSeverity::Warn => AuditSeverity::Warn,
            VisualQaSeverity::Info => AuditSeverity::Info,
        };
        if severity < config.min_severity {
            continue;
        }
        if !config.include_codes.is_empty()
            && !config
                .include_codes
                .iter()
                .any(|c| c.eq_ignore_ascii_case(&flag.code))
        {
            continue;
        }
        if config
            .exclude_codes
            .iter()
            .any(|c| c.eq_ignore_ascii_case(&flag.code))
        {
            continue;
        }
        let category = if flag.code.starts_with("pixel_") {
            DiagnosticCategory::Render
        } else {
            DiagnosticCategory::Asset
        };
        let sanitized = sanitize_for_issue(&flag.message);
        let signature = sanitize_for_issue(&flag.code);
        let bug_key = compute_bug_key(&disc_id, category, &flag.code, &signature);

        if let Some(existing) = buckets.get_mut(&bug_key) {
            existing.occurrences += 1;
            if severity > existing.severity {
                existing.severity = severity;
            }
            if !existing.affected_scripts.contains(&script_stem) {
                existing.affected_scripts.push(script_stem.clone());
            }
            if existing.samples.len() < 5 && !existing.samples.contains(&loc) {
                existing.samples.push(loc.clone());
            }
            if existing.sample_messages.len() < 5 && !existing.sample_messages.contains(&sanitized)
            {
                existing.sample_messages.push(sanitized);
            }
            continue;
        }

        let screenshot_path = screenshot_dir.and_then(|dir| {
            std::fs::create_dir_all(dir).ok()?;
            let fname = screenshot_filename(&disc_id, &bug_key);
            std::fs::write(dir.join(&fname), png_bytes).ok()?;
            Some(format!("screenshots/{fname}"))
        });

        let repro_command = format!(
            "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script {script_stem} --steps 200 --trace-vm"
        );
        buckets.insert(
            bug_key.clone(),
            BugFinding {
                bug_key,
                disc_id: disc_id.clone(),
                game_title: game_title.clone(),
                generation: generation.clone(),
                severity,
                confidence: classify_confidence(severity, &flag.code),
                category,
                code: flag.code.clone(),
                title: format!("[PixelQA][{disc_id}] {}", flag.code),
                summary: sanitized.clone(),
                normalized_signature: signature,
                occurrences: 1,
                affected_scripts: vec![script_stem.clone()],
                samples: vec![loc.clone()],
                sample_messages: vec![sanitized],
                sample_trace: player.clean_vm_trace_tail(8),
                screenshot_path,
                screenshot_url: None,
                repro_command,
            },
        );
    }
}

pub fn cmd_audit(args: AuditArgs) -> Result<(), Box<dyn std::error::Error>> {
    let discovered = discover_game_sources(&args.path)?;
    if discovered.sources.is_empty() {
        return Err(format!(
            "no playable .iso or extracted UMD directories found in {}",
            args.path.display()
        )
        .into());
    }

    let config = AuditConfig {
        script_filter: args.script.clone(),
        max_scripts: if args.all_scripts {
            None
        } else {
            Some(args.max_scripts.max(1))
        },
        steps_per_script: args.steps.max(1),
        branch_choices: !args.no_branch_choices,
        max_branches_per_script: args.max_branches.max(1),
        min_severity: parse_severity(&args.min_severity),
        include_codes: args.include_codes.clone(),
        exclude_codes: args.exclude_codes.clone(),
        ..AuditConfig::default()
    };

    std::fs::create_dir_all(&args.out_dir)?;
    let screenshot_dir = (!args.no_screenshots).then(|| args.out_dir.join("screenshots"));
    let loaded_decisions = match &args.ignore_decisions {
        Some(path) => Some(TriageDecisionSet::load_from_path(path)?),
        None => None,
    };

    let mut capturer = if screenshot_dir.is_some() || args.pixel_qa {
        let cap = HeadlessFrameCapturer::try_new();
        if cap.is_none() {
            eprintln!("note: headless GPU adapter unavailable; falling back to software thumbnails for screenshots.");
        }
        cap
    } else {
        None
    };

    println!(
        "=== OpenGuyzware Automated Bug Audit ({} game(s)) ===",
        discovered.sources.len()
    );
    if !discovered.skipped_archives.is_empty() {
        println!(
            "Skipping {} compressed archive(s) (extract to .iso to audit): {}",
            discovered.skipped_archives.len(),
            discovered.skipped_archives.join(", ")
        );
    }

    let tmp_save_root = std::env::temp_dir().join(format!(
        "ogw_audit_saves_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));

    let mut games = Vec::new();
    let mut load_errors = Vec::new();

    for source in &discovered.sources {
        let label = source
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("disc")
            .to_string();
        print!("Auditing {label} ... ");
        let _ = std::io::stdout().flush();

        let mount = match MultiDiscMount::open_discs(
            std::slice::from_ref(source),
            &args.override_dirs,
            true,
        ) {
            Ok(m) => m,
            Err(err) => {
                println!("LOAD ERROR: {err}");
                load_errors.push(format!("{label}: {err}"));
                continue;
            }
        };
        let diag_cfg = DiagnosticConfig {
            min_level: DiagnosticSeverity::Warn,
            ring_capacity: 512,
            trace_vm: false,
            log_file: None,
            stderr_mirror: false,
            jsonl_format: false,
        };
        let mut player = match VnPlayerCore::open_with_diagnostics(
            mount,
            config.script_filter.as_deref(),
            Some(&tmp_save_root),
            false,
            diag_cfg,
        ) {
            Ok(p) => p,
            Err(err) => {
                println!("OPEN ERROR: {err}");
                load_errors.push(format!("{label}: {err}"));
                continue;
            }
        };
        player.settings.modern_ui = args.ui_mode.is_modern();
        apply_cli_ui_upscale_args(
            &mut player,
            args.ui_upscale,
            args.ui_upscale_scale,
            args.no_loose_hd_packs,
        );
        apply_cli_scene_sharpen_args(&mut player, args.scene_sharpen, args.scene_sharpen_strength);

        // Reset compositor texture cache between distinct discs so texture keys don't collide.
        if let Some(ref mut cap) = capturer {
            cap.compositor.clear_texture_cache();
        }

        let mut pixel_qa_buckets: BTreeMap<String, BugFinding> = BTreeMap::new();
        let mut pixel_qa_frames_checked = 0usize;
        let mut report = if let Some(ref mut cap) = capturer {
            let pixel_qa = args.pixel_qa;
            let cfg_ref = &config;
            let sdir_ref = screenshot_dir.as_deref();
            let qa_buckets_ref = &mut pixel_qa_buckets;
            let frames_checked_ref = &mut pixel_qa_frames_checked;
            let mut cb = |p: &mut VnPlayerCore| {
                let (w, h, rgba) = cap.capture_rgba(p)?;
                let png = ogw_gfx::encode_png_rgba(w, h, &rgba).ok()?;
                if pixel_qa {
                    *frames_checked_ref += 1;
                    let flags = run_pixel_qa_on_frame(p, w, h, &rgba);
                    record_pixel_qa_flags(p, flags, &png, cfg_ref, sdir_ref, qa_buckets_ref);
                }
                Some(png)
            };
            run_game_audit_player(
                &mut player,
                &config,
                &label,
                screenshot_dir.as_deref(),
                Some(&mut cb),
            )
        } else {
            run_game_audit_player(
                &mut player,
                &config,
                &label,
                screenshot_dir.as_deref(),
                None,
            )
        };

        // If --pixel-qa was requested and zero audit screenshots fired, inspect one live frame.
        if args.pixel_qa && pixel_qa_frames_checked == 0 {
            if let Some(ref mut cap) = capturer {
                if let Some((w, h, rgba)) = cap.capture_rgba(&mut player) {
                    if let Ok(png) = ogw_gfx::encode_png_rgba(w, h, &rgba) {
                        let flags = run_pixel_qa_on_frame(&player, w, h, &rgba);
                        record_pixel_qa_flags(
                            &player,
                            flags,
                            &png,
                            &config,
                            screenshot_dir.as_deref(),
                            &mut pixel_qa_buckets,
                        );
                    }
                }
            }
        }
        if !pixel_qa_buckets.is_empty() {
            let mut existing_keys: BTreeSet<String> =
                report.findings.iter().map(|f| f.bug_key.clone()).collect();
            for mut finding in pixel_qa_buckets.into_values() {
                finding.affected_scripts.sort();
                if existing_keys.insert(finding.bug_key.clone()) {
                    report.findings.push(finding);
                }
            }
            report.findings.sort_by(|a, b| {
                b.severity
                    .cmp(&a.severity)
                    .then_with(|| b.confidence.cmp(&a.confidence))
                    .then_with(|| b.occurrences.cmp(&a.occurrences))
                    .then_with(|| a.code.cmp(&b.code))
                    .then_with(|| a.bug_key.cmp(&b.bug_key))
            });
        }

        let errs = report
            .findings
            .iter()
            .filter(|f| f.severity == AuditSeverity::Error)
            .count();
        let warns = report
            .findings
            .iter()
            .filter(|f| f.severity == AuditSeverity::Warn)
            .count();
        let shots = report
            .findings
            .iter()
            .filter(|f| f.screenshot_path.is_some())
            .count();
        println!(
            "{} ({}) — {}/{} scripts, {} yields, {} finding(s) ({errs}E/{warns}W, {shots} screenshots) in {} ms",
            report.disc_id,
            report.generation,
            report.scripts_crawled,
            report.scripts_total,
            report.total_yields,
            report.findings.len(),
            report.duration_ms
        );
        games.push(report);
    }

    let _ = std::fs::remove_dir_all(&tmp_save_root);

    let raw_batch =
        AuditBatchReport::from_games(config, games, discovered.skipped_archives, load_errors);
    let batch = match loaded_decisions.as_ref() {
        Some(decisions) => filter_report_by_decisions(&raw_batch, decisions, false),
        None => raw_batch,
    };

    let json_path = args.out_dir.join("audit-report.json");
    let md_path = args.out_dir.join("audit-report.md");
    std::fs::write(&json_path, serde_json::to_vec_pretty(&batch)?)?;
    std::fs::write(&md_path, format_batch_markdown(&batch))?;

    let mut review_html_path = None;
    let mut fix_queue_path = None;
    if args.review_html {
        let default_decisions = TriageDecisionSet::default();
        let active_decisions = loaded_decisions.as_ref().unwrap_or(&default_decisions);
        let input = ReviewDashboardInput {
            audit_report: Some(&batch),
            pixel_qa_findings: &[],
            human_flags: &[],
            diff_report: None,
            decisions: active_decisions,
            title: "OpenGuyzware Audit Review",
            audit_image_prefix: "",
            diff_image_prefix: "",
        };
        let html_p = args.out_dir.join("review.html");
        let queue_p = args.out_dir.join("fix-queue.md");
        std::fs::write(&html_p, render_review_dashboard_html(&input))?;
        std::fs::write(&queue_p, format_fix_queue_markdown(&input))?;
        review_html_path = Some(html_p);
        fix_queue_path = Some(queue_p);
    }

    println!();
    print_console_triage(&batch);
    println!("Local triage report written to:");
    println!("  JSON     : {}", json_path.display());
    println!("  Markdown : {}", md_path.display());
    if let Some(ref html_p) = review_html_path {
        println!("  HTML     : {}", html_p.display());
    }
    if let Some(ref queue_p) = fix_queue_path {
        println!("  Queue    : {}", queue_p.display());
    }
    if let Some(ref sdir) = screenshot_dir {
        if sdir.is_dir() {
            println!("  Pictures : {}", sdir.display());
        }
    }

    if args.file_issues {
        println!();
        let findings: Vec<BugFinding> = batch.all_findings().cloned().collect();
        sync_findings_to_github(&findings, &args.out_dir, !args.no_screenshots, &args.gh)?;
    } else if batch.total_findings > 0 {
        println!();
        println!(
            "Tip: preview GitHub issues with:\n  cargo run --release -p ogw-cli -- file-issues {} --dry-run",
            json_path.display()
        );
    }

    Ok(())
}

pub fn cmd_file_issues(args: FileIssuesArgs) -> Result<(), Box<dyn std::error::Error>> {
    if args.confirmed_only && args.decisions.is_none() {
        return Err("--confirmed-only requires --decisions <triage-decisions.json>".into());
    }
    let raw = std::fs::read_to_string(&args.report)?;
    let batch: AuditBatchReport = serde_json::from_str(&raw)?;
    let base_dir = args
        .report
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut findings: Vec<BugFinding> = batch.all_findings().cloned().collect();
    if let Some(ref decisions_path) = args.decisions {
        let decisions = TriageDecisionSet::load_from_path(decisions_path)?;
        let before = findings.len();
        findings = filter_findings_by_decisions(&findings, &decisions, args.confirmed_only);
        println!(
            "Applied triage decisions from {}: kept {}/{before} finding(s){}",
            decisions_path.display(),
            findings.len(),
            if args.confirmed_only {
                " (confirmed_fix only)"
            } else {
                ""
            }
        );
    }
    if findings.is_empty() {
        println!("No findings in {}. Nothing to file.", args.report.display());
        return Ok(());
    }
    sync_findings_to_github(&findings, base_dir, !args.no_screenshots, &args.gh)
}

fn print_console_triage(batch: &AuditBatchReport) {
    println!(
        "Summary: {} game(s), {} unique finding(s) ({} errors, {} warnings, {} high-confidence)",
        batch.games.len(),
        batch.total_findings,
        batch.error_findings,
        batch.warning_findings,
        batch.high_confidence_findings
    );
    for g in &batch.games {
        for f in &g.findings {
            let shot = if f.screenshot_path.is_some() {
                " [img]"
            } else {
                ""
            };
            println!(
                "  [{:?}/{:?}] {} {} ({}×) — {}{shot}",
                f.severity, f.confidence, f.disc_id, f.code, f.occurrences, f.summary
            );
        }
    }
}

#[derive(Debug, Deserialize)]
struct GhIssueJson {
    number: u64,
    title: String,
    #[serde(default)]
    body: String,
    state: String,
}

#[derive(Debug, Deserialize)]
struct GhLabelJson {
    name: String,
}

#[derive(Debug, Deserialize)]
struct GhReleaseAssetsJson {
    #[serde(default)]
    assets: Vec<GhReleaseAsset>,
}

#[derive(Debug, Deserialize)]
struct GhReleaseAsset {
    name: String,
    url: String,
}

fn sync_findings_to_github(
    findings: &[BugFinding],
    report_base_dir: &Path,
    attach_screenshots: bool,
    gh: &GitHubSyncArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    let repo = resolve_github_repo(gh.repo.as_deref())?;
    println!(
        "=== GitHub Issue Sync ({repo}{}) ===",
        if gh.dry_run { " — DRY RUN" } else { "" }
    );

    let existing = fetch_existing_issues(&repo)?;
    let labels = if gh.labels.is_empty() {
        vec!["bug".to_string(), "automated-audit".to_string()]
    } else {
        gh.labels.clone()
    };

    let sync_opts = IssueSyncOptions {
        min_severity: parse_severity(&gh.issue_min_severity),
        min_confidence: if gh.include_low_confidence {
            FindingConfidence::Low
        } else {
            FindingConfidence::Medium
        },
        max_issues: gh.max_issues,
        refile_closed: gh.refile_closed,
        labels: labels.clone(),
    };

    let plan = plan_issue_sync(findings, &existing, &sync_opts);

    let to_create_count = plan
        .iter()
        .filter(|p| matches!(p.decision, IssueSyncDecision::Create { .. }))
        .count();
    let mut active_labels = labels;
    if !gh.dry_run && to_create_count > 0 {
        active_labels = ensure_github_labels(&repo, &active_labels);
    }

    let mut release_ready = false;
    let mut created = 0usize;
    let mut skipped_dup = 0usize;
    let mut skipped_filtered = 0usize;
    let mut skipped_capped = 0usize;

    for action in &plan {
        match &action.decision {
            IssueSyncDecision::SkipDuplicate {
                issue_number,
                state,
            } => {
                skipped_dup += 1;
                println!(
                    "  [SKIP duplicate] {} {} (key {}) -> already #{issue_number} ({state})",
                    action.disc_id, action.code, action.bug_key
                );
            }
            IssueSyncDecision::SkipFiltered { reason } => {
                skipped_filtered += 1;
                println!(
                    "  [SKIP filtered]  {} {} (key {}) -> {reason}",
                    action.disc_id, action.code, action.bug_key
                );
            }
            IssueSyncDecision::SkipCapped => {
                skipped_capped += 1;
                println!(
                    "  [SKIP capped]    {} {} (key {}) -> reached --max-issues {}",
                    action.disc_id, action.code, action.bug_key, gh.max_issues
                );
            }
            IssueSyncDecision::Create {
                title,
                body,
                labels: planned_labels,
            } => {
                let local_png = attach_screenshots
                    .then(|| {
                        action
                            .screenshot_path
                            .as_ref()
                            .map(|rel| report_base_dir.join(rel))
                    })
                    .flatten()
                    .filter(|p| p.is_file());

                if gh.dry_run {
                    created += 1;
                    println!("  [DRY-RUN create] {title}");
                    println!("    labels : {}", planned_labels.join(", "));
                    if let Some(ref png) = local_png {
                        println!(
                            "    image  : would upload {} to release '{}'",
                            png.file_name().unwrap_or_default().to_string_lossy(),
                            gh.screenshot_release_tag
                        );
                    }
                    continue;
                }

                let mut final_body = body.clone();
                if let Some(ref png) = local_png {
                    if !release_ready {
                        if let Err(err) =
                            ensure_screenshot_release(&repo, &gh.screenshot_release_tag)
                        {
                            eprintln!(
                                "  warning: could not prepare screenshot release '{}': {err}",
                                gh.screenshot_release_tag
                            );
                        } else {
                            release_ready = true;
                        }
                    }
                    if release_ready {
                        match upload_screenshot_asset(&repo, &gh.screenshot_release_tag, png) {
                            Ok(url) => {
                                // Rebuild body with the embedded screenshot URL, preserving any trailing regression note.
                                let note_tail = body
                                    .find("\n> Note: Previously tracked in closed issue #")
                                    .map(|i| &body[i..]);
                                final_body = format_finding_issue_body_with_image(
                                    &action.finding,
                                    Some(&url),
                                );
                                if let Some(tail) = note_tail {
                                    final_body.push_str(tail);
                                }
                            }
                            Err(err) => {
                                eprintln!(
                                    "  warning: screenshot upload failed for {}: {err}",
                                    png.display()
                                );
                            }
                        }
                    }
                }

                let url = create_github_issue(&repo, title, &final_body, &active_labels)?;
                created += 1;
                println!("  [CREATED] {title} -> {url}");
            }
        }
    }

    println!(
        "GitHub sync done: {} {}, {} duplicates skipped, {} filtered, {} capped",
        created,
        if gh.dry_run {
            "would be created"
        } else {
            "created"
        },
        skipped_dup,
        skipped_filtered,
        skipped_capped
    );
    Ok(())
}

fn resolve_github_repo(explicit: Option<&str>) -> Result<String, Box<dyn std::error::Error>> {
    if let Some(repo) = explicit {
        return Ok(repo.to_string());
    }
    let out = Command::new("gh")
        .args([
            "repo",
            "view",
            "--json",
            "nameWithOwner",
            "--jq",
            ".nameWithOwner",
        ])
        .output()
        .map_err(|e| format!("failed to run `gh` CLI (is GitHub CLI installed?): {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "failed to detect GitHub repo via `gh repo view` (pass --repo OWNER/REPO): {}",
            stderr.trim()
        )
        .into());
    }
    let repo = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if repo.is_empty() {
        return Err("could not determine GitHub repository; pass --repo OWNER/REPO".into());
    }
    Ok(repo)
}

fn fetch_existing_issues(repo: &str) -> Result<Vec<ExistingIssue>, Box<dyn std::error::Error>> {
    let out = Command::new("gh")
        .args([
            "issue",
            "list",
            "--repo",
            repo,
            "--state",
            "all",
            "--limit",
            "500",
            "--json",
            "number,title,body,state",
        ])
        .output()
        .map_err(|e| format!("failed to execute `gh issue list`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh issue list` failed: {}", stderr.trim()).into());
    }
    let raw: Vec<GhIssueJson> = serde_json::from_slice(&out.stdout)?;
    Ok(raw
        .into_iter()
        .map(|i| ExistingIssue {
            number: i.number,
            title: i.title,
            state: i.state,
            bug_key: extract_bug_key_from_issue_body(&i.body).map(ToOwned::to_owned),
        })
        .collect())
}

fn ensure_github_labels(repo: &str, desired: &[String]) -> Vec<String> {
    let mut existing = BTreeSet::new();
    if let Ok(out) = Command::new("gh")
        .args([
            "label", "list", "--repo", repo, "--limit", "200", "--json", "name",
        ])
        .output()
    {
        if out.status.success() {
            if let Ok(list) = serde_json::from_slice::<Vec<GhLabelJson>>(&out.stdout) {
                for l in list {
                    existing.insert(l.name.to_ascii_lowercase());
                }
            }
        }
    }

    let mut usable = Vec::new();
    for label in desired {
        if existing.contains(&label.to_ascii_lowercase()) {
            usable.push(label.clone());
            continue;
        }
        let status = Command::new("gh")
            .args([
                "label",
                "create",
                label,
                "--repo",
                repo,
                "--color",
                "5319E7",
                "--description",
                "Filed automatically by ogw-cli audit",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        if status.is_ok_and(|s| s.success()) {
            existing.insert(label.to_ascii_lowercase());
            usable.push(label.clone());
        }
    }
    usable
}

fn ensure_screenshot_release(repo: &str, tag: &str) -> Result<(), Box<dyn std::error::Error>> {
    let check = Command::new("gh")
        .args(["release", "view", tag, "--repo", repo])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if check.success() {
        return Ok(());
    }
    let out = Command::new("gh")
        .args([
            "release",
            "create",
            tag,
            "--repo",
            repo,
            "--prerelease",
            "--latest=false",
            "--title",
            "Audit Screenshots",
            "--notes",
            "Automated screenshot attachments for OpenGuyzware bug audit issues.",
        ])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh release create {tag}` failed: {}", stderr.trim()).into());
    }
    Ok(())
}

fn upload_screenshot_asset(
    repo: &str,
    tag: &str,
    png_path: &Path,
) -> Result<String, Box<dyn std::error::Error>> {
    let file_name = png_path
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or("invalid screenshot filename")?;
    let out = Command::new("gh")
        .args([
            "release",
            "upload",
            tag,
            &png_path.to_string_lossy(),
            "--repo",
            repo,
            "--clobber",
        ])
        .output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh release upload` failed: {}", stderr.trim()).into());
    }

    // Query exact asset download URL from GitHub, falling back to the standard release download URL.
    if let Ok(view) = Command::new("gh")
        .args(["release", "view", tag, "--repo", repo, "--json", "assets"])
        .output()
    {
        if view.status.success() {
            if let Ok(parsed) = serde_json::from_slice::<GhReleaseAssetsJson>(&view.stdout) {
                if let Some(asset) = parsed.assets.into_iter().find(|a| a.name == file_name) {
                    return Ok(asset.url);
                }
            }
        }
    }

    Ok(format!(
        "https://github.com/{repo}/releases/download/{tag}/{file_name}"
    ))
}

fn create_github_issue(
    repo: &str,
    title: &str,
    body: &str,
    labels: &[String],
) -> Result<String, Box<dyn std::error::Error>> {
    let mut cmd = Command::new("gh");
    cmd.args([
        "issue",
        "create",
        "--repo",
        repo,
        "--title",
        title,
        "--body-file",
        "-",
    ]);
    for label in labels {
        cmd.args(["--label", label]);
    }
    cmd.stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = cmd.spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(body.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh issue create` failed: {}", stderr.trim()).into());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use clap::Parser;

    #[test]
    fn parses_audit_and_file_issues_cli_flags() {
        let cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "audit",
            "roms",
            "--all-scripts",
            "--steps",
            "100",
            "--pixel-qa",
            "--review-html",
            "--ignore-decisions",
            "triage.json",
            "--file-issues",
            "--dry-run",
            "--max-issues",
            "5",
            "--screenshot-release-tag",
            "audit-shots",
        ])
        .unwrap();
        match cli.command {
            crate::Commands::Audit(args) => {
                assert!(args.all_scripts);
                assert_eq!(args.steps, 100);
                assert!(args.pixel_qa);
                assert!(args.review_html);
                assert_eq!(
                    args.ignore_decisions.as_deref(),
                    Some(std::path::Path::new("triage.json"))
                );
                assert!(args.file_issues);
                assert!(args.gh.dry_run);
                assert_eq!(args.gh.max_issues, 5);
                assert_eq!(args.gh.screenshot_release_tag, "audit-shots");
            }
            _ => panic!("expected Audit subcommand"),
        }

        let cli2 = crate::Cli::try_parse_from([
            "ogw-cli",
            "file-issues",
            "diagnostics/audit/audit-report.json",
            "--dry-run",
            "--include-low-confidence",
            "--no-screenshots",
            "--decisions",
            "triage-decisions.json",
            "--confirmed-only",
        ])
        .unwrap();
        match cli2.command {
            crate::Commands::FileIssues(args) => {
                assert!(args.gh.dry_run);
                assert!(args.gh.include_low_confidence);
                assert!(args.no_screenshots);
                assert_eq!(
                    args.decisions.as_deref(),
                    Some(std::path::Path::new("triage-decisions.json"))
                );
                assert!(args.confirmed_only);
            }
            _ => panic!("expected FileIssues subcommand"),
        }

        // --confirmed-only without --decisions must return a clear error.
        let err = super::cmd_file_issues(super::FileIssuesArgs {
            report: std::path::PathBuf::from("nonexistent.json"),
            no_screenshots: false,
            decisions: None,
            confirmed_only: true,
            gh: super::GitHubSyncArgs {
                dry_run: true,
                repo: None,
                max_issues: 5,
                issue_min_severity: "warn".to_string(),
                include_low_confidence: false,
                refile_closed: false,
                labels: Vec::new(),
                screenshot_release_tag: "audit-screenshots".to_string(),
            },
        })
        .unwrap_err();
        assert!(err.to_string().contains("--decisions"));
    }

    #[test]
    fn parses_audit_ui_mode_defaults_to_legacy_and_accepts_modern() {
        use crate::capture_cmd::CliUiMode;

        let default_cli = crate::Cli::try_parse_from(["ogw-cli", "audit", "roms"]).unwrap();
        let crate::Commands::Audit(default_args) = default_cli.command else {
            panic!("expected Audit subcommand");
        };
        assert_eq!(default_args.ui_mode, CliUiMode::Legacy);
        assert!(!default_args.ui_mode.is_modern());

        let legacy_cli =
            crate::Cli::try_parse_from(["ogw-cli", "audit", "roms", "--ui-mode", "legacy"])
                .unwrap();
        let crate::Commands::Audit(legacy_args) = legacy_cli.command else {
            panic!("expected Audit subcommand");
        };
        assert_eq!(legacy_args.ui_mode, CliUiMode::Legacy);
        assert!(!legacy_args.ui_mode.is_modern());

        let modern_cli =
            crate::Cli::try_parse_from(["ogw-cli", "audit", "roms", "--ui-mode", "modern"])
                .unwrap();
        let crate::Commands::Audit(modern_args) = modern_cli.command else {
            panic!("expected Audit subcommand");
        };
        assert_eq!(modern_args.ui_mode, CliUiMode::Modern);
        assert!(modern_args.ui_mode.is_modern());

        assert!(
            crate::Cli::try_parse_from(["ogw-cli", "audit", "roms", "--ui-mode", "invalid"])
                .is_err()
        );
    }

    #[test]
    fn parses_audit_ui_upscale_and_override_flags() {
        use std::path::PathBuf;

        use crate::capture_cmd::CliUiUpscaleMethod;

        let default_cli = crate::Cli::try_parse_from(["ogw-cli", "audit", "roms"]).unwrap();
        let crate::Commands::Audit(default_args) = default_cli.command else {
            panic!("expected Audit subcommand");
        };
        assert!(default_args.override_dirs.is_empty());
        assert_eq!(default_args.ui_upscale, None);
        assert_eq!(default_args.ui_upscale_scale, None);
        assert!(!default_args.no_loose_hd_packs);

        let cli = crate::Cli::try_parse_from([
            "ogw-cli",
            "audit",
            "roms",
            "--override-dir",
            "mods/base",
            "--override-dir",
            "mods/hd",
            "--ui-upscale",
            "hd-pack",
            "--ui-upscale-scale",
            "4",
            "--no-loose-hd-packs",
        ])
        .unwrap();
        let crate::Commands::Audit(args) = cli.command else {
            panic!("expected Audit subcommand");
        };
        assert_eq!(
            args.override_dirs,
            vec![PathBuf::from("mods/base"), PathBuf::from("mods/hd")]
        );
        assert_eq!(args.ui_upscale, Some(CliUiUpscaleMethod::HdPack));
        assert_eq!(args.ui_upscale_scale, Some(4));
        assert!(args.no_loose_hd_packs);

        assert!(crate::Cli::try_parse_from([
            "ogw-cli",
            "audit",
            "roms",
            "--ui-upscale",
            "invalid",
        ])
        .is_err());
    }

    #[test]
    fn parses_audit_scene_sharpen_flags() {
        use crate::capture_cmd::CliSceneSharpenFilter;

        assert_eq!(
            CliSceneSharpenFilter::Off.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::Off
        );
        assert_eq!(
            CliSceneSharpenFilter::Cas.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::Cas
        );
        assert_eq!(
            CliSceneSharpenFilter::AnimeCrisp.to_gfx(),
            ogw_gfx::SceneUpscaleFilter::AnimeCrisp
        );

        let default_cli = crate::Cli::try_parse_from(["ogw-cli", "audit", "roms"]).unwrap();
        let crate::Commands::Audit(default_args) = default_cli.command else {
            panic!("expected Audit subcommand");
        };
        assert_eq!(default_args.scene_sharpen, None);
        assert_eq!(default_args.scene_sharpen_strength, None);

        for (raw, expected) in [
            ("off", CliSceneSharpenFilter::Off),
            ("cas", CliSceneSharpenFilter::Cas),
            ("anime-crisp", CliSceneSharpenFilter::AnimeCrisp),
        ] {
            let cli = crate::Cli::try_parse_from([
                "ogw-cli",
                "audit",
                "roms",
                "--scene-sharpen",
                raw,
                "--scene-sharpen-strength",
                "0.6",
            ])
            .unwrap();
            let crate::Commands::Audit(args) = cli.command else {
                panic!("expected Audit subcommand");
            };
            assert_eq!(args.scene_sharpen, Some(expected));
            assert_eq!(args.scene_sharpen_strength, Some(0.6));
        }

        assert!(crate::Cli::try_parse_from([
            "ogw-cli",
            "audit",
            "roms",
            "--scene-sharpen",
            "invalid",
        ])
        .is_err());
    }
}
