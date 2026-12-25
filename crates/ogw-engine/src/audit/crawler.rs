use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};
use std::time::Instant;

use ogw_vfs::{is_extracted_umd_dir, MountedVfs};

use crate::{
    DiagnosticCategory, DiagnosticConfig, DiagnosticEvent, DiagnosticSeverity, FlowchartGraph,
    NullAudioBackend, PlayerOverlayMode, RuntimeBlock, SaveSnapshot, SceneRuntime, VmTraceEntry,
    VnPlayerCore,
};

use super::rules::{
    is_debug_menu_script, is_dev_test_loop_script, should_suppress_stub_event, FindingAccumulator,
};
use super::{AuditConfig, AuditSeverity, FindingLocation, GameAuditReport};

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

pub(super) trait AuditTarget {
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

pub(super) struct CrawlStats {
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
pub(super) fn crawl_script_with_branches<T: AuditTarget>(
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

pub(super) fn parse_offscreen_sprite_slot(message: &str) -> Option<u16> {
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
