use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Color32, RichText, Vec2};
use ogw_engine::{
    inspect_community_patch, install_community_patch_for_game, load_patch_credit_docs,
    match_patch_to_library, GameLibrary, GameLibraryEntry, InspectedCommunityPatch,
    InstalledLanguagePatch, PatchCreditDoc, PatchInstallOutcome, PatchInstallProgress,
    PatchMatchResult,
};

/// Message streamed from the background patch installation worker thread.
pub(crate) enum PatchWorkerMsg {
    Progress(PatchInstallProgress),
    Done(Box<std::result::Result<PatchInstallOutcome, String>>),
}

/// Result emitted when background patch inspection & library matching finishes.
pub(crate) struct PatchInspectOutcome {
    pub(crate) path: PathBuf,
    pub(crate) explicit_series_id: Option<String>,
    pub(crate) auto_reload_playing: bool,
    pub(crate) result:
        std::result::Result<(InspectedCommunityPatch, Option<PatchMatchResult>), String>,
}

/// Active non-blocking community patch inspection running on a worker thread.
pub(crate) struct PatchInspectJob {
    pub(crate) filename: String,
    rx: Receiver<PatchInspectOutcome>,
}

/// Active non-blocking community patch installation running on a worker thread.
pub(crate) struct PatchInstallJob {
    pub(crate) target_series_id: String,
    pub(crate) target_title: String,
    pub(crate) patch_filename: String,
    pub(crate) progress: PatchInstallProgress,
    pub(crate) auto_reload_playing: bool,
    rx: Receiver<PatchWorkerMsg>,
}

/// Shown when a dropped patch could match multiple games in the user's library.
pub(crate) struct PendingPatchTargetPicker {
    pub(crate) inspected: InspectedCommunityPatch,
    pub(crate) candidates: Vec<(String, String)>,
    pub(crate) auto_reload_playing: bool,
}

/// Read-only viewer displaying preserved community README / CREDITS / LICENSE / FILE_ID.DIZ docs.
pub(crate) struct PatchCreditsModal {
    pub(crate) game_title: String,
    pub(crate) patch: InstalledLanguagePatch,
    pub(crate) docs: Vec<PatchCreditDoc>,
    pub(crate) selected_doc: usize,
}

/// Informational modal shown after successful patch installation or when user guidance is needed.
pub(crate) struct PatchNoticeModal {
    pub(crate) title: String,
    pub(crate) is_error: bool,
    pub(crate) summary: String,
    pub(crate) detail_lines: Vec<String>,
    pub(crate) installed_series_id: Option<String>,
    pub(crate) installed_patch_id: Option<String>,
}

/// Actions emitted by [`render_patch_overlays`].
#[derive(Debug, Clone)]
pub(crate) enum PatchModalAction {
    ConfirmTargetGame(String),
    LaunchInstalledGame(String),
    OpenPatchCredits(String, String),
}

/// Holds all drag-and-drop hover state, background patch installer state, and patch modals.
#[derive(Default)]
pub(crate) struct PatchUiState {
    pub(crate) hovered_files: Vec<PathBuf>,
    pub(crate) inspect_job: Option<PatchInspectJob>,
    pub(crate) active_job: Option<PatchInstallJob>,
    pub(crate) pending_picker: Option<PendingPatchTargetPicker>,
    pub(crate) credits_modal: Option<PatchCreditsModal>,
    pub(crate) notice_modal: Option<PatchNoticeModal>,
}

impl PatchUiState {
    pub(crate) fn has_blocking_modal(&self) -> bool {
        self.inspect_job.is_some()
            || self.active_job.is_some()
            || self.pending_picker.is_some()
            || self.credits_modal.is_some()
            || self.notice_modal.is_some()
    }

    pub(crate) fn start_inspect(
        &mut self,
        path: PathBuf,
        library: GameLibrary,
        preferred_series_id: Option<String>,
        explicit_series_id: Option<String>,
        auto_reload_playing: bool,
    ) {
        let filename = display_basename(&path);
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let result = inspect_community_patch(&path)
                .map(|inspected| {
                    let match_res = if explicit_series_id.is_some() {
                        None
                    } else {
                        Some(match_patch_to_library(
                            &inspected,
                            &library,
                            preferred_series_id.as_deref(),
                        ))
                    };
                    (inspected, match_res)
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(PatchInspectOutcome {
                path,
                explicit_series_id,
                auto_reload_playing,
                result,
            });
        });
        self.inspect_job = Some(PatchInspectJob { filename, rx });
    }

    pub(crate) fn poll_inspect_worker(&mut self) -> Option<PatchInspectOutcome> {
        let job = self.inspect_job.as_mut()?;
        match job.rx.try_recv() {
            Ok(outcome) => {
                self.inspect_job = None;
                Some(outcome)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                let filename = job.filename.clone();
                self.inspect_job = None;
                Some(PatchInspectOutcome {
                    path: PathBuf::from(filename),
                    explicit_series_id: None,
                    auto_reload_playing: false,
                    result: Err("patch inspection worker stopped unexpectedly".into()),
                })
            }
        }
    }

    pub(crate) fn start_install(
        &mut self,
        inspected: InspectedCommunityPatch,
        game: GameLibraryEntry,
        patches_root: PathBuf,
        auto_reload_playing: bool,
    ) {
        let (tx, rx) = mpsc::channel();
        let target_series_id = game.logical_series_id.clone();
        let target_title = game.title.clone();
        let patch_filename = inspected.source_filename.clone();

        std::thread::spawn(move || {
            let result =
                install_community_patch_for_game(&inspected, &game, &patches_root, |progress| {
                    let _ = tx.send(PatchWorkerMsg::Progress(progress));
                })
                .map_err(|e| e.to_string());
            let _ = tx.send(PatchWorkerMsg::Done(Box::new(result)));
        });

        self.active_job = Some(PatchInstallJob {
            target_series_id,
            target_title,
            patch_filename: patch_filename.clone(),
            progress: PatchInstallProgress {
                stage: format!("Starting {patch_filename}..."),
                fraction: 0.01,
            },
            auto_reload_playing,
            rx,
        });
    }

    /// Polls the background worker without blocking; returns `Some((result, auto_reload_playing))`
    /// once the job finishes.
    pub(crate) fn poll_worker(
        &mut self,
    ) -> Option<(std::result::Result<PatchInstallOutcome, String>, bool)> {
        let job = self.active_job.as_mut()?;
        let mut finished = None;
        loop {
            match job.rx.try_recv() {
                Ok(PatchWorkerMsg::Progress(p)) => {
                    job.progress = p;
                }
                Ok(PatchWorkerMsg::Done(res)) => {
                    finished = Some((*res, job.auto_reload_playing));
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    finished = Some((
                        Err("patch installation worker stopped unexpectedly".into()),
                        job.auto_reload_playing,
                    ));
                    break;
                }
            }
        }
        if finished.is_some() {
            self.active_job = None;
        }
        finished
    }

    pub(crate) fn open_credits(&mut self, game_title: String, patch: InstalledLanguagePatch) {
        let docs = load_patch_credit_docs(&patch);
        self.credits_modal = Some(PatchCreditsModal {
            game_title,
            patch,
            docs,
            selected_doc: 0,
        });
    }
}

/// Renders the drag-and-drop overlay, live patch progress modal, target-game picker,
/// community credits/README viewer, and install summary/guidance modal across all app modes.
pub(crate) fn render_patch_overlays(
    ctx: &egui::Context,
    state: &mut PatchUiState,
    library: &GameLibrary,
) -> Option<PatchModalAction> {
    let mut action: Option<PatchModalAction> = None;

    // 1. Live translucent drop-zone banner when dragging files over the window.
    if !state.hovered_files.is_empty() {
        let screen = ctx.screen_rect();
        egui::Area::new(egui::Id::new("ogw_drag_drop_overlay"))
            .fixed_pos(screen.min)
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                let painter = ui.painter();
                painter.rect_filled(
                    screen,
                    0.0,
                    Color32::from_rgba_unmultiplied(10, 18, 34, 205),
                );
                let inner = screen.shrink(22.0);
                painter.rect_stroke(
                    inner,
                    12.0,
                    egui::Stroke::new(3.0_f32, Color32::from_rgb(95, 215, 255)),
                    egui::StrokeKind::Inside,
                );

                let label_hint = describe_hovered_drop(&state.hovered_files);
                painter.text(
                    inner.center() - Vec2::new(0.0, 22.0),
                    egui::Align2::CENTER_CENTER,
                    "Drop to Install Community Language Patch — or Add Game ISO",
                    egui::FontId::proportional(21.0),
                    Color32::from_rgb(175, 232, 255),
                );
                painter.text(
                    inner.center() + Vec2::new(0.0, 10.0),
                    egui::Align2::CENTER_CENTER,
                    label_hint,
                    egui::FontId::proportional(14.0),
                    Color32::from_rgb(225, 240, 255),
                );
                painter.text(
                    inner.center() + Vec2::new(0.0, 38.0),
                    egui::Align2::CENTER_CENTER,
                    "Supports .zip, .xdelta / .vcdiff / .patch, .ppf, .bps, .ups, .ips, .tar.gz, JSON packs, .iso, and .ttf/.otf fonts — non-destructive",
                    egui::FontId::proportional(11.5),
                    Color32::from_rgb(155, 190, 220),
                );
            });
    }

    // 1b. Non-blocking background patch inspection modal.
    if let Some(ref job) = state.inspect_job {
        egui::Window::new("Inspecting Community Language Patch")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([440.0, 115.0])
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.add(egui::Spinner::new());
                    ui.label(RichText::new("Inspecting patch...").strong().size(14.0));
                });
                ui.add_space(6.0);
                ui.label(RichText::new(&job.filename).weak().size(12.0));
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Checking patch format, attribution docs, and matching clean disc dumps in the background.",
                    )
                    .weak()
                    .size(11.0),
                );
            });
    }

    // 2. Non-blocking background patch installation progress modal.
    if let Some(ref job) = state.active_job {
        egui::Window::new("Installing Community Language Patch")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([460.0, 155.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("Target Game: {}", job.target_title))
                        .strong()
                        .size(14.0),
                );
                ui.label(
                    RichText::new(format!(
                        "Patch: {} ({})",
                        job.patch_filename, job.target_series_id
                    ))
                    .weak()
                    .size(12.0),
                );
                ui.add_space(10.0);
                ui.add(
                    egui::ProgressBar::new(job.progress.fraction.clamp(0.0, 1.0))
                        .show_percentage(),
                );
                ui.add_space(6.0);
                ui.label(RichText::new(&job.progress.stage).size(12.0));
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Your original clean Japanese disc dump is never modified. Community credits & rules are preserved.",
                    )
                    .weak()
                    .size(11.0),
                );
            });
    }

    // 3. Target-game picker modal when a dropped patch matches multiple games or carries no ID.
    let mut close_picker = false;
    if let Some(ref picker) = state.pending_picker {
        let mut open = true;
        egui::Window::new("Choose Game for Community Patch")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([480.0, 320.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(&picker.inspected.source_filename)
                        .strong()
                        .size(14.0),
                );
                ui.label(
                    RichText::new(format!(
                        "Format: {} • Language: {}",
                        picker.inspected.format_label, picker.inspected.attribution.language
                    ))
                    .weak()
                    .size(12.0),
                );
                if let Some(ref authors) = picker.inspected.attribution.authors {
                    ui.label(
                        RichText::new(format!("Credits: {authors}"))
                            .size(12.0)
                            .color(Color32::from_rgb(175, 225, 255)),
                    );
                }
                if let Some(ref summary) = picker.inspected.attribution.credits_summary {
                    ui.add_space(4.0);
                    ui.label(RichText::new(summary).weak().size(11.0));
                }
                ui.separator();
                ui.label("Select which game in your library should receive this patch:");
                ui.add_space(6.0);

                egui::ScrollArea::vertical()
                    .max_height(155.0)
                    .show(ui, |ui| {
                        for (sid, reason) in &picker.candidates {
                            let label = library
                                .find_game(sid)
                                .map(|g| format!("{} [{}]", g.title, g.logical_series_id))
                                .unwrap_or_else(|| format!("{reason} [{sid}]"));
                            if ui
                                .add_sized([ui.available_width(), 28.0], egui::Button::new(label))
                                .clicked()
                            {
                                action = Some(PatchModalAction::ConfirmTargetGame(sid.clone()));
                            }
                            ui.add_space(4.0);
                        }
                    });
                ui.separator();
                if ui.button("Cancel").clicked() {
                    close_picker = true;
                }
            });
        if !open || close_picker {
            state.pending_picker = None;
        }
    }

    // 4. Community Patch Credits / README / Rules modal.
    if let Some(ref mut modal) = state.credits_modal {
        let mut open = true;
        egui::Window::new(format!("Patch Credits & Rules — {}", modal.patch.display_name))
            .open(&mut open)
            .collapsible(false)
            .resizable(true)
            .default_size([560.0, 420.0])
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "{} • {} ({})",
                        modal.game_title, modal.patch.language, modal.patch.format_label
                    ))
                    .strong()
                    .size(13.5),
                );
                ui.horizontal_wrapped(|ui| {
                    if let Some(ref ver) = modal.patch.version {
                        ui.label(RichText::new(format!("Version: {ver}")).weak().size(12.0));
                    }
                    if let Some(ref authors) = modal.patch.authors {
                        ui.label(
                            RichText::new(format!("By: {authors}"))
                                .size(12.0)
                                .color(Color32::from_rgb(160, 225, 255)),
                        );
                    }
                    if !modal.patch.target_disc_ids.is_empty() {
                        ui.label(
                            RichText::new(format!(
                                "Disc(s): {}",
                                modal.patch.target_disc_ids.join(", ")
                            ))
                            .weak()
                            .size(11.5),
                        );
                    }
                });
                ui.label(
                    RichText::new(
                        "OpenGuyzware preserves community patch documentation verbatim and never modifies your original disc dump.",
                    )
                    .weak()
                    .size(11.0),
                );
                ui.separator();

                if modal.docs.is_empty() {
                    ui.label(
                        RichText::new(
                            "This patch file did not bundle a README or metadata block. Please refer to the translation team's release page for full credits and rules.",
                        )
                        .weak(),
                    );
                } else {
                    if modal.docs.len() > 1 {
                        ui.horizontal_wrapped(|ui| {
                            for (i, doc) in modal.docs.iter().enumerate() {
                                ui.selectable_value(&mut modal.selected_doc, i, &doc.filename);
                            }
                        });
                        ui.separator();
                    }
                    let idx = modal.selected_doc.min(modal.docs.len() - 1);
                    let doc = &modal.docs[idx];
                    egui::ScrollArea::vertical()
                        .max_height(280.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&doc.content).monospace().size(11.5),
                                )
                                .wrap(),
                            );
                        });
                }
            });
        if !open {
            state.credits_modal = None;
        }
    }

    // 5. Post-install success / missing-game guidance / error notice modal.
    let mut close_notice = false;
    if let Some(ref notice) = state.notice_modal {
        let mut open = true;
        egui::Window::new(&notice.title)
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .fixed_size([480.0, 220.0])
            .show(ctx, |ui| {
                let col = if notice.is_error {
                    Color32::from_rgb(255, 160, 140)
                } else {
                    Color32::from_rgb(135, 238, 175)
                };
                ui.label(
                    RichText::new(&notice.summary)
                        .strong()
                        .size(13.5)
                        .color(col),
                );
                ui.add_space(6.0);
                for line in &notice.detail_lines {
                    ui.label(RichText::new(line).size(12.0));
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if let Some(ref sid) = notice.installed_series_id {
                        if ui.button(RichText::new("▶ Launch Now").strong()).clicked() {
                            action = Some(PatchModalAction::LaunchInstalledGame(sid.clone()));
                            close_notice = true;
                        }
                        if let Some(ref pid) = notice.installed_patch_id {
                            if ui.button("View Credits / README").clicked() {
                                action = Some(PatchModalAction::OpenPatchCredits(
                                    sid.clone(),
                                    pid.clone(),
                                ));
                                close_notice = true;
                            }
                        }
                    }
                    if ui.button("Close").clicked() {
                        close_notice = true;
                    }
                });
            });
        if !open || close_notice {
            state.notice_modal = None;
        }
    }

    action
}

fn describe_hovered_drop(paths: &[PathBuf]) -> String {
    if paths.len() == 1 {
        return display_basename(&paths[0]);
    }
    let first = display_basename(&paths[0]);
    format!("{first} (+ {} more)", paths.len() - 1)
}

fn display_basename(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}
