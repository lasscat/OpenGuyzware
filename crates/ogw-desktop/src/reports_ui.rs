use std::collections::{HashMap, HashSet};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{SystemTime, UNIX_EPOCH};

use egui::{Color32, RichText, TextureId, Vec2};
use ogw_engine::{
    attach_reference_to_bundle, compose_side_by_side_comparison_png_labeled,
    default_human_flags_dir, delete_human_flag_bundle, extract_bug_key_from_issue_body,
    format_human_flag_issue_body, format_human_flag_issue_title, format_saved_timestamp,
    list_human_flag_bundles, load_human_flags_from_dir, normalize_reference_emulator_label,
    reference_emulator_header_label, render_review_dashboard_html, update_human_flag_bundle,
    HumanBugFlag, HumanFlagBundleRecord, HumanFlagCategory, HumanFlagSeverity,
    ReviewDashboardInput, ReviewStatus, TriageDecision, TriageDecisionSet,
};
use ogw_gfx::decode_png_rgba;
use serde::Deserialize;

const DEFAULT_GH_REPO: &str = "lasscat/OpenGuyzware";
const DEFAULT_RELEASE_TAG: &str = "audit-screenshots";

const ALL_REVIEW_STATUSES: [ReviewStatus; 5] = [
    ReviewStatus::Pending,
    ReviewStatus::ConfirmedFix,
    ReviewStatus::ApprovedFalsePositive,
    ReviewStatus::Deferred,
    ReviewStatus::VerifiedFixed,
];

const ALL_REFERENCE_EMULATORS: [&str; 3] = ["PPSSPP", "RPCS3", "Vita3K"];

/// Filter for companion emulator reference screenshots in the Bug Reports list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReferenceEmulatorFilter {
    #[default]
    All,
    AnyReference,
    Ppsspp,
    Rpcs3,
    Vita3k,
}

impl ReferenceEmulatorFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::AnyReference,
        Self::Ppsspp,
        Self::Rpcs3,
        Self::Vita3k,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::AnyReference => "Any",
            Self::Ppsspp => "PPSSPP",
            Self::Rpcs3 => "RPCS3",
            Self::Vita3k => "Vita3K",
        }
    }

    pub fn matches(self, record: &HumanFlagBundleRecord) -> bool {
        let emu = record_reference_emulator(record);
        match self {
            Self::All => true,
            Self::AnyReference => emu.is_some(),
            Self::Ppsspp => emu.is_some_and(|e| e.eq_ignore_ascii_case("PPSSPP")),
            Self::Rpcs3 => emu.is_some_and(|e| e.eq_ignore_ascii_case("RPCS3")),
            Self::Vita3k => emu.is_some_and(|e| e.eq_ignore_ascii_case("Vita3K")),
        }
    }
}

/// Returns the effective companion reference emulator label for a bundle record,
/// falling back to `"PPSSPP"` when a legacy `ppsspp.png` file is attached without
/// `reference_emulator` or `ppsspp_screenshot` metadata.
pub fn record_reference_emulator(record: &HumanFlagBundleRecord) -> Option<&str> {
    record
        .flag
        .effective_reference_emulator()
        .or_else(|| record.ppsspp_image_path.is_some().then_some("PPSSPP"))
}

/// Display mode for the screenshot inspector inside the Bug Reports window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReportImageView {
    #[default]
    SideBySide,
    Clean,
    Annotated,
    Reference,
    Wipe,
}

impl ReportImageView {
    pub fn label_for_emulator(self, emu: &str) -> String {
        match self {
            Self::SideBySide => "Side-by-Side".to_string(),
            Self::Clean => "Engine (Clean)".to_string(),
            Self::Annotated => "Annotated".to_string(),
            Self::Reference => format!("{emu} Ref"),
            Self::Wipe => "Wipe".to_string(),
        }
    }
}

/// Decoded report screenshot cache mapping file paths to registered `egui-wgpu` textures.
#[derive(Default)]
pub struct ReportTextureCache {
    entries: HashMap<PathBuf, (TextureId, wgpu::Texture, [u32; 2])>,
    failed: HashSet<PathBuf>,
    pending_free_ids: Vec<TextureId>,
}

impl ReportTextureCache {
    pub fn get_or_load<F>(&mut self, path: &Path, mut upload: F) -> Option<(TextureId, [u32; 2])>
    where
        F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
    {
        if let Some((id, _, dims)) = self.entries.get(path) {
            return Some((*id, *dims));
        }
        if self.failed.contains(path) {
            return None;
        }
        let Ok(bytes) = std::fs::read(path) else {
            self.failed.insert(path.to_path_buf());
            return None;
        };
        let Ok(img) = decode_png_rgba(&bytes) else {
            self.failed.insert(path.to_path_buf());
            return None;
        };
        let (tex, id) = upload(img.width, img.height, &img.rgba);
        let dims = [img.width, img.height];
        self.entries.insert(path.to_path_buf(), (id, tex, dims));
        Some((id, dims))
    }

    pub fn invalidate_path(&mut self, path: &Path) {
        self.failed.remove(path);
        if let Some((id, _, _)) = self.entries.remove(path) {
            self.pending_free_ids.push(id);
        }
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.failed.clear();
        for (_, (id, _, _)) in self.entries.drain() {
            self.pending_free_ids.push(id);
        }
    }

    pub fn drain_pending_free(&mut self) -> Vec<TextureId> {
        std::mem::take(&mut self.pending_free_ids)
    }
}

/// Request sent to the background `gh` CLI worker thread.
#[derive(Debug, Clone)]
pub struct GitHubIssueRequest {
    pub bundle_dir: PathBuf,
    pub flag: HumanBugFlag,
    pub repo: String,
    pub upload_screenshots: bool,
    pub screenshot_release_tag: String,
    pub dry_run: bool,
    pub screenshot_files: Vec<(String, PathBuf)>,
}

/// Result returned by the background `gh` CLI worker thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitHubIssueOutcome {
    Duplicate {
        number: u64,
        state: String,
        title: String,
        url: String,
    },
    DryRun {
        preview: String,
    },
    Created {
        url: String,
        title: String,
        body: String,
    },
}

/// Actions emitted by [`render_reports_window`] for the host application to handle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportsUiAction {
    JumpToScript {
        disc_id: String,
        script_id: usize,
        script_stem: String,
    },
    CaptureCompanionIntoReport {
        bundle_dir: PathBuf,
    },
}

/// Persistent UI, filter, editor draft, texture cache, and GitHub issue worker state
/// for the in-app Bug Reports viewer and editor window.
pub struct ReportsUiState {
    pub open: bool,
    pub flags_dir: PathBuf,
    pub records: Vec<HumanFlagBundleRecord>,
    pub selected_bundle: Option<String>,
    pub search_filter: String,
    pub status_filter: Option<ReviewStatus>,
    pub severity_filter: Option<HumanFlagSeverity>,
    pub reference_filter: ReferenceEmulatorFilter,
    draft_bundle: Option<String>,
    draft_title: String,
    draft_category: HumanFlagCategory,
    draft_severity: HumanFlagSeverity,
    draft_status: ReviewStatus,
    draft_reference_emulator: Option<String>,
    draft_note: String,
    draft_dirty: bool,
    pub image_view: ReportImageView,
    pub wipe_split: f32,
    pub textures: ReportTextureCache,
    confirm_delete_bundle: Option<String>,
    pub gh_panel_open: bool,
    pub gh_repo: String,
    pub gh_upload_screenshots: bool,
    pub gh_release_tag: String,
    gh_job: Option<Receiver<std::result::Result<GitHubIssueOutcome, String>>>,
    gh_job_bundle_dir: Option<PathBuf>,
    pub gh_last_output: Option<String>,
    pub status_message: String,

    // Cached filtered list indices, toolbar status counts, issue preview, and joined VM trace.
    records_rev: u64,
    filter_rev_cached: u64,
    filter_search_cached: String,
    filter_status_cached: Option<ReviewStatus>,
    filter_severity_cached: Option<HumanFlagSeverity>,
    filter_ref_cached: ReferenceEmulatorFilter,
    cached_filtered_indices: Vec<usize>,
    cached_counts: (usize, usize, usize, usize),
    draft_rev: u64,
    preview_cache_bundle: Option<String>,
    preview_cache_draft_rev: u64,
    cached_preview_title: String,
    cached_preview_body: String,
    cached_preview_combined: String,
    cached_screenshot_files: Vec<(String, PathBuf)>,
    cached_screenshot_names_str: String,
    cached_trace_bundle: Option<String>,
    cached_vm_trace_tail: String,
}

impl Default for ReportsUiState {
    fn default() -> Self {
        Self {
            open: false,
            flags_dir: default_human_flags_dir(),
            records: Vec::new(),
            selected_bundle: None,
            search_filter: String::new(),
            status_filter: None,
            severity_filter: None,
            reference_filter: ReferenceEmulatorFilter::All,
            draft_bundle: None,
            draft_title: String::new(),
            draft_category: HumanFlagCategory::Other,
            draft_severity: HumanFlagSeverity::Medium,
            draft_status: ReviewStatus::Pending,
            draft_reference_emulator: None,
            draft_note: String::new(),
            draft_dirty: false,
            image_view: ReportImageView::SideBySide,
            wipe_split: 0.5,
            textures: ReportTextureCache::default(),
            confirm_delete_bundle: None,
            gh_panel_open: false,
            gh_repo: DEFAULT_GH_REPO.to_string(),
            gh_upload_screenshots: true,
            gh_release_tag: DEFAULT_RELEASE_TAG.to_string(),
            gh_job: None,
            gh_job_bundle_dir: None,
            gh_last_output: None,
            status_message: String::new(),
            records_rev: 0,
            filter_rev_cached: u64::MAX,
            filter_search_cached: String::new(),
            filter_status_cached: None,
            filter_severity_cached: None,
            filter_ref_cached: ReferenceEmulatorFilter::All,
            cached_filtered_indices: Vec::new(),
            cached_counts: (0, 0, 0, 0),
            draft_rev: 0,
            preview_cache_bundle: None,
            preview_cache_draft_rev: 0,
            cached_preview_title: String::new(),
            cached_preview_body: String::new(),
            cached_preview_combined: String::new(),
            cached_screenshot_files: Vec::new(),
            cached_screenshot_names_str: String::new(),
            cached_trace_bundle: None,
            cached_vm_trace_tail: String::new(),
        }
    }
}

impl ReportsUiState {
    /// Opens the Bug Reports window and reloads all bundles from `self.flags_dir`.
    pub fn open_and_reload(&mut self) {
        self.open = true;
        self.reload();
    }

    /// Opens the Bug Reports window, reloads bundles, selects `bundle_name`, and loads its draft.
    pub fn open_select_bundle(&mut self, bundle_name: &str) {
        self.open = true;
        self.reload();
        if self.records.iter().any(|r| r.bundle_name == bundle_name) {
            self.selected_bundle = Some(bundle_name.to_string());
            self.confirm_delete_bundle = None;
            self.gh_last_output = None;
            self.sync_draft_from_selected(true);
        }
    }

    /// Reloads all flag bundles from disk, preserving selection when still present.
    pub fn reload(&mut self) {
        self.records = list_human_flag_bundles(&self.flags_dir);
        self.records_rev = self.records_rev.wrapping_add(1);
        self.recompute_counts();
        self.preview_cache_bundle = None;
        self.cached_trace_bundle = None;
        let still_present = self
            .selected_bundle
            .as_deref()
            .is_some_and(|name| self.records.iter().any(|r| r.bundle_name == name));
        if !still_present {
            self.selected_bundle = self.records.first().map(|r| r.bundle_name.clone());
            self.confirm_delete_bundle = None;
        }
        let bundle_changed = self.draft_bundle != self.selected_bundle;
        if bundle_changed || !self.draft_dirty {
            self.sync_draft_from_selected(true);
        }
    }

    fn recompute_counts(&mut self) {
        let total = self.records.len();
        let mut pending = 0usize;
        let mut confirmed = 0usize;
        let mut fixed = 0usize;
        for r in &self.records {
            match r.flag.status {
                ReviewStatus::Pending => pending += 1,
                ReviewStatus::ConfirmedFix => confirmed += 1,
                ReviewStatus::VerifiedFixed => fixed += 1,
                _ => {}
            }
        }
        self.cached_counts = (total, pending, confirmed, fixed);
    }

    fn ensure_filtered_cache(&mut self) {
        if self.filter_rev_cached == self.records_rev
            && self.filter_search_cached == self.search_filter
            && self.filter_status_cached == self.status_filter
            && self.filter_severity_cached == self.severity_filter
            && self.filter_ref_cached == self.reference_filter
        {
            return;
        }
        let q = self.search_filter.trim().to_ascii_lowercase();
        let status_filter = self.status_filter;
        let severity_filter = self.severity_filter;
        let reference_filter = self.reference_filter;
        self.cached_filtered_indices = self
            .records
            .iter()
            .enumerate()
            .filter(|(_, rec)| {
                if let Some(status) = status_filter {
                    if rec.flag.status != status {
                        return false;
                    }
                }
                if let Some(severity) = severity_filter {
                    if rec.flag.severity != severity {
                        return false;
                    }
                }
                if !reference_filter.matches(rec) {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let title_match = rec
                    .flag
                    .title
                    .as_deref()
                    .is_some_and(|t| t.to_ascii_lowercase().contains(&q));
                let emu_match = record_reference_emulator(rec)
                    .is_some_and(|e| e.to_ascii_lowercase().contains(&q));
                title_match
                    || emu_match
                    || rec.flag.disc_id.to_ascii_lowercase().contains(&q)
                    || rec.flag.script_stem.to_ascii_lowercase().contains(&q)
                    || rec.flag.bug_key.to_ascii_lowercase().contains(&q)
                    || rec.flag.note.to_ascii_lowercase().contains(&q)
                    || rec.flag.category.label().to_ascii_lowercase().contains(&q)
                    || rec.bundle_name.to_ascii_lowercase().contains(&q)
            })
            .map(|(idx, _)| idx)
            .collect();
        self.filter_rev_cached = self.records_rev;
        self.filter_search_cached.clear();
        self.filter_search_cached.push_str(&self.search_filter);
        self.filter_status_cached = status_filter;
        self.filter_severity_cached = severity_filter;
        self.filter_ref_cached = reference_filter;
    }

    /// Invalidates cached textures associated with all images inside `bundle_dir`.
    pub fn invalidate_bundle_textures(&mut self, bundle_dir: &Path) {
        self.textures.invalidate_path(&bundle_dir.join("clean.png"));
        self.textures
            .invalidate_path(&bundle_dir.join("annotated.png"));
        self.textures
            .invalidate_path(&bundle_dir.join("ppsspp.png"));
        self.textures
            .invalidate_path(&bundle_dir.join("compare.png"));
        if let Some(rec) = self.records.iter().find(|r| r.bundle_dir == bundle_dir) {
            for path in [
                &rec.clean_image_path,
                &rec.annotated_image_path,
                &rec.ppsspp_image_path,
                &rec.compare_image_path,
            ]
            .into_iter()
            .flatten()
            {
                self.textures.invalidate_path(path);
            }
        }
    }

    /// Returns `true` while a background `gh` CLI request is still running.
    pub fn has_active_job(&self) -> bool {
        self.gh_job.is_some()
    }

    /// Non-blockingly polls the background `gh` CLI worker and persists `github_issue_url`
    /// back into `flag.json` when an issue is created.
    pub fn poll_background_jobs(&mut self) {
        let Some(ref rx) = self.gh_job else {
            return;
        };
        let result = match rx.try_recv() {
            Ok(res) => res,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                Err("GitHub CLI worker stopped unexpectedly.".to_string())
            }
        };
        let target_bundle_dir = self.gh_job_bundle_dir.take();
        self.gh_job = None;

        match result {
            Ok(GitHubIssueOutcome::Duplicate {
                number,
                state,
                title,
                url,
            }) => {
                let msg = format!(
                    "Duplicate detected — issue #{number} ({state}) already tracks this bug_key.\nTitle: {title}\nURL: {url}"
                );
                self.gh_last_output = Some(msg);
                self.status_message = format!("Already filed as issue #{number} ({state}).");
            }
            Ok(GitHubIssueOutcome::DryRun { preview }) => {
                self.gh_last_output = Some(preview);
                self.status_message = "GitHub dry-run preview ready (no changes made).".to_string();
            }
            Ok(GitHubIssueOutcome::Created { url, title, body }) => {
                let mut persist_note = String::new();
                if let Some(dir) = target_bundle_dir {
                    if let Some(mut flag) = self
                        .records
                        .iter()
                        .find(|r| r.bundle_dir == dir)
                        .map(|r| r.flag.clone())
                    {
                        flag.github_issue_url = Some(url.clone());
                        if let Err(err) = update_human_flag_bundle(&dir, &mut flag) {
                            persist_note = format!(" (warning: failed to update flag.json: {err})");
                        } else {
                            self.reload();
                        }
                    }
                }
                self.gh_last_output = Some(format!(
                    "Created GitHub issue:\nURL: {url}\nTitle: {title}\n\n{body}"
                ));
                self.status_message = format!("GitHub issue created: {url}{persist_note}");
            }
            Err(err) => {
                self.gh_last_output = Some(format!("Error: {err}"));
                self.status_message = format!("GitHub action failed: {err}");
            }
        }
    }

    /// Synchronizes `diagnostics/review/triage-decisions.json` (relative to `flags_dir`'s parent)
    /// with the statuses and notes stored in `self.records` so `ogw-cli review` and
    /// `ogw-cli file-issues` stay aligned with edits performed inside `ogw-desktop`.
    pub fn sync_triage_decisions_file(&self) {
        let decisions_path = self.review_output_dir().join("triage-decisions.json");
        if self.records.is_empty() && !decisions_path.is_file() {
            return;
        }
        let mut set = TriageDecisionSet::load_from_path(&decisions_path).unwrap_or_default();
        for rec in &self.records {
            let updated_at = if rec.flag.updated_at_unix_secs > 0 {
                rec.flag.updated_at_unix_secs
            } else {
                rec.flag.created_at_unix_secs
            };
            set.upsert(TriageDecision {
                bug_key: rec.flag.bug_key.clone(),
                status: rec.flag.status,
                note: rec.flag.note.clone(),
                updated_at_unix_secs: updated_at,
            });
        }
        let _ = set.save_to_path(&decisions_path);
    }

    /// Exports an offline single-file `review.html` dashboard from current human flag bundles
    /// and triage decisions, saving it under `diagnostics/review/review.html`.
    pub fn export_review_html(&mut self) {
        let review_dir = self.review_output_dir();
        if let Err(err) = std::fs::create_dir_all(&review_dir) {
            self.status_message = format!("Failed to create review dir: {err}");
            return;
        }

        self.sync_triage_decisions_file();
        let decisions_path = review_dir.join("triage-decisions.json");
        let mut decisions = TriageDecisionSet::load_from_path(&decisions_path).unwrap_or_default();
        for rec in &self.records {
            let updated_at = if rec.flag.updated_at_unix_secs > 0 {
                rec.flag.updated_at_unix_secs
            } else {
                rec.flag.created_at_unix_secs
            };
            decisions.upsert(TriageDecision {
                bug_key: rec.flag.bug_key.clone(),
                status: rec.flag.status,
                note: rec.flag.note.clone(),
                updated_at_unix_secs: updated_at,
            });
        }

        let loaded_flags = load_human_flags_from_dir(&self.flags_dir, Some(&review_dir));
        let mut input = ReviewDashboardInput::new("OpenGuyzware — Human Bug Reports", &decisions);
        input.human_flags = &loaded_flags;
        let html = render_review_dashboard_html(&input);

        let html_path = review_dir.join("review.html");
        match std::fs::write(&html_path, html) {
            Ok(()) => {
                self.status_message = format!(
                    "Exported {} report(s) to {}",
                    loaded_flags.len(),
                    html_path.display()
                );
            }
            Err(err) => {
                self.status_message = format!("Failed to write review.html: {err}");
            }
        }
    }

    fn review_output_dir(&self) -> PathBuf {
        match self.flags_dir.parent() {
            Some(parent) if !parent.as_os_str().is_empty() => parent.join("review"),
            _ => PathBuf::from("diagnostics").join("review"),
        }
    }

    fn sync_draft_from_selected(&mut self, force: bool) {
        if !force && self.draft_dirty {
            return;
        }
        let rec = self
            .selected_bundle
            .as_deref()
            .and_then(|name| self.records.iter().find(|r| r.bundle_name == name));
        if let Some(record) = rec {
            self.draft_bundle = Some(record.bundle_name.clone());
            self.draft_title = record.flag.title.clone().unwrap_or_default();
            self.draft_category = record.flag.category;
            self.draft_severity = record.flag.severity;
            self.draft_status = record.flag.status;
            self.draft_reference_emulator =
                record_reference_emulator(record).and_then(normalize_reference_emulator_label);
            self.draft_note = record.flag.note.clone();
            self.draft_dirty = false;
        } else {
            self.draft_bundle = None;
            self.draft_title.clear();
            self.draft_category = HumanFlagCategory::Other;
            self.draft_severity = HumanFlagSeverity::Medium;
            self.draft_status = ReviewStatus::Pending;
            self.draft_reference_emulator = None;
            self.draft_note.clear();
            self.draft_dirty = false;
        }
        self.draft_rev = self.draft_rev.wrapping_add(1);
    }

    fn build_draft_flag(&self, base: &HumanBugFlag) -> HumanBugFlag {
        let mut flag = base.clone();
        let trimmed_title = self.draft_title.trim();
        flag.title = if trimmed_title.is_empty() {
            None
        } else {
            Some(trimmed_title.to_string())
        };
        flag.category = self.draft_category;
        flag.severity = self.draft_severity;
        flag.status = self.draft_status;
        flag.reference_emulator = self
            .draft_reference_emulator
            .as_deref()
            .and_then(normalize_reference_emulator_label);
        flag.note = self.draft_note.clone();
        flag
    }

    fn recompute_draft_dirty(&mut self, saved: &HumanFlagBundleRecord) {
        self.draft_rev = self.draft_rev.wrapping_add(1);
        let saved_title = saved.flag.title.as_deref().unwrap_or("");
        let saved_ref_emu =
            record_reference_emulator(saved).and_then(normalize_reference_emulator_label);
        let draft_ref_emu = self
            .draft_reference_emulator
            .as_deref()
            .and_then(normalize_reference_emulator_label);
        self.draft_dirty = self.draft_title.trim() != saved_title
            || self.draft_category != saved.flag.category
            || self.draft_severity != saved.flag.severity
            || self.draft_status != saved.flag.status
            || draft_ref_emu != saved_ref_emu
            || self.draft_note != saved.flag.note;
    }

    fn start_github_job(&mut self, req: GitHubIssueRequest) {
        if self.gh_job.is_some() {
            return;
        }
        let bundle_dir = req.bundle_dir.clone();
        let dry_run = req.dry_run;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let outcome = execute_github_issue_request(req);
            let _ = tx.send(outcome);
        });
        self.gh_job = Some(rx);
        self.gh_job_bundle_dir = Some(bundle_dir);
        self.status_message = if dry_run {
            "Running GitHub dry-run check...".to_string()
        } else {
            "Raising GitHub issue via gh CLI...".to_string()
        };
    }
}

/// Filters `records` by search query, optional review status, optional severity, and
/// companion reference emulator filter.
#[cfg(test)]
pub fn filter_report_records<'a>(
    records: &'a [HumanFlagBundleRecord],
    search: &str,
    status_filter: Option<ReviewStatus>,
    severity_filter: Option<HumanFlagSeverity>,
    reference_filter: ReferenceEmulatorFilter,
) -> Vec<&'a HumanFlagBundleRecord> {
    let q = search.trim().to_ascii_lowercase();
    records
        .iter()
        .filter(|rec| {
            if let Some(status) = status_filter {
                if rec.flag.status != status {
                    return false;
                }
            }
            if let Some(severity) = severity_filter {
                if rec.flag.severity != severity {
                    return false;
                }
            }
            if !reference_filter.matches(rec) {
                return false;
            }
            if q.is_empty() {
                return true;
            }
            let title_match = rec
                .flag
                .title
                .as_deref()
                .is_some_and(|t| t.to_ascii_lowercase().contains(&q));
            let emu_match =
                record_reference_emulator(rec).is_some_and(|e| e.to_ascii_lowercase().contains(&q));
            title_match
                || emu_match
                || rec.flag.disc_id.to_ascii_lowercase().contains(&q)
                || rec.flag.script_stem.to_ascii_lowercase().contains(&q)
                || rec.flag.bug_key.to_ascii_lowercase().contains(&q)
                || rec.flag.note.to_ascii_lowercase().contains(&q)
                || rec.flag.category.label().to_ascii_lowercase().contains(&q)
                || rec.bundle_name.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

/// Builds the deterministic clean-room release asset filename `<disc_id>_<bug_key>_<kind>.png`.
pub fn clean_screenshot_upload_filename(disc_id: &str, bug_key: &str, kind: &str) -> String {
    let disc = sanitize_filename_token(disc_id, "UNKNOWN", 32);
    let key = sanitize_filename_token(bug_key, "nokey", 32);
    let slug = sanitize_filename_token(kind, "shot", 24).to_ascii_lowercase();
    format!("{disc}_{key}_{slug}.png")
}

/// Selects the best available screenshots for attaching to a GitHub issue.
/// Prefers `(compare, annotated)` when side-by-side output exists, else `(clean, reference)`.
pub fn build_issue_screenshot_files(record: &HumanFlagBundleRecord) -> Vec<(String, PathBuf)> {
    let ref_emu = record_reference_emulator(record)
        .and_then(normalize_reference_emulator_label)
        .unwrap_or_else(|| "PPSSPP".to_string());
    let mut out = Vec::new();
    if let Some(ref compare) = record.compare_image_path {
        out.push((
            format!("Side-by-Side (Engine vs {ref_emu})"),
            compare.clone(),
        ));
        if let Some(ref annotated) = record.annotated_image_path {
            out.push(("Annotated Debug Bounds".to_string(), annotated.clone()));
        }
    } else if let (Some(ref clean), Some(ref reference)) =
        (&record.clean_image_path, &record.ppsspp_image_path)
    {
        out.push(("OpenGuyzware".to_string(), clean.clone()));
        out.push((format!("{ref_emu} Reference"), reference.clone()));
    } else {
        if let Some(ref clean) = record.clean_image_path {
            out.push(("OpenGuyzware".to_string(), clean.clone()));
        }
        if let Some(ref annotated) = record.annotated_image_path {
            out.push(("Annotated Debug Bounds".to_string(), annotated.clone()));
        }
        if let Some(ref reference) = record.ppsspp_image_path {
            out.push((format!("{ref_emu} Reference"), reference.clone()));
        }
    }
    out
}

/// Returns the sanitized clean-room `(title, markdown_body)` preview for a [`HumanBugFlag`].
pub fn build_clean_room_issue_preview(flag: &HumanBugFlag) -> (String, String) {
    let title = format_human_flag_issue_title(flag);
    let body = format_human_flag_issue_body(flag, &[]);
    (title, body)
}

fn screenshot_kind_slug(label: &str, index: usize) -> &'static str {
    let lower = label.to_ascii_lowercase();
    if lower.contains("side-by-side") || lower.contains("compare") {
        "compare"
    } else if lower.contains("annotated") {
        "annotated"
    } else if lower.contains("rpcs3") {
        "rpcs3"
    } else if lower.contains("vita3k") {
        "vita3k"
    } else if lower.contains("ppsspp") {
        "ppsspp"
    } else if lower.contains("reference") {
        "reference"
    } else if lower.contains("openguyzware") || lower.contains("clean") {
        "clean"
    } else {
        match index {
            0 => "shot0",
            1 => "shot1",
            2 => "shot2",
            _ => "shot",
        }
    }
}

fn sanitize_filename_token(input: &str, fallback: &str, max_len: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_len));
    let mut last_underscore = false;
    for ch in input.chars() {
        if out.len() >= max_len {
            break;
        }
        if ch.is_ascii_alphanumeric() || ch == '-' {
            out.push(ch);
            last_underscore = false;
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
    }
    let trimmed = out.trim_matches('_');
    if trimmed.is_empty() {
        fallback.to_string()
    } else {
        trimmed.to_string()
    }
}

fn is_valid_gh_repo(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    !owner.is_empty()
        && !name.is_empty()
        && !name.contains('/')
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | '/'))
}

fn is_valid_release_tag(tag: &str) -> bool {
    !tag.is_empty()
        && tag
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[derive(Debug, Deserialize)]
struct GhIssueJson {
    number: u64,
    title: String,
    #[serde(default)]
    body: String,
    state: String,
    #[serde(default)]
    url: String,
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

fn execute_github_issue_request(
    req: GitHubIssueRequest,
) -> std::result::Result<GitHubIssueOutcome, String> {
    let repo = resolve_github_repo(&req.repo)?;
    let title = format_human_flag_issue_title(&req.flag);

    // 1. Check existing issues for duplicate ogw-bug-key markers before any mutation.
    let existing = fetch_existing_issues(&repo)?;
    for issue in existing {
        if extract_bug_key_from_issue_body(&issue.body) == Some(req.flag.bug_key.as_str()) {
            let url = if issue.url.starts_with("https://github.com/") {
                issue.url
            } else {
                format!("https://github.com/{repo}/issues/{}", issue.number)
            };
            return Ok(GitHubIssueOutcome::Duplicate {
                number: issue.number,
                state: issue.state,
                title: issue.title,
                url,
            });
        }
    }

    let tag = if req.screenshot_release_tag.trim().is_empty() {
        DEFAULT_RELEASE_TAG.to_string()
    } else {
        req.screenshot_release_tag.trim().to_string()
    };
    if req.upload_screenshots && !is_valid_release_tag(&tag) {
        return Err("Invalid screenshot release tag format.".to_string());
    }

    let planned_uploads: Vec<(String, PathBuf, String)> = if req.upload_screenshots {
        req.screenshot_files
            .iter()
            .filter(|(_, path)| path.is_file())
            .enumerate()
            .map(|(i, (label, path))| {
                let clean_name = clean_screenshot_upload_filename(
                    &req.flag.disc_id,
                    &req.flag.bug_key,
                    screenshot_kind_slug(label, i),
                );
                (label.clone(), path.clone(), clean_name)
            })
            .collect()
    } else {
        Vec::new()
    };

    // 2. Dry-run preview returns exact sanitized payload without mutating GitHub.
    if req.dry_run {
        let preview_body = format_human_flag_issue_body(&req.flag, &[]);
        let mut preview = String::new();
        use std::fmt::Write as _;
        let _ = writeln!(preview, "[DRY-RUN] No GitHub changes were made.");
        let _ = writeln!(preview, "Repo   : {repo}");
        let _ = writeln!(preview, "Title  : {title}");
        let _ = writeln!(preview, "Labels : bug");
        if planned_uploads.is_empty() {
            let _ = writeln!(preview, "Images : (none)");
        } else {
            let _ = writeln!(preview, "Images : upload to prerelease '{tag}'");
            for (label, _, clean_name) in &planned_uploads {
                let _ = writeln!(preview, "  - {label}: {clean_name}");
            }
        }
        let _ = writeln!(preview);
        let _ = writeln!(preview, "--- Sanitized Markdown Body ---");
        preview.push_str(&preview_body);
        return Ok(GitHubIssueOutcome::DryRun { preview });
    }

    // 3. Upload clean-room-named screenshots to prerelease and collect URLs.
    let mut uploaded_urls: Vec<(String, String)> = Vec::new();
    if !planned_uploads.is_empty() {
        ensure_screenshot_release(&repo, &tag)?;
        for (label, src_path, clean_name) in &planned_uploads {
            let url = upload_clean_screenshot_asset(&repo, &tag, src_path, clean_name)?;
            uploaded_urls.push((label.clone(), url));
        }
    }

    let url_refs: Vec<(&str, &str)> = uploaded_urls
        .iter()
        .map(|(l, u)| (l.as_str(), u.as_str()))
        .collect();
    let body = format_human_flag_issue_body(&req.flag, &url_refs);
    let url = create_github_issue(&repo, &title, &body)?;
    Ok(GitHubIssueOutcome::Created { url, title, body })
}

fn resolve_github_repo(explicit: &str) -> std::result::Result<String, String> {
    let trimmed = explicit.trim();
    if !trimmed.is_empty() {
        if !is_valid_gh_repo(trimmed) {
            return Err("Repository must be in OWNER/REPO format.".to_string());
        }
        return Ok(trimmed.to_string());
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
            "failed to detect GitHub repo via `gh repo view`: {}",
            stderr.trim()
        ));
    }
    let repo = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !is_valid_gh_repo(&repo) {
        return Err("could not determine GitHub repository; enter OWNER/REPO.".to_string());
    }
    Ok(repo)
}

fn fetch_existing_issues(repo: &str) -> std::result::Result<Vec<GhIssueJson>, String> {
    let out = Command::new("gh")
        .args([
            "issue",
            "list",
            "--repo",
            repo,
            "--state",
            "all",
            "--limit",
            "200",
            "--json",
            "number,title,state,body,url",
        ])
        .output()
        .map_err(|e| format!("failed to run `gh issue list`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh issue list` failed: {}", stderr.trim()));
    }
    serde_json::from_slice::<Vec<GhIssueJson>>(&out.stdout)
        .map_err(|e| format!("failed to parse `gh issue list` JSON: {e}"))
}

fn ensure_screenshot_release(repo: &str, tag: &str) -> std::result::Result<(), String> {
    let check = Command::new("gh")
        .args(["release", "view", tag, "--repo", repo])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|e| format!("failed to run `gh release view`: {e}"))?;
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
        .output()
        .map_err(|e| format!("failed to run `gh release create`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "`gh release create {tag}` failed: {}",
            stderr.trim()
        ));
    }
    Ok(())
}

fn upload_clean_screenshot_asset(
    repo: &str,
    tag: &str,
    src_path: &Path,
    clean_name: &str,
) -> std::result::Result<String, String> {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let temp_dir = std::env::temp_dir().join(format!("ogw_gh_{}_{}", std::process::id(), nonce));
    std::fs::create_dir_all(&temp_dir)
        .map_err(|e| format!("failed to create temp upload directory: {e}"))?;
    let temp_file = temp_dir.join(clean_name);

    let copy_and_upload = (|| -> std::result::Result<String, String> {
        std::fs::copy(src_path, &temp_file)
            .map_err(|e| format!("failed to stage screenshot for upload: {e}"))?;
        let out = Command::new("gh")
            .args([
                "release",
                "upload",
                tag,
                &temp_file.to_string_lossy(),
                "--repo",
                repo,
                "--clobber",
            ])
            .output()
            .map_err(|e| format!("failed to run `gh release upload`: {e}"))?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err(format!("`gh release upload` failed: {}", stderr.trim()));
        }

        if let Ok(view) = Command::new("gh")
            .args(["release", "view", tag, "--repo", repo, "--json", "assets"])
            .output()
        {
            if view.status.success() {
                if let Ok(parsed) = serde_json::from_slice::<GhReleaseAssetsJson>(&view.stdout) {
                    if let Some(asset) = parsed.assets.into_iter().find(|a| a.name == clean_name) {
                        return Ok(asset.url);
                    }
                }
            }
        }
        Ok(format!(
            "https://github.com/{repo}/releases/download/{tag}/{clean_name}"
        ))
    })();

    let _ = std::fs::remove_file(&temp_file);
    let _ = std::fs::remove_dir_all(&temp_dir);
    copy_and_upload
}

fn create_github_issue(repo: &str, title: &str, body: &str) -> std::result::Result<String, String> {
    let mut child = Command::new("gh")
        .args([
            "issue",
            "create",
            "--repo",
            repo,
            "--title",
            title,
            "--label",
            "bug",
            "--body-file",
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to spawn `gh issue create`: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(body.as_bytes())
            .map_err(|e| format!("failed to write issue body to gh stdin: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("failed while waiting for `gh issue create`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("`gh issue create` failed: {}", stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// Renders the resizable in-app Bug Reports viewer, metadata editor, side-by-side / wipe
/// screenshot inspector, and clean-room GitHub issue filer window.
pub fn render_reports_window<F>(
    ctx: &egui::Context,
    state: &mut ReportsUiState,
    current_disc_id: Option<&str>,
    companion_has_frame: bool,
    active_companion_label: &str,
    mut upload_rgba: F,
) -> Option<ReportsUiAction>
where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    if !state.open {
        return None;
    }

    let mut action: Option<ReportsUiAction> = None;
    let mut open = state.open;

    egui::Window::new("Bug Reports — View, Edit & Raise Issues")
        .id(egui::Id::new("ogw_bug_reports_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([1040.0, 680.0])
        .min_size([720.0, 480.0])
        .show(ctx, |ui| {
            // Top toolbar
            render_toolbar(ui, state);
            if !state.status_message.is_empty() {
                ui.add_space(3.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(24, 38, 60))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        Color32::from_rgb(66, 102, 148),
                    ))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 4))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&state.status_message)
                                    .size(11.5)
                                    .color(Color32::from_rgb(190, 228, 255)),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui.small_button("×").clicked() {
                                        state.status_message.clear();
                                    }
                                },
                            );
                        });
                    });
            }
            ui.separator();

            // Compute cached filtered indices only when records or filter controls change.
            state.ensure_filtered_cache();
            let filtered_indices = state.cached_filtered_indices.clone();

            if !filtered_indices.is_empty()
                && state.selected_bundle.as_deref().is_none_or(|sel| {
                    !filtered_indices
                        .iter()
                        .any(|&i| state.records[i].bundle_name == sel)
                })
            {
                state.selected_bundle = Some(state.records[filtered_indices[0]].bundle_name.clone());
                state.confirm_delete_bundle = None;
                state.gh_last_output = None;
                state.sync_draft_from_selected(true);
            }

            let selected_record = state
                .selected_bundle
                .as_deref()
                .and_then(|name| state.records.iter().find(|r| r.bundle_name == name))
                .cloned();

            // Left list sidebar
            egui::SidePanel::left("reports_list_panel")
                .resizable(true)
                .default_width(290.0)
                .min_width(240.0)
                .max_width(400.0)
                .show_inside(ui, |ui| {
                    render_report_list(ui, state, &filtered_indices);
                });

            // Right detail & editor pane
            egui::CentralPanel::default().show_inside(ui, |ui| {
                if let Some(record) = selected_record {
                    egui::ScrollArea::vertical()
                        .id_salt("reports_detail_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            render_report_detail(
                                ui,
                                ctx,
                                state,
                                &record,
                                current_disc_id,
                                companion_has_frame,
                                active_companion_label,
                                &mut upload_rgba,
                                &mut action,
                            );
                        });
                } else {
                    ui.centered_and_justified(|ui| {
                        let msg = if state.records.is_empty() {
                            "No bug reports saved yet.\nUse Shift+F11 (or HUD Flag Bug) during play to capture a report."
                        } else {
                            "No reports match the current filters."
                        };
                        ui.label(RichText::new(msg).weak().size(13.5));
                    });
                }
            });
        });

    state.open = open;
    action
}

fn render_toolbar(ui: &mut egui::Ui, state: &mut ReportsUiState) {
    let (total, pending, confirmed, fixed) = state.cached_counts;

    ui.horizontal_wrapped(|ui| {
        draw_badge_pill(
            ui,
            &format!("{total} reports • {pending} pending • {confirmed} confirmed • {fixed} fixed"),
            Color32::from_rgb(28, 48, 76),
            Color32::from_rgb(175, 224, 255),
        );
        ui.separator();

        ui.label("Search:");
        ui.add(
            egui::TextEdit::singleline(&mut state.search_filter)
                .desired_width(145.0)
                .hint_text("Title, disc, script..."),
        );
        if !state.search_filter.is_empty()
            && ui.small_button("×").on_hover_text("Clear search").clicked()
        {
            state.search_filter.clear();
        }

        let status_label = state.status_filter.map(|s| s.label()).unwrap_or("All");
        egui::ComboBox::from_id_salt("reports_status_filter_combo")
            .selected_text(format!("Status: {status_label}"))
            .width(145.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.status_filter, None, "All");
                for st in ALL_REVIEW_STATUSES {
                    ui.selectable_value(&mut state.status_filter, Some(st), st.label());
                }
            });

        let sev_label = state.severity_filter.map(|s| s.label()).unwrap_or("All");
        egui::ComboBox::from_id_salt("reports_severity_filter_combo")
            .selected_text(format!("Severity: {sev_label}"))
            .width(120.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.severity_filter, None, "All");
                for sev in HumanFlagSeverity::ALL {
                    ui.selectable_value(&mut state.severity_filter, Some(sev), sev.label());
                }
            });

        ui.label("Ref:");
        for filter in ReferenceEmulatorFilter::ALL {
            if ui
                .selectable_label(state.reference_filter == filter, filter.label())
                .clicked()
            {
                state.reference_filter = filter;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .button("Export review.html")
                .on_hover_text("Write offline review dashboard HTML from current reports")
                .clicked()
            {
                state.export_review_html();
            }
            if ui
                .button("Refresh")
                .on_hover_text("Rescan diagnostics/human-flags/")
                .clicked()
            {
                state.reload();
                state.status_message = format!("Loaded {} bug report(s).", state.records.len());
            }
        });
    });
}

fn render_report_list(ui: &mut egui::Ui, state: &mut ReportsUiState, filtered_indices: &[usize]) {
    if filtered_indices.is_empty() {
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            ui.label(
                RichText::new(if state.records.is_empty() {
                    "No reports found"
                } else {
                    "No matching reports"
                })
                .weak(),
            );
        });
        return;
    }

    let mut select_next: Option<String> = None;
    let row_h = 74.0;
    egui::ScrollArea::vertical()
        .id_salt("reports_list_scroll")
        .auto_shrink([false, false])
        .show_rows(ui, row_h, filtered_indices.len(), |ui, row_range| {
            for &rec_idx in &filtered_indices[row_range] {
                let Some(rec) = state.records.get(rec_idx) else {
                    continue;
                };
                let is_selected =
                    state.selected_bundle.as_deref() == Some(rec.bundle_name.as_str());
                let bg = if is_selected {
                    Color32::from_rgb(28, 46, 74)
                } else {
                    Color32::from_rgb(18, 24, 38)
                };
                let border = if is_selected {
                    Color32::from_rgb(112, 206, 255)
                } else {
                    Color32::from_rgb(52, 68, 94)
                };

                let resp = egui::Frame::NONE
                    .fill(bg)
                    .stroke(egui::Stroke::new(
                        if is_selected { 1.8_f32 } else { 1.0_f32 },
                        border,
                    ))
                    .corner_radius(6.0)
                    .inner_margin(egui::Margin::symmetric(8, 6))
                    .show(ui, |ui| {
                        let inner_w = (ui.available_width() - 4.0).max(160.0);
                        ui.set_width(inner_w);
                        ui.set_min_height(row_h - 17.0);
                        ui.set_max_height(row_h - 17.0);
                        ui.horizontal_wrapped(|ui| {
                            let (sev_bg, sev_fg) = severity_colors(rec.flag.severity);
                            draw_badge_pill(ui, rec.flag.severity.label(), sev_bg, sev_fg);
                            let (st_bg, st_fg) = status_colors(rec.flag.status);
                            draw_badge_pill(ui, rec.flag.status.label(), st_bg, st_fg);
                            if let Some(emu) = record_reference_emulator(rec) {
                                let display_emu = normalize_reference_emulator_label(emu)
                                    .unwrap_or_else(|| emu.to_string());
                                let (emu_bg, emu_fg) = reference_emulator_colors(&display_emu);
                                draw_badge_pill(ui, &display_emu, emu_bg, emu_fg);
                            }
                            if rec.flag.github_issue_url.is_some() {
                                draw_badge_pill(
                                    ui,
                                    "GH",
                                    Color32::from_rgb(24, 78, 56),
                                    Color32::from_rgb(148, 245, 196),
                                );
                            }
                        });
                        ui.add_space(3.0);
                        let headline = record_display_title(&rec.flag);
                        ui.label(
                            RichText::new(truncate_with_ellipsis(&headline, 36))
                                .strong()
                                .size(12.5),
                        );
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(&rec.flag.disc_id)
                                    .size(10.5)
                                    .color(Color32::from_rgb(145, 195, 245)),
                            );
                            ui.label(
                                RichText::new(format_saved_timestamp(
                                    rec.flag.created_at_unix_secs,
                                ))
                                .weak()
                                .size(10.0),
                            );
                        });
                    })
                    .response
                    .interact(egui::Sense::click());

                if resp.clicked() && !is_selected {
                    select_next = Some(rec.bundle_name.clone());
                }
                ui.add_space(5.0);
            }
        });

    if let Some(next_name) = select_next {
        state.selected_bundle = Some(next_name);
        state.confirm_delete_bundle = None;
        state.gh_last_output = None;
        state.sync_draft_from_selected(true);
    }
}

#[allow(clippy::too_many_arguments)]
fn render_report_detail<F>(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut ReportsUiState,
    record: &HumanFlagBundleRecord,
    current_disc_id: Option<&str>,
    companion_has_frame: bool,
    active_companion_label: &str,
    upload_rgba: &mut F,
    action: &mut Option<ReportsUiAction>,
) where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    // 1. Header
    let headline = record_display_title(&record.flag);
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(&headline)
                .strong()
                .size(16.0)
                .color(Color32::from_rgb(190, 232, 255)),
        );
        let (sev_bg, sev_fg) = severity_colors(record.flag.severity);
        draw_badge_pill(ui, record.flag.severity.label(), sev_bg, sev_fg);
        let (st_bg, st_fg) = status_colors(record.flag.status);
        draw_badge_pill(ui, record.flag.status.label(), st_bg, st_fg);
    });

    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(format!(
                "{} • {} • {}#{} (id {}) • key: {}",
                record.flag.disc_id,
                record.flag.generation,
                record.flag.script_stem,
                record.flag.pc,
                record.flag.script_id,
                record.flag.bug_key
            ))
            .weak()
            .size(11.5),
        );
        if ui
            .small_button("Copy Key")
            .on_hover_text("Copy deterministic bug_key")
            .clicked()
        {
            ctx.copy_text(record.flag.bug_key.clone());
            state.status_message = format!("Copied bug_key {}.", record.flag.bug_key);
        }
        let can_jump = current_disc_id == Some(record.flag.disc_id.as_str());
        if ui
            .add_enabled(can_jump, egui::Button::new("Jump to Script"))
            .on_hover_text(if can_jump {
                "Open this script in the active game session"
            } else {
                "Load the matching game disc to jump directly to this script"
            })
            .clicked()
        {
            *action = Some(ReportsUiAction::JumpToScript {
                disc_id: record.flag.disc_id.clone(),
                script_id: record.flag.script_id,
                script_stem: record.flag.script_stem.clone(),
            });
        }
    });

    if let Some(ref url) = record.flag.github_issue_url {
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("GitHub Issue:").weak().size(11.5));
            ui.add(egui::Hyperlink::from_label_and_url(
                RichText::new(url)
                    .size(11.5)
                    .color(Color32::from_rgb(138, 224, 180)),
                url,
            ));
            if ui.small_button("Copy URL").clicked() {
                ctx.copy_text(url.clone());
                state.status_message = "Copied GitHub issue URL.".to_string();
            }
        });
    }

    ui.separator();

    // 2. Screenshot Inspector
    render_screenshot_inspector(
        ui,
        state,
        record,
        companion_has_frame,
        active_companion_label,
        upload_rgba,
        action,
    );

    ui.separator();

    // 3. Edit Report Form
    render_edit_form(ui, state, record);

    ui.separator();

    // 4. Raise / Preview GitHub Issue
    render_github_issue_section(ui, ctx, state, record);

    ui.add_space(6.0);

    // 5. Technical Details & VM Trace
    render_technical_details(ui, ctx, state, record);
}

fn available_image_views(record: &HumanFlagBundleRecord) -> Vec<ReportImageView> {
    let has_clean = record.clean_image_path.is_some();
    let has_annotated = record.annotated_image_path.is_some();
    let has_ppsspp = record.ppsspp_image_path.is_some();
    let has_compare = record.compare_image_path.is_some();
    let mut views = Vec::with_capacity(5);
    if has_compare || (has_clean && has_ppsspp) {
        views.push(ReportImageView::SideBySide);
    }
    if has_clean && has_ppsspp {
        views.push(ReportImageView::Wipe);
    }
    if has_clean {
        views.push(ReportImageView::Clean);
    }
    if has_annotated {
        views.push(ReportImageView::Annotated);
    }
    if has_ppsspp {
        views.push(ReportImageView::Reference);
    }
    views
}

fn render_screenshot_inspector<F>(
    ui: &mut egui::Ui,
    state: &mut ReportsUiState,
    record: &HumanFlagBundleRecord,
    companion_has_frame: bool,
    active_companion_label: &str,
    upload_rgba: &mut F,
    action: &mut Option<ReportsUiAction>,
) where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    let ref_emu = record_reference_emulator(record)
        .and_then(normalize_reference_emulator_label)
        .unwrap_or_else(|| "PPSSPP".to_string());
    let ref_header = reference_emulator_header_label(&ref_emu);
    let active_emu = normalize_reference_emulator_label(active_companion_label)
        .unwrap_or_else(|| "PPSSPP".to_string());

    let views = available_image_views(record);
    let effective_view = if views.contains(&state.image_view) {
        state.image_view
    } else {
        views.first().copied().unwrap_or(ReportImageView::Clean)
    };

    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Screenshots").strong());
        for view in &views {
            if ui
                .selectable_label(effective_view == *view, view.label_for_emulator(&ref_emu))
                .clicked()
            {
                state.image_view = *view;
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let capture_label = format!("Capture Live {active_emu}");
            if ui
                .add_enabled(companion_has_frame, egui::Button::new(capture_label))
                .on_hover_text(if companion_has_frame {
                    format!("Attach the latest connected {active_emu} frame as reference")
                } else {
                    format!("Connect {active_emu} with an active frame to capture directly")
                })
                .clicked()
            {
                *action = Some(ReportsUiAction::CaptureCompanionIntoReport {
                    bundle_dir: record.bundle_dir.clone(),
                });
            }
            let attach_label = format!("Attach {active_emu} PNG...");
            if ui
                .button(attach_label)
                .on_hover_text(format!(
                    "Attach a {active_emu} reference PNG and auto-generate compare.png"
                ))
                .clicked()
            {
                if let Some(png_path) = rfd::FileDialog::new()
                    .add_filter("PNG image", &["png"])
                    .pick_file()
                {
                    match std::fs::read(&png_path) {
                        Ok(bytes) => {
                            let mut updated_flag = record.flag.clone();
                            match attach_reference_to_bundle(
                                &record.bundle_dir,
                                &mut updated_flag,
                                &bytes,
                                &active_emu,
                            ) {
                                Ok(()) => {
                                    state.invalidate_bundle_textures(&record.bundle_dir);
                                    state.reload();
                                    state.image_view = ReportImageView::SideBySide;
                                    state.status_message = format!(
                                        "Attached {active_emu} reference PNG and refreshed compare.png."
                                    );
                                }
                                Err(err) => {
                                    state.status_message =
                                        format!("Failed to attach reference PNG: {err}");
                                }
                            }
                        }
                        Err(err) => {
                            state.status_message = format!("Failed to read PNG: {err}");
                        }
                    }
                }
            }
        });
    });

    ui.add_space(4.0);
    let avail_w = ui.available_width().max(260.0);
    let max_h = 310.0;

    if views.is_empty() {
        ui.label(RichText::new("No screenshot files found in this bundle.").weak());
        return;
    }

    match effective_view {
        ReportImageView::Wipe => {
            if let (Some(ref clean_path), Some(ref ppsspp_path)) =
                (&record.clean_image_path, &record.ppsspp_image_path)
            {
                let clean_tex = state.textures.get_or_load(clean_path, &mut *upload_rgba);
                let ppsspp_tex = state.textures.get_or_load(ppsspp_path, &mut *upload_rgba);
                if let (Some((clean_id, clean_dims)), Some((ppsspp_id, _))) =
                    (clean_tex, ppsspp_tex)
                {
                    let fit = fit_aspect_size(clean_dims, avail_w, max_h);
                    let (canvas_rect, resp) =
                        ui.allocate_exact_size(fit, egui::Sense::click_and_drag());
                    if resp.dragged() || resp.clicked() {
                        if let Some(pos) = resp.interact_pointer_pos() {
                            if canvas_rect.width() > 1.0 {
                                state.wipe_split = ((pos.x - canvas_rect.left())
                                    / canvas_rect.width())
                                .clamp(0.0, 1.0);
                            }
                        }
                    }
                    let split = state.wipe_split.clamp(0.0, 1.0);
                    let split_x = canvas_rect.left() + canvas_rect.width() * split;

                    let left_rect = egui::Rect::from_min_max(
                        canvas_rect.min,
                        egui::pos2(split_x, canvas_rect.bottom()),
                    );
                    let right_rect = egui::Rect::from_min_max(
                        egui::pos2(split_x, canvas_rect.top()),
                        canvas_rect.max,
                    );

                    ui.painter()
                        .rect_filled(canvas_rect, 4.0, Color32::from_rgb(10, 14, 24));
                    if split > 0.001 {
                        ui.painter().image(
                            ppsspp_id,
                            left_rect,
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(split, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    if split < 0.999 {
                        ui.painter().image(
                            clean_id,
                            right_rect,
                            egui::Rect::from_min_max(egui::pos2(split, 0.0), egui::pos2(1.0, 1.0)),
                            Color32::WHITE,
                        );
                    }
                    ui.painter().line_segment(
                        [
                            egui::pos2(split_x, canvas_rect.top()),
                            egui::pos2(split_x, canvas_rect.bottom()),
                        ],
                        egui::Stroke::new(2.0_f32, Color32::from_rgb(125, 224, 255)),
                    );
                    ui.painter().rect_stroke(
                        canvas_rect,
                        4.0,
                        egui::Stroke::new(1.0_f32, Color32::from_rgb(56, 76, 108)),
                        egui::StrokeKind::Inside,
                    );
                    paint_overlay_tag(
                        ui,
                        egui::pos2(canvas_rect.left() + 6.0, canvas_rect.top() + 6.0),
                        &ref_emu,
                        egui::Align2::LEFT_TOP,
                    );
                    paint_overlay_tag(
                        ui,
                        egui::pos2(canvas_rect.right() - 6.0, canvas_rect.top() + 6.0),
                        "OGW",
                        egui::Align2::RIGHT_TOP,
                    );

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&ref_emu).weak().size(11.0));
                        let mut pct = state.wipe_split * 100.0;
                        if ui
                            .add(
                                egui::Slider::new(&mut pct, 0.0..=100.0)
                                    .suffix("%")
                                    .max_decimals(0),
                            )
                            .changed()
                        {
                            state.wipe_split = (pct / 100.0).clamp(0.0, 1.0);
                        }
                        ui.label(RichText::new("OGW").weak().size(11.0));
                    });
                } else {
                    ui.label(
                        RichText::new(format!("Failed to decode clean or {ref_emu} PNG.")).weak(),
                    );
                }
            }
        }
        ReportImageView::SideBySide => {
            if let Some(ref compare_path) = record.compare_image_path {
                render_single_image(ui, state, compare_path, avail_w, max_h, upload_rgba);
            } else if let (Some(ref clean_path), Some(ref ppsspp_path)) =
                (&record.clean_image_path, &record.ppsspp_image_path)
            {
                let half_w = ((avail_w - 10.0) * 0.5).max(120.0);
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("OPENGUYZWARE").strong().size(11.0));
                        render_single_image(ui, state, clean_path, half_w, max_h, upload_rgba);
                    });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&ref_header).strong().size(11.0));
                        render_single_image(ui, state, ppsspp_path, half_w, max_h, upload_rgba);
                    });
                });
            }
        }
        ReportImageView::Clean => {
            if let Some(ref p) = record.clean_image_path {
                render_single_image(ui, state, p, avail_w, max_h, upload_rgba);
            }
        }
        ReportImageView::Annotated => {
            if let Some(ref p) = record.annotated_image_path {
                render_single_image(ui, state, p, avail_w, max_h, upload_rgba);
            }
        }
        ReportImageView::Reference => {
            if let Some(ref p) = record.ppsspp_image_path {
                render_single_image(ui, state, p, avail_w, max_h, upload_rgba);
            }
        }
    }
}

fn render_single_image<F>(
    ui: &mut egui::Ui,
    state: &mut ReportsUiState,
    path: &Path,
    max_w: f32,
    max_h: f32,
    upload_rgba: &mut F,
) where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    if let Some((tex_id, dims)) = state.textures.get_or_load(path, upload_rgba) {
        let fit = fit_aspect_size(dims, max_w, max_h);
        ui.add(egui::Image::new((tex_id, fit)).corner_radius(4.0));
    } else {
        ui.label(RichText::new("Failed to load screenshot PNG.").weak());
    }
}

fn render_edit_form(ui: &mut egui::Ui, state: &mut ReportsUiState, record: &HumanFlagBundleRecord) {
    ui.horizontal(|ui| {
        ui.label(RichText::new("Edit Report").strong());
        if state.draft_dirty {
            draw_badge_pill(
                ui,
                "Unsaved changes",
                Color32::from_rgb(92, 66, 22),
                Color32::from_rgb(252, 214, 128),
            );
        }
    });
    ui.add_space(4.0);

    ui.horizontal(|ui| {
        ui.label("Title:");
        if ui
            .add(
                egui::TextEdit::singleline(&mut state.draft_title)
                    .desired_width((ui.available_width() - 8.0).max(160.0))
                    .hint_text("Optional short clean-room summary"),
            )
            .changed()
        {
            state.recompute_draft_dirty(record);
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("Category:");
        for cat in HumanFlagCategory::ALL {
            if ui
                .selectable_label(state.draft_category == cat, cat.label())
                .clicked()
            {
                state.draft_category = cat;
                state.recompute_draft_dirty(record);
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("Severity:");
        for sev in HumanFlagSeverity::ALL {
            if ui
                .selectable_label(state.draft_severity == sev, sev.label())
                .clicked()
            {
                state.draft_severity = sev;
                state.recompute_draft_dirty(record);
            }
        }
    });

    ui.horizontal_wrapped(|ui| {
        ui.label("Status:");
        for st in ALL_REVIEW_STATUSES {
            if ui
                .selectable_label(state.draft_status == st, st.label())
                .clicked()
            {
                state.draft_status = st;
                state.recompute_draft_dirty(record);
            }
        }
    });

    ui.horizontal(|ui| {
        ui.label("Reference Emulator:");
        let selected_label = state
            .draft_reference_emulator
            .as_deref()
            .unwrap_or("Auto / None");
        let prev_draft = state.draft_reference_emulator.clone();
        egui::ComboBox::from_id_salt("reports_edit_ref_emu_combo")
            .selected_text(selected_label)
            .width(135.0)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut state.draft_reference_emulator, None, "Auto / None");
                for emu in ALL_REFERENCE_EMULATORS {
                    ui.selectable_value(
                        &mut state.draft_reference_emulator,
                        Some(emu.to_string()),
                        emu,
                    );
                }
                if let Some(ref custom) = prev_draft {
                    if !ALL_REFERENCE_EMULATORS
                        .iter()
                        .any(|known| known.eq_ignore_ascii_case(custom))
                    {
                        ui.selectable_value(
                            &mut state.draft_reference_emulator,
                            Some(custom.clone()),
                            custom.as_str(),
                        );
                    }
                }
            });
        if state.draft_reference_emulator != prev_draft {
            state.recompute_draft_dirty(record);
        }
    });

    ui.label("Note (clean-room; local paths are redacted automatically on save):");
    if ui
        .add(
            egui::TextEdit::multiline(&mut state.draft_note)
                .desired_rows(3)
                .desired_width(f32::INFINITY)
                .hint_text("Describe visual or behavioral discrepancy..."),
        )
        .changed()
    {
        state.recompute_draft_dirty(record);
    }

    ui.add_space(6.0);
    ui.horizontal_wrapped(|ui| {
        let save_text = if state.draft_dirty {
            RichText::new("Save Changes")
                .strong()
                .color(Color32::from_rgb(138, 242, 184))
        } else {
            RichText::new("Save Changes")
        };
        if ui
            .add(egui::Button::new(save_text))
            .on_hover_text("Persist edits to flag.json and sync triage-decisions.json")
            .clicked()
        {
            let prev_ref_emu =
                record_reference_emulator(record).and_then(normalize_reference_emulator_label);
            let mut updated = state.build_draft_flag(&record.flag);
            let next_ref_emu = updated
                .effective_reference_emulator()
                .and_then(normalize_reference_emulator_label);
            let mut compare_note = String::new();
            let mut refreshed_compare = false;
            if prev_ref_emu != next_ref_emu {
                if let (Some(ref clean_path), Some(ref ref_path)) =
                    (&record.clean_image_path, &record.ppsspp_image_path)
                {
                    let label = next_ref_emu.as_deref().unwrap_or("PPSSPP");
                    match (std::fs::read(clean_path), std::fs::read(ref_path)) {
                        (Ok(clean_bytes), Ok(ref_bytes)) => {
                            match compose_side_by_side_comparison_png_labeled(
                                &clean_bytes,
                                &ref_bytes,
                                label,
                            ) {
                                Ok(compare_png) => {
                                    let compare_path = record.bundle_dir.join("compare.png");
                                    if let Err(err) = std::fs::write(&compare_path, compare_png) {
                                        compare_note = format!(
                                            " (warning: failed to update compare.png: {err})"
                                        );
                                    } else {
                                        updated.compare_screenshot =
                                            Some("compare.png".to_string());
                                        refreshed_compare = true;
                                    }
                                }
                                Err(err) => {
                                    compare_note = format!(
                                        " (warning: failed to re-compose compare.png: {err})"
                                    );
                                }
                            }
                        }
                        _ => {
                            compare_note =
                                " (warning: failed to read PNGs to update compare.png)".to_string();
                        }
                    }
                }
            }
            match update_human_flag_bundle(&record.bundle_dir, &mut updated) {
                Ok(()) => {
                    if refreshed_compare {
                        state.invalidate_bundle_textures(&record.bundle_dir);
                    }
                    state.draft_dirty = false;
                    state.reload();
                    state.sync_triage_decisions_file();
                    state.status_message = if refreshed_compare {
                        format!(
                            "Saved report changes, refreshed compare.png, and synced triage decisions.{compare_note}"
                        )
                    } else {
                        format!(
                            "Saved report changes and synced triage decisions.{compare_note}"
                        )
                    };
                }
                Err(err) => {
                    state.status_message = format!("Failed to save report: {err}");
                }
            }
        }

        if ui
            .add_enabled(state.draft_dirty, egui::Button::new("Revert"))
            .clicked()
        {
            state.sync_draft_from_selected(true);
            state.status_message = "Reverted unsaved changes.".to_string();
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let confirming =
                state.confirm_delete_bundle.as_deref() == Some(record.bundle_name.as_str());
            if confirming {
                if ui.button("Cancel").clicked() {
                    state.confirm_delete_bundle = None;
                }
                if ui
                    .button(
                        RichText::new("Confirm Delete")
                            .strong()
                            .color(Color32::from_rgb(255, 130, 130)),
                    )
                    .clicked()
                {
                    match delete_human_flag_bundle(&record.bundle_dir) {
                        Ok(()) => {
                            state.invalidate_bundle_textures(&record.bundle_dir);
                            state.confirm_delete_bundle = None;
                            state.draft_dirty = false;
                            state.reload();
                            state.status_message = "Deleted bug report bundle.".to_string();
                        }
                        Err(err) => {
                            state.status_message = format!("Failed to delete report: {err}");
                        }
                    }
                }
            } else if ui
                .button(RichText::new("Delete Report").color(Color32::from_rgb(255, 148, 148)))
                .clicked()
            {
                state.confirm_delete_bundle = Some(record.bundle_name.clone());
            }
        });
    });
}

fn render_github_issue_section(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut ReportsUiState,
    record: &HumanFlagBundleRecord,
) {
    let busy = state.has_active_job();

    egui::CollapsingHeader::new("Raise / Preview GitHub Issue")
        .id_salt("reports_gh_section")
        .default_open(state.gh_panel_open)
        .show(ui, |ui| {
            let needs_rebuild = state.preview_cache_bundle.as_deref()
                != Some(record.bundle_name.as_str())
                || state.preview_cache_draft_rev != state.draft_rev;
            if needs_rebuild {
                let draft_flag = state.build_draft_flag(&record.flag);
                let (preview_title, preview_body) = build_clean_room_issue_preview(&draft_flag);
                let screenshot_files = build_issue_screenshot_files(record);
                let names: Vec<String> = screenshot_files
                    .iter()
                    .enumerate()
                    .map(|(i, (label, _))| {
                        clean_screenshot_upload_filename(
                            &draft_flag.disc_id,
                            &draft_flag.bug_key,
                            screenshot_kind_slug(label, i),
                        )
                    })
                    .collect();
                state.cached_preview_combined = format!("Title: {preview_title}\n\n{preview_body}");
                state.cached_preview_title = preview_title;
                state.cached_preview_body = preview_body;
                state.cached_screenshot_names_str = names.join(", ");
                state.cached_screenshot_files = screenshot_files;
                state.preview_cache_bundle = Some(record.bundle_name.clone());
                state.preview_cache_draft_rev = state.draft_rev;
            }

            ui.horizontal_wrapped(|ui| {
                ui.label("Repo:");
                ui.add(
                    egui::TextEdit::singleline(&mut state.gh_repo)
                        .desired_width(185.0)
                        .hint_text("Auto-detect via gh"),
                );
                ui.checkbox(&mut state.gh_upload_screenshots, "Upload Screenshots");
                ui.label("Release tag:");
                ui.add(
                    egui::TextEdit::singleline(&mut state.gh_release_tag)
                        .desired_width(135.0)
                        .hint_text(DEFAULT_RELEASE_TAG),
                );
            });

            if state.gh_upload_screenshots && !state.cached_screenshot_files.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "Clean-room assets: {}",
                        state.cached_screenshot_names_str
                    ))
                    .weak()
                    .size(11.0),
                );
            }

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if ui.button("Copy Clean-Room Markdown").clicked() {
                    ctx.copy_text(format!(
                        "# {}\n\n{}",
                        state.cached_preview_title, state.cached_preview_body
                    ));
                    state.status_message = "Copied sanitized Markdown issue body.".to_string();
                }

                if ui
                    .add_enabled(!busy, egui::Button::new("Dry-Run Preview (gh)"))
                    .on_hover_text(
                        "Checks duplicate issues and previews payload without mutating GitHub",
                    )
                    .clicked()
                {
                    let draft_flag = state.build_draft_flag(&record.flag);
                    let screenshot_files = state.cached_screenshot_files.clone();
                    state.start_github_job(GitHubIssueRequest {
                        bundle_dir: record.bundle_dir.clone(),
                        flag: draft_flag,
                        repo: state.gh_repo.clone(),
                        upload_screenshots: state.gh_upload_screenshots,
                        screenshot_release_tag: state.gh_release_tag.clone(),
                        dry_run: true,
                        screenshot_files,
                    });
                }

                if ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(
                            RichText::new("Raise GitHub Issue (gh)")
                                .strong()
                                .color(Color32::from_rgb(148, 238, 188)),
                        ),
                    )
                    .on_hover_text(
                        "Deduplicates via bug_key, uploads screenshots, and creates a bug issue",
                    )
                    .clicked()
                {
                    let draft_flag = state.build_draft_flag(&record.flag);
                    let screenshot_files = state.cached_screenshot_files.clone();
                    state.start_github_job(GitHubIssueRequest {
                        bundle_dir: record.bundle_dir.clone(),
                        flag: draft_flag,
                        repo: state.gh_repo.clone(),
                        upload_screenshots: state.gh_upload_screenshots,
                        screenshot_release_tag: state.gh_release_tag.clone(),
                        dry_run: false,
                        screenshot_files,
                    });
                }

                if busy {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Running gh CLI...").weak().size(11.5));
                }

                if state.gh_last_output.is_some() && ui.small_button("Show Draft Preview").clicked()
                {
                    state.gh_last_output = None;
                }
            });

            ui.add_space(4.0);
            let display_text: &str = state
                .gh_last_output
                .as_deref()
                .unwrap_or(state.cached_preview_combined.as_str());
            egui::Frame::NONE
                .fill(Color32::from_rgb(12, 16, 26))
                .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(48, 62, 86)))
                .corner_radius(4.0)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("reports_gh_preview_scroll")
                        .max_height(190.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(display_text).monospace().size(11.0),
                                )
                                .wrap()
                                .selectable(true),
                            );
                        });
                });
        });
}

fn render_technical_details(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    state: &mut ReportsUiState,
    record: &HumanFlagBundleRecord,
) {
    egui::CollapsingHeader::new("Technical Details & VM Trace")
        .id_salt("reports_tech_details")
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!(
                    "Scene counts: layers={} • portraits={} • 3d_actors={} • overlay={}",
                    record.flag.visible_layers,
                    record.flag.visible_portraits,
                    record.flag.visible_3d_actors,
                    record.flag.overlay_mode
                ))
                .size(11.5),
            );
            if !record.flag.qa_flag_codes.is_empty() {
                ui.label(
                    RichText::new(format!(
                        "QA Flag Codes: {}",
                        record.flag.qa_flag_codes.join(", ")
                    ))
                    .size(11.5)
                    .color(Color32::from_rgb(252, 208, 128)),
                );
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Repro:").strong().size(11.5));
                ui.add(
                    egui::Label::new(
                        RichText::new(&record.flag.repro_command)
                            .monospace()
                            .size(11.0),
                    )
                    .wrap()
                    .selectable(true),
                );
                if ui.small_button("Copy").clicked() {
                    ctx.copy_text(record.flag.repro_command.clone());
                    state.status_message = "Copied repro command.".to_string();
                }
            });
            if !record.flag.vm_trace_tail.is_empty() {
                if state.cached_trace_bundle.as_deref() != Some(record.bundle_name.as_str()) {
                    state.cached_vm_trace_tail = record.flag.vm_trace_tail.join("\n");
                    state.cached_trace_bundle = Some(record.bundle_name.clone());
                }
                ui.add_space(4.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(12, 16, 26))
                    .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(48, 62, 86)))
                    .corner_radius(4.0)
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("reports_trace_scroll")
                            .max_height(130.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(state.cached_vm_trace_tail.as_str())
                                            .monospace()
                                            .size(10.5),
                                    )
                                    .wrap()
                                    .selectable(true),
                                );
                            });
                    });
            }
        });
}

fn record_display_title(flag: &HumanBugFlag) -> String {
    if let Some(ref title) = flag.title {
        let trimmed = title.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    format!(
        "{} · {}#{}",
        flag.category.label(),
        flag.script_stem,
        flag.pc
    )
}

fn severity_colors(severity: HumanFlagSeverity) -> (Color32, Color32) {
    match severity {
        HumanFlagSeverity::High => (
            Color32::from_rgb(104, 32, 36),
            Color32::from_rgb(255, 178, 178),
        ),
        HumanFlagSeverity::Medium => (
            Color32::from_rgb(92, 64, 22),
            Color32::from_rgb(252, 214, 128),
        ),
        HumanFlagSeverity::Low => (
            Color32::from_rgb(28, 62, 94),
            Color32::from_rgb(156, 216, 255),
        ),
    }
}

fn status_colors(status: ReviewStatus) -> (Color32, Color32) {
    match status {
        ReviewStatus::Pending => (
            Color32::from_rgb(56, 62, 76),
            Color32::from_rgb(214, 222, 236),
        ),
        ReviewStatus::ConfirmedFix => (
            Color32::from_rgb(86, 52, 24),
            Color32::from_rgb(255, 206, 138),
        ),
        ReviewStatus::ApprovedFalsePositive => (
            Color32::from_rgb(44, 54, 72),
            Color32::from_rgb(174, 194, 220),
        ),
        ReviewStatus::Deferred => (
            Color32::from_rgb(66, 48, 86),
            Color32::from_rgb(216, 186, 250),
        ),
        ReviewStatus::VerifiedFixed => (
            Color32::from_rgb(22, 82, 54),
            Color32::from_rgb(146, 245, 194),
        ),
    }
}

fn reference_emulator_colors(emu: &str) -> (Color32, Color32) {
    match emu.to_ascii_lowercase().as_str() {
        "ppsspp" => (
            Color32::from_rgb(58, 42, 92),
            Color32::from_rgb(218, 188, 255),
        ),
        "rpcs3" => (
            Color32::from_rgb(28, 66, 88),
            Color32::from_rgb(158, 224, 252),
        ),
        "vita3k" => (
            Color32::from_rgb(24, 72, 74),
            Color32::from_rgb(152, 240, 232),
        ),
        _ => (
            Color32::from_rgb(54, 62, 78),
            Color32::from_rgb(206, 218, 236),
        ),
    }
}

fn draw_badge_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).color(fg));
        });
}

fn paint_overlay_tag(ui: &egui::Ui, pos: egui::Pos2, label: &str, align: egui::Align2) {
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        egui::FontId::proportional(10.5),
        Color32::from_rgb(235, 245, 255),
    );
    let pad = Vec2::new(6.0, 2.0);
    let size = galley.size() + pad * 2.0;
    let min = match align {
        egui::Align2::RIGHT_TOP => egui::pos2(pos.x - size.x, pos.y),
        _ => pos,
    };
    let rect = egui::Rect::from_min_size(min, size);
    ui.painter()
        .rect_filled(rect, 3.0, Color32::from_rgba_unmultiplied(12, 18, 30, 215));
    ui.painter().galley(rect.min + pad, galley, Color32::WHITE);
}

fn truncate_with_ellipsis(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    if max_chars == 1 {
        return "…".to_string();
    }
    let prefix: String = text.chars().take(max_chars - 1).collect();
    format!("{}…", prefix.trim_end())
}

fn fit_aspect_size(dims: [u32; 2], max_w: f32, max_h: f32) -> Vec2 {
    let (nat_w, nat_h) = if dims[0] > 0 && dims[1] > 0 {
        (dims[0] as f32, dims[1] as f32)
    } else {
        (16.0, 9.0)
    };
    let scale = (max_w / nat_w).min(max_h / nat_h).max(0.0);
    Vec2::new(nat_w * scale, nat_h * scale)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_flag(
        bug_key: &str,
        disc_id: &str,
        script_stem: &str,
        title: Option<&str>,
        severity: HumanFlagSeverity,
        status: ReviewStatus,
        note: &str,
    ) -> HumanBugFlag {
        HumanBugFlag {
            bug_key: bug_key.to_string(),
            created_at_unix_secs: 1_700_000_000,
            disc_id: disc_id.to_string(),
            generation: "Gen2_1".to_string(),
            overlay_mode: "None".to_string(),
            script_id: 3,
            script_stem: script_stem.to_string(),
            pc: 42,
            category: HumanFlagCategory::PortraitAlignment,
            severity,
            note: note.to_string(),
            visible_layers: 2,
            visible_portraits: 1,
            visible_3d_actors: 0,
            qa_flag_codes: vec!["pixel_clipped_alpha".to_string()],
            vm_trace_tail: vec!["3:42 OP 0x10".to_string()],
            repro_command: format!(
                "cargo run --release -p ogw-cli -- diagnose <path-to-iso> --script {script_stem} --steps 200 --trace-vm"
            ),
            clean_screenshot: "clean.png".to_string(),
            annotated_screenshot: "annotated.png".to_string(),
            title: title.map(ToOwned::to_owned),
            status,
            updated_at_unix_secs: 1_700_000_000,
            ppsspp_screenshot: None,
            reference_emulator: None,
            compare_screenshot: None,
            github_issue_url: None,
        }
    }

    fn sample_record(
        name: &str,
        flag: HumanBugFlag,
        has_clean: bool,
        has_annotated: bool,
        has_ppsspp: bool,
        has_compare: bool,
    ) -> HumanFlagBundleRecord {
        let dir = PathBuf::from(format!("diagnostics/human-flags/{name}"));
        HumanFlagBundleRecord {
            clean_image_path: has_clean.then(|| dir.join("clean.png")),
            annotated_image_path: has_annotated.then(|| dir.join("annotated.png")),
            ppsspp_image_path: has_ppsspp.then(|| dir.join("ppsspp.png")),
            compare_image_path: has_compare.then(|| dir.join("compare.png")),
            bundle_dir: dir,
            bundle_name: name.to_string(),
            flag,
        }
    }

    #[test]
    fn filters_records_by_search_status_severity_and_reference_emulator() {
        let legacy_ppsspp = sample_record(
            "b1",
            sample_flag(
                "aaaa1111bbbb2222",
                "ULJS-00293",
                "sc001",
                Some("Portrait clipped on left"),
                HumanFlagSeverity::High,
                ReviewStatus::ConfirmedFix,
                "Shifted relative to reference",
            ),
            true,
            true,
            true,
            true,
        );
        let mut rpcs3_flag = sample_flag(
            "bbbb2222cccc3333",
            "BLJS-10238",
            "sc004",
            Some("Shader seam"),
            HumanFlagSeverity::Medium,
            ReviewStatus::Pending,
            "Lighting mismatch",
        );
        rpcs3_flag.ppsspp_screenshot = Some("ppsspp.png".to_string());
        rpcs3_flag.reference_emulator = Some("RPCS3".to_string());
        let rpcs3 = sample_record("b2", rpcs3_flag, true, true, true, true);

        let mut vita3k_flag = sample_flag(
            "eeee5555ffff6666",
            "PCSG-00123",
            "sc007",
            Some("Font baseline"),
            HumanFlagSeverity::Medium,
            ReviewStatus::Pending,
            "Text slightly low",
        );
        vita3k_flag.ppsspp_screenshot = Some("ppsspp.png".to_string());
        vita3k_flag.reference_emulator = Some("Vita3K".to_string());
        let vita3k = sample_record("b3", vita3k_flag, true, true, true, true);

        let no_ref = sample_record(
            "b4",
            sample_flag(
                "cccc3333dddd4444",
                "NPJH-50568",
                "sc009",
                None,
                HumanFlagSeverity::Low,
                ReviewStatus::Pending,
                "Minor offset",
            ),
            true,
            true,
            false,
            false,
        );
        let records = vec![legacy_ppsspp, rpcs3, vita3k, no_ref];

        assert_eq!(
            filter_report_records(&records, "", None, None, ReferenceEmulatorFilter::All).len(),
            4
        );
        assert_eq!(
            filter_report_records(
                &records,
                "",
                Some(ReviewStatus::ConfirmedFix),
                None,
                ReferenceEmulatorFilter::All
            )
            .len(),
            1
        );
        assert_eq!(
            filter_report_records(
                &records,
                "",
                None,
                Some(HumanFlagSeverity::Low),
                ReferenceEmulatorFilter::All
            )
            .len(),
            1
        );
        assert_eq!(
            filter_report_records(
                &records,
                "",
                None,
                None,
                ReferenceEmulatorFilter::AnyReference
            )
            .len(),
            3
        );
        let ppsspp_only =
            filter_report_records(&records, "", None, None, ReferenceEmulatorFilter::Ppsspp);
        assert_eq!(ppsspp_only.len(), 1);
        assert_eq!(ppsspp_only[0].bundle_name, "b1");

        let rpcs3_only =
            filter_report_records(&records, "", None, None, ReferenceEmulatorFilter::Rpcs3);
        assert_eq!(rpcs3_only.len(), 1);
        assert_eq!(rpcs3_only[0].bundle_name, "b2");

        let vita3k_only =
            filter_report_records(&records, "", None, None, ReferenceEmulatorFilter::Vita3k);
        assert_eq!(vita3k_only.len(), 1);
        assert_eq!(vita3k_only[0].bundle_name, "b3");

        let by_emu_search =
            filter_report_records(&records, "vita3k", None, None, ReferenceEmulatorFilter::All);
        assert_eq!(by_emu_search.len(), 1);
        assert_eq!(by_emu_search[0].bundle_name, "b3");

        let by_legacy_emu_search =
            filter_report_records(&records, "ppsspp", None, None, ReferenceEmulatorFilter::All);
        assert_eq!(by_legacy_emu_search.len(), 1);
        assert_eq!(by_legacy_emu_search[0].bundle_name, "b1");

        let by_rpcs3_search =
            filter_report_records(&records, "rpcs3", None, None, ReferenceEmulatorFilter::All);
        assert_eq!(by_rpcs3_search.len(), 1);
        assert_eq!(by_rpcs3_search[0].bundle_name, "b2");

        let by_script =
            filter_report_records(&records, "sc009", None, None, ReferenceEmulatorFilter::All);
        assert_eq!(by_script.len(), 1);
        assert_eq!(by_script[0].bundle_name, "b4");

        let by_title = filter_report_records(
            &records,
            "clipped",
            None,
            None,
            ReferenceEmulatorFilter::All,
        );
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].bundle_name, "b1");
    }

    #[test]
    fn tracks_draft_dirty_state_including_reference_emulator() {
        let flag = sample_flag(
            "1111222233334444",
            "ULJS-00293",
            "sc002",
            Some("Initial title"),
            HumanFlagSeverity::Medium,
            ReviewStatus::Pending,
            "Initial note",
        );
        let rec = sample_record("b1", flag.clone(), true, true, true, false);
        let mut state = ReportsUiState {
            records: vec![rec.clone()],
            selected_bundle: Some("b1".to_string()),
            ..ReportsUiState::default()
        };
        state.sync_draft_from_selected(true);
        assert!(!state.draft_dirty);
        assert_eq!(state.draft_reference_emulator.as_deref(), Some("PPSSPP"));

        state.draft_note = "Updated note".to_string();
        state.recompute_draft_dirty(&rec);
        assert!(state.draft_dirty);

        state.sync_draft_from_selected(true);
        assert!(!state.draft_dirty);

        state.draft_reference_emulator = Some("RPCS3".to_string());
        state.recompute_draft_dirty(&rec);
        assert!(state.draft_dirty);
        assert_eq!(
            state.build_draft_flag(&flag).reference_emulator.as_deref(),
            Some("RPCS3")
        );

        state.sync_draft_from_selected(true);
        state.draft_status = ReviewStatus::ConfirmedFix;
        state.recompute_draft_dirty(&rec);
        assert!(state.draft_dirty);
        assert_eq!(
            state.build_draft_flag(&flag).status,
            ReviewStatus::ConfirmedFix
        );
    }

    #[test]
    fn builds_clean_screenshot_names_labels_and_slugs_for_all_emulators() {
        assert_eq!(
            clean_screenshot_upload_filename("ULJS-00293", "abcd1234ef567890", "compare"),
            "ULJS-00293_abcd1234ef567890_compare.png"
        );
        assert_eq!(
            clean_screenshot_upload_filename("../bad disc", "key/1", "PPSSPP Ref"),
            "bad_disc_key_1_ppsspp_ref.png"
        );

        assert_eq!(
            ReportImageView::Reference.label_for_emulator("PPSSPP"),
            "PPSSPP Ref"
        );
        assert_eq!(
            ReportImageView::Reference.label_for_emulator("RPCS3"),
            "RPCS3 Ref"
        );
        assert_eq!(
            ReportImageView::Reference.label_for_emulator("Vita3K"),
            "Vita3K Ref"
        );

        assert_eq!(screenshot_kind_slug("PPSSPP Reference", 1), "ppsspp");
        assert_eq!(screenshot_kind_slug("RPCS3 Reference", 1), "rpcs3");
        assert_eq!(screenshot_kind_slug("Vita3K Reference", 1), "vita3k");
        assert_eq!(screenshot_kind_slug("Custom Reference", 1), "reference");

        let base_flag = sample_flag(
            "abcd1234ef567890",
            "ULJS-00293",
            "sc001",
            None,
            HumanFlagSeverity::High,
            ReviewStatus::Pending,
            "",
        );

        for (emu_opt, expected_emu, expected_slug) in [
            (None, "PPSSPP", "ppsspp"),
            (Some("RPCS3"), "RPCS3", "rpcs3"),
            (Some("Vita3K"), "Vita3K", "vita3k"),
        ] {
            let mut flag = base_flag.clone();
            flag.ppsspp_screenshot = Some("ppsspp.png".to_string());
            flag.reference_emulator = emu_opt.map(ToOwned::to_owned);

            let with_compare = sample_record("b_cmp", flag.clone(), true, true, true, true);
            let compare_files = build_issue_screenshot_files(&with_compare);
            assert_eq!(compare_files.len(), 2);
            assert_eq!(
                compare_files[0].0,
                format!("Side-by-Side (Engine vs {expected_emu})")
            );
            assert_eq!(screenshot_kind_slug(&compare_files[0].0, 0), "compare");
            assert!(compare_files[1].0.contains("Annotated"));

            let pair_record = sample_record("b_pair", flag, true, true, true, false);
            let pair_files = build_issue_screenshot_files(&pair_record);
            assert_eq!(pair_files.len(), 2);
            assert_eq!(pair_files[0].0, "OpenGuyzware");
            assert_eq!(pair_files[1].0, format!("{expected_emu} Reference"));
            assert_eq!(screenshot_kind_slug(&pair_files[1].0, 1), expected_slug);
        }
    }

    #[test]
    fn builds_clean_room_preview_redacting_local_paths() {
        let flag = sample_flag(
            "deadbeef01020304",
            "ULJS-00293",
            "sc004",
            Some("Offset near /Users/alice/roms/game.iso"),
            HumanFlagSeverity::High,
            ReviewStatus::ConfirmedFix,
            "Seen in /Users/alice/Desktop/shot.png during chapter start",
        );
        let (title, body) = build_clean_room_issue_preview(&flag);
        assert!(title.starts_with("[ULJS-00293]"));
        assert!(!title.contains("/Users/alice"));
        assert!(!body.contains("/Users/alice"));
        assert!(body.contains("<local-path>"));
        assert!(body.contains("<!-- ogw-bug-key: deadbeef01020304 -->"));
    }

    #[test]
    fn validates_github_repo_and_release_tag_inputs() {
        assert!(is_valid_gh_repo("lasscat/OpenGuyzware"));
        assert!(!is_valid_gh_repo("not-a-repo"));
        assert!(!is_valid_gh_repo("a/b/c"));
        assert!(!is_valid_gh_repo("owner/repo --bad"));
        assert!(is_valid_release_tag("audit-screenshots"));
        assert!(!is_valid_release_tag("tag with spaces"));
        assert!(!is_valid_release_tag(""));
    }
}
