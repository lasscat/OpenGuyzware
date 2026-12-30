use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use egui::{Color32, RichText, TextureId, Vec2};
use ogw_engine::{
    list_vaulted_native_saves, scan_emulator_saves, summarize_series_saves, ConversionFidelity,
    NativeEncryptionStatus, NativeSaveEntry, NativeSavePlatform, NativeVaultEntry, SaveImportMode,
    SaveManager, SeriesSaveSummary,
};
use ogw_gfx::decode_png_rgba;

struct SaveScanResult {
    series_id: String,
    summary: SeriesSaveSummary,
    detected_saves: Vec<NativeSaveEntry>,
    vaulted_saves: Vec<NativeVaultEntry>,
    announce_count: bool,
}

#[derive(Default)]
struct SaveIconCache {
    textures: HashMap<PathBuf, (TextureId, wgpu::Texture, [u32; 2])>,
    failed: HashSet<PathBuf>,
    pending_free_ids: Vec<TextureId>,
}

impl SaveIconCache {
    fn get_or_upload_icon<F>(
        &mut self,
        entry: &NativeSaveEntry,
        upload_rgba: &mut F,
    ) -> Option<(TextureId, [u32; 2])>
    where
        F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
    {
        if let Some((id, _, dims)) = self.textures.get(&entry.dir_path) {
            return Some((*id, *dims));
        }
        if self.failed.contains(&entry.dir_path) {
            return None;
        }
        let png_bytes = entry.icon_png.as_deref()?;
        let Ok(decoded) = decode_png_rgba(png_bytes) else {
            self.failed.insert(entry.dir_path.clone());
            return None;
        };
        let (tex, id) = upload_rgba(decoded.width, decoded.height, &decoded.rgba);
        let dims = [decoded.width, decoded.height];
        self.textures
            .insert(entry.dir_path.clone(), (id, tex, dims));
        Some((id, dims))
    }

    fn clear(&mut self) {
        self.failed.clear();
        for (_, (id, _, _)) in self.textures.drain() {
            self.pending_free_ids.push(id);
        }
    }

    fn drain_pending_free(&mut self) -> Vec<TextureId> {
        std::mem::take(&mut self.pending_free_ids)
    }
}

/// Persistent UI state for the Game Library's portable & native emulator Save Manager modal.
#[derive(Default)]
pub struct SaveManagerModalState {
    pub open: bool,
    pub series_id: String,
    pub series_title: String,
    pub summary: SeriesSaveSummary,
    pub detected_saves: Vec<NativeSaveEntry>,
    pub vaulted_saves: Vec<NativeVaultEntry>,
    pub import_mode: SaveImportMode,
    pub include_settings_on_export: bool,
    pub status_message: String,
    pub error_message: Option<String>,
    icons: SaveIconCache,
    scan_rx: Option<Receiver<SaveScanResult>>,
    confirm_push: Option<(NativeSavePlatform, String)>,
}

impl SaveManagerModalState {
    /// Opens the modal for `series_id` / `series_title`, clears stale messages and confirmation
    /// state, and launches a background scan of save summaries, emulator saves, and vaulted copies.
    pub fn open_for_series(&mut self, series_id: String, series_title: String) {
        let series_changed = !self.series_id.eq_ignore_ascii_case(&series_id);
        self.open = true;
        self.series_id = series_id;
        self.series_title = series_title;
        self.status_message.clear();
        self.error_message = None;
        self.confirm_push = None;
        if series_changed {
            self.icons.clear();
            self.summary = SeriesSaveSummary::default();
            self.detected_saves.clear();
            self.vaulted_saves.clear();
        }
        self.start_refresh_async(false);
    }

    /// Synchronously re-scans local save summaries, detected PPSSPP/RPCS3/Vita3K saves, and
    /// vaulted native saves for the active series, clearing any stale push confirmation state.
    #[allow(dead_code)]
    pub fn refresh(&mut self) {
        self.confirm_push = None;
        self.scan_rx = None;
        self.icons.clear();
        if self.series_id.trim().is_empty() {
            self.summary = SeriesSaveSummary::default();
            self.detected_saves.clear();
            self.vaulted_saves.clear();
            return;
        }
        let mgr = SaveManager::default_for_series(&self.series_id);
        self.summary = summarize_series_saves(&self.series_id, &mgr);
        self.detected_saves = scan_emulator_saves(Some(&self.series_id), &[], false);
        self.vaulted_saves = list_vaulted_native_saves(&mgr);
    }

    /// Starts a non-blocking background scan of emulator saves, vaulted native saves, and summaries.
    pub fn start_refresh_async(&mut self, announce_count: bool) {
        self.confirm_push = None;
        let sid = self.series_id.clone();
        if sid.trim().is_empty() {
            self.scan_rx = None;
            self.icons.clear();
            self.summary = SeriesSaveSummary::default();
            self.detected_saves.clear();
            self.vaulted_saves.clear();
            return;
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mgr = SaveManager::default_for_series(&sid);
            let summary = summarize_series_saves(&sid, &mgr);
            let detected_saves = scan_emulator_saves(Some(&sid), &[], false);
            let vaulted_saves = list_vaulted_native_saves(&mgr);
            let _ = tx.send(SaveScanResult {
                series_id: sid,
                summary,
                detected_saves,
                vaulted_saves,
                announce_count,
            });
        });
        self.scan_rx = Some(rx);
    }

    /// Returns `true` while a background emulator save scan is running.
    pub fn is_scanning(&self) -> bool {
        self.scan_rx.is_some()
    }

    /// Non-blockingly polls the background save scan worker; returns `true` if state changed.
    pub fn poll_scan(&mut self) -> bool {
        let Some(ref rx) = self.scan_rx else {
            return false;
        };
        match rx.try_recv() {
            Ok(res) => {
                self.scan_rx = None;
                if !res.series_id.eq_ignore_ascii_case(&self.series_id) {
                    return false;
                }
                self.icons.clear();
                self.summary = res.summary;
                self.detected_saves = res.detected_saves;
                self.vaulted_saves = res.vaulted_saves;
                if res.announce_count {
                    let count = self.detected_saves.len();
                    let sid = res.series_id;
                    self.set_status(format!("Found {count} emulator save folder(s) for {sid}."));
                }
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.scan_rx = None;
                self.set_error("Emulator save scan stopped unexpectedly.");
                true
            }
        }
    }

    /// Drains invalidated `egui::TextureId`s so the GPU renderer can free them safely.
    pub fn drain_pending_free(&mut self) -> Vec<TextureId> {
        self.icons.drain_pending_free()
    }

    /// Displays an informational/success status message and clears any active error banner.
    pub fn set_status(&mut self, msg: impl Into<String>) {
        self.status_message = msg.into();
        self.error_message = None;
    }

    /// Displays an error message inside the modal without closing it.
    pub fn set_error(&mut self, err: impl Into<String>) {
        self.error_message = Some(err.into());
    }

    /// Closes the modal and cancels pending push confirmation while keeping cached icon
    /// textures warm for reopening the same series.
    pub fn close(&mut self) {
        self.open = false;
        self.confirm_push = None;
    }
}

/// User actions emitted by [`render_save_manager_modal`].
#[derive(Debug, Clone)]
pub enum SaveManagerAction {
    RescanEmulators,
    ExportBundle {
        series_id: String,
        include_settings: bool,
    },
    ImportBundleFile {
        series_id: String,
        mode: SaveImportMode,
    },
    ImportNativeFolder {
        series_id: String,
        mode: SaveImportMode,
    },
    ImportDetectedNative {
        series_id: String,
        dir_path: PathBuf,
        mode: SaveImportMode,
    },
    PushVaultToEmulator {
        series_id: String,
        platform: NativeSavePlatform,
        folder_name: String,
    },
}

/// Returns `(label, background, foreground)` colors for a [`NativeSavePlatform`] badge.
pub fn platform_badge_info(platform: NativeSavePlatform) -> (&'static str, Color32, Color32) {
    match platform {
        NativeSavePlatform::Psp => (
            "PPSSPP",
            Color32::from_rgb(24, 92, 118),
            Color32::from_rgb(220, 246, 255),
        ),
        NativeSavePlatform::Ps3 => (
            "RPCS3",
            Color32::from_rgb(45, 78, 155),
            Color32::from_rgb(225, 240, 255),
        ),
        NativeSavePlatform::Vita => (
            "Vita3K",
            Color32::from_rgb(92, 56, 132),
            Color32::from_rgb(235, 218, 255),
        ),
    }
}

/// Returns `(label, background, foreground)` colors for a [`NativeEncryptionStatus`] badge.
pub fn encryption_badge_info(status: NativeEncryptionStatus) -> (&'static str, Color32, Color32) {
    match status {
        NativeEncryptionStatus::Decrypted => (
            "Decrypted",
            Color32::from_rgb(24, 84, 54),
            Color32::from_rgb(148, 246, 186),
        ),
        NativeEncryptionStatus::PspKirkEncrypted => (
            "PSP Encrypted",
            Color32::from_rgb(112, 58, 24),
            Color32::from_rgb(255, 206, 138),
        ),
        NativeEncryptionStatus::Ps3PfdProtected => (
            "PS3 Protected",
            Color32::from_rgb(112, 52, 30),
            Color32::from_rgb(255, 198, 148),
        ),
        NativeEncryptionStatus::VitaPfsEncrypted => (
            "Vita Encrypted",
            Color32::from_rgb(112, 46, 56),
            Color32::from_rgb(255, 186, 196),
        ),
        NativeEncryptionStatus::Unknown => (
            "Unknown",
            Color32::from_rgb(76, 68, 42),
            Color32::from_rgb(238, 222, 160),
        ),
    }
}

/// Returns `(label, background, foreground)` colors for a [`ConversionFidelity`] badge.
pub fn fidelity_badge_info(fidelity: ConversionFidelity) -> (&'static str, Color32, Color32) {
    match fidelity {
        ConversionFidelity::Full => (
            "Full",
            Color32::from_rgb(28, 88, 66),
            Color32::from_rgb(150, 248, 205),
        ),
        ConversionFidelity::SystemOnly => (
            "System Only",
            Color32::from_rgb(38, 72, 110),
            Color32::from_rgb(172, 220, 255),
        ),
        ConversionFidelity::MetadataAndRawArchive => (
            "Metadata & Raw Archive",
            Color32::from_rgb(62, 58, 88),
            Color32::from_rgb(214, 206, 248),
        ),
    }
}

/// Renders the resizable Save Manager modal window for portable `.ogwsave.zip` bundles and
/// native PPSSPP / RPCS3 / Vita3K saves.
pub fn render_save_manager_modal<F>(
    ctx: &egui::Context,
    state: &mut SaveManagerModalState,
    mut upload_rgba: F,
) -> Option<SaveManagerAction>
where
    F: FnMut(u32, u32, &[u8]) -> (wgpu::Texture, TextureId),
{
    if !state.open {
        return None;
    }

    let mut action: Option<SaveManagerAction> = None;
    let mut open = state.open;
    let title = if state.series_title.is_empty() {
        format!("Saves & Emulator Manager — {}", state.series_id)
    } else {
        format!(
            "Saves & Emulator Manager — {} [{}]",
            state.series_title, state.series_id
        )
    };

    egui::Window::new(title)
        .id(egui::Id::new("ogw_save_manager_modal"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_size([760.0, 560.0])
        .min_size([560.0, 400.0])
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            // Current OpenGuyzware save summary strip
            render_summary_banner(ui, &state.summary);
            ui.add_space(6.0);

            // Toolbar
            let exportable = has_exportable_data(&state.summary);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Mode:").strong().size(12.0));
                ui.selectable_value(&mut state.import_mode, SaveImportMode::Merge, "Merge")
                    .on_hover_text(
                        "Union-merge system.json progress and keep existing slots not in the import",
                    );
                ui.selectable_value(&mut state.import_mode, SaveImportMode::Replace, "Replace")
                    .on_hover_text(
                        "Back up current saves under backups/ then replace slots, quicksave, and system.json",
                    );

                ui.separator();
                ui.checkbox(&mut state.include_settings_on_export, "Include settings.json")
                    .on_hover_text("Bundle display/audio preferences alongside saves when exporting");
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                let export_btn = egui::Button::new("Export .ogwsave.zip…");
                if ui
                    .add_enabled(exportable, export_btn)
                    .on_disabled_hover_text("No local OpenGuyzware saves or vaulted native folders to export yet")
                    .clicked()
                {
                    action = Some(SaveManagerAction::ExportBundle {
                        series_id: state.series_id.clone(),
                        include_settings: state.include_settings_on_export,
                    });
                }
                if ui
                    .button("Import Bundle…")
                    .on_hover_text("Import a portable .ogwsave.zip save bundle (creates an automatic backup first)")
                    .clicked()
                {
                    action = Some(SaveManagerAction::ImportBundleFile {
                        series_id: state.series_id.clone(),
                        mode: state.import_mode,
                    });
                }
                if ui
                    .button("Import Native Folder…")
                    .on_hover_text("Pick a PPSSPP, RPCS3, or Vita3K SAVEDATA folder containing PARAM.SFO")
                    .clicked()
                {
                    action = Some(SaveManagerAction::ImportNativeFolder {
                        series_id: state.series_id.clone(),
                        mode: state.import_mode,
                    });
                }
                if ui
                    .button("Rescan Emulators")
                    .on_hover_text("Re-scan auto-detected PPSSPP, RPCS3, and Vita3K save directories")
                    .clicked()
                {
                    action = Some(SaveManagerAction::RescanEmulators);
                }
            });

            if let Some(ref err) = state.error_message {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(66, 26, 28))
                    .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(200, 92, 92)))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.colored_label(Color32::from_rgb(255, 190, 190), err);
                    });
            } else if !state.status_message.is_empty() {
                ui.add_space(6.0);
                egui::Frame::NONE
                    .fill(Color32::from_rgb(20, 46, 38))
                    .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(72, 168, 122)))
                    .corner_radius(4.0)
                    .inner_margin(egui::Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        ui.colored_label(
                            Color32::from_rgb(165, 240, 195),
                            &state.status_message,
                        );
                    });
            }

            ui.separator();

            egui::ScrollArea::vertical()
                .id_salt("save_manager_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    if state.is_scanning() {
                        ui.add(egui::Spinner::new());
                        ui.label(RichText::new("Scanning emulator saves...").weak().size(12.0));
                    }

                    // Section 1: Detected Emulator Saves
                    ui.label(
                        RichText::new(format!(
                            "Detected Emulator Saves (PPSSPP / RPCS3 / Vita3K) — {}",
                            state.detected_saves.len()
                        ))
                        .strong()
                        .size(13.5)
                        .color(Color32::from_rgb(170, 222, 255)),
                    );
                    ui.add_space(4.0);

                    if state.detected_saves.is_empty() && !state.is_scanning() {
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(20, 25, 38))
                            .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(48, 60, 84)))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new("No matching emulator save folders detected.")
                                        .strong()
                                        .size(12.0),
                                );
                                ui.label(
                                    RichText::new(
                                        "Auto-scanned locations include standard emulator paths plus OGW_PPSSPP_MEMSTICK, OGW_RPCS3_DATA, and OGW_VITA3K_FS. You can also click \"Import Native Folder…\" or drag & drop a SAVEDATA folder onto the library window.",
                                    )
                                    .weak()
                                    .size(11.5),
                                );
                            });
                    } else {
                        for entry in &state.detected_saves {
                            let icon_tex = state.icons.get_or_upload_icon(entry, &mut upload_rgba);
                            render_detected_save_card(
                                ui,
                                entry,
                                icon_tex,
                                &state.series_id,
                                state.import_mode,
                                &mut action,
                            );
                            ui.add_space(6.0);
                        }
                    }

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);

                    // Section 2: Vaulted Native Saves (Push Back to Emulator)
                    ui.label(
                        RichText::new(format!(
                            "Vaulted Native Saves (Push Back to Emulator) — {}",
                            state.vaulted_saves.len()
                        ))
                        .strong()
                        .size(13.5)
                        .color(Color32::from_rgb(175, 232, 200)),
                    );
                    ui.label(
                        RichText::new(
                            "Pushing copies the archived folder back to the emulator savedata directory after backing up any existing folder under <save_dir>/backups/.",
                        )
                        .weak()
                        .size(11.0),
                    );
                    ui.add_space(4.0);

                    if state.vaulted_saves.is_empty() && !state.is_scanning() {
                        egui::Frame::NONE
                            .fill(Color32::from_rgb(20, 25, 38))
                            .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(48, 60, 84)))
                            .corner_radius(5.0)
                            .inner_margin(egui::Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(
                                        "No vaulted native saves yet. Import an emulator save above or drop a SAVEDATA folder to archive it here.",
                                    )
                                    .weak()
                                    .size(11.5),
                                );
                            });
                    } else {
                        for vaulted in &state.vaulted_saves {
                            let icon_tex = state
                                .icons
                                .get_or_upload_icon(&vaulted.entry, &mut upload_rgba);
                            let is_confirming = state.confirm_push.as_ref().is_some_and(
                                |(p, f)| *p == vaulted.platform && f == &vaulted.folder_name,
                            );
                            render_vaulted_save_card(
                                ui,
                                vaulted,
                                icon_tex,
                                is_confirming,
                                &state.series_id,
                                &mut state.confirm_push,
                                &mut action,
                            );
                            ui.add_space(6.0);
                        }
                    }
                });
        });

    state.open = open;
    if !state.open {
        state.confirm_push = None;
    }

    action
}

fn has_exportable_data(summary: &SeriesSaveSummary) -> bool {
    summary.slot_count > 0
        || summary.has_quicksave
        || summary.has_system_save
        || summary.native_vault_count > 0
}

fn render_summary_banner(ui: &mut egui::Ui, summary: &SeriesSaveSummary) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(18, 24, 38))
        .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(50, 66, 94)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                stat_chip(ui, "Story Slots", &summary.slot_count.to_string());
                stat_chip(
                    ui,
                    "Quick Save",
                    if summary.has_quicksave { "Yes" } else { "No" },
                );
                stat_chip(ui, "Read Lines", &summary.read_message_count.to_string());
                stat_chip(ui, "CGs", &summary.unlocked_cg_count.to_string());
                stat_chip(ui, "BGMs", &summary.unlocked_bgm_count.to_string());
                stat_chip(ui, "Endings", &summary.cleared_ending_count.to_string());
                stat_chip(ui, "Native Vault", &summary.native_vault_count.to_string());
            });
            if !summary.save_dir.as_os_str().is_empty() {
                ui.add_space(2.0);
                ui.label(
                    RichText::new(format!("Save dir: {}", summary.save_dir.display()))
                        .weak()
                        .size(10.5),
                );
            }
        });
}

fn stat_chip(ui: &mut egui::Ui, label: &str, value: &str) {
    egui::Frame::NONE
        .fill(Color32::from_rgb(26, 36, 56))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(6, 2))
        .show(ui, |ui| {
            ui.label(
                RichText::new(format!("{label}: {value}"))
                    .size(11.0)
                    .color(Color32::from_rgb(212, 232, 255)),
            );
        });
}

fn draw_pill(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32) -> egui::Response {
    egui::Frame::NONE
        .fill(bg)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(5, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.0).color(fg));
        })
        .response
}

fn render_icon_box(
    ui: &mut egui::Ui,
    icon_tex: Option<(TextureId, [u32; 2])>,
    fallback_label: &str,
) {
    let box_size = Vec2::new(86.0, 48.0);
    let (rect, _) = ui.allocate_exact_size(box_size, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 4.0, Color32::from_rgb(10, 14, 24));
    ui.painter().rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0_f32, Color32::from_rgb(44, 58, 84)),
        egui::StrokeKind::Inside,
    );
    if let Some((tex_id, dims)) = icon_tex {
        let (nw, nh) = if dims[0] > 0 && dims[1] > 0 {
            (dims[0] as f32, dims[1] as f32)
        } else {
            (16.0, 9.0)
        };
        let scale = ((box_size.x - 4.0) / nw)
            .min((box_size.y - 4.0) / nh)
            .max(0.0);
        let img_rect =
            egui::Rect::from_center_size(rect.center(), Vec2::new(nw * scale, nh * scale));
        ui.painter().image(
            tex_id,
            img_rect,
            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            fallback_label,
            egui::FontId::proportional(10.5),
            Color32::from_rgb(132, 158, 200),
        );
    }
}

fn render_detected_save_card(
    ui: &mut egui::Ui,
    entry: &NativeSaveEntry,
    icon_tex: Option<(TextureId, [u32; 2])>,
    series_id: &str,
    import_mode: SaveImportMode,
    action: &mut Option<SaveManagerAction>,
) {
    let (plat_lbl, plat_bg, plat_fg) = platform_badge_info(entry.platform);
    let (enc_lbl, enc_bg, enc_fg) = encryption_badge_info(entry.encryption);
    let (fid_lbl, fid_bg, fid_fg) = fidelity_badge_info(entry.adapter_fidelity);

    egui::Frame::NONE
        .fill(Color32::from_rgb(20, 27, 42))
        .stroke(egui::Stroke::new(1.0_f32, Color32::from_rgb(56, 74, 102)))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                render_icon_box(ui, icon_tex, plat_lbl);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, plat_lbl, plat_bg, plat_fg);
                        ui.label(RichText::new(&entry.folder_name).strong().size(12.5));
                        let enc_resp = draw_pill(ui, enc_lbl, enc_bg, enc_fg);
                        if let Some(hint) = entry.encryption.remediation_hint() {
                            enc_resp.on_hover_text(hint);
                        }
                        draw_pill(ui, fid_lbl, fid_bg, fid_fg)
                            .on_hover_text(entry.adapter_fidelity.label());
                    });

                    if let Some(ref st) = entry.savedata_title {
                        ui.label(RichText::new(st).size(11.5));
                    }
                    if let Some(ref detail) = entry.savedata_detail {
                        let single_line = detail.replace('\n', " • ");
                        ui.label(RichText::new(single_line).weak().size(10.5));
                    }
                    ui.label(
                        RichText::new(format!(
                            "{} payload file(s) • {}",
                            entry.payload_files.len(),
                            entry.dir_path.display()
                        ))
                        .weak()
                        .size(10.0),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button("Import")
                        .on_hover_text("Archive this native save into the vault and convert when supported & decrypted")
                        .clicked()
                    {
                        *action = Some(SaveManagerAction::ImportDetectedNative {
                            series_id: series_id.to_string(),
                            dir_path: entry.dir_path.clone(),
                            mode: import_mode,
                        });
                    }
                });
            });
        });
}

fn render_vaulted_save_card(
    ui: &mut egui::Ui,
    vaulted: &NativeVaultEntry,
    icon_tex: Option<(TextureId, [u32; 2])>,
    is_confirming: bool,
    series_id: &str,
    confirm_push: &mut Option<(NativeSavePlatform, String)>,
    action: &mut Option<SaveManagerAction>,
) {
    let (plat_lbl, plat_bg, plat_fg) = platform_badge_info(vaulted.platform);
    let (enc_lbl, enc_bg, enc_fg) = encryption_badge_info(vaulted.entry.encryption);

    egui::Frame::NONE
        .fill(Color32::from_rgb(19, 28, 36))
        .stroke(egui::Stroke::new(
            1.0_f32,
            if is_confirming {
                Color32::from_rgb(230, 178, 86)
            } else {
                Color32::from_rgb(56, 84, 78)
            },
        ))
        .corner_radius(6.0)
        .inner_margin(egui::Margin::symmetric(8, 7))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                render_icon_box(ui, icon_tex, plat_lbl);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        draw_pill(ui, plat_lbl, plat_bg, plat_fg);
                        ui.label(RichText::new(&vaulted.folder_name).strong().size(12.5));
                        if vaulted.entry.encryption != NativeEncryptionStatus::Decrypted {
                            let resp = draw_pill(ui, enc_lbl, enc_bg, enc_fg);
                            if let Some(hint) = vaulted.entry.encryption.remediation_hint() {
                                resp.on_hover_text(hint);
                            }
                        }
                    });
                    if let Some(ref st) = vaulted.entry.savedata_title {
                        ui.label(RichText::new(st).size(11.5));
                    }
                    if let Some(ref detail) = vaulted.entry.savedata_detail {
                        let single_line = detail.replace('\n', " • ");
                        ui.label(RichText::new(single_line).weak().size(10.5));
                    }
                    if is_confirming {
                        ui.colored_label(
                            Color32::from_rgb(250, 212, 132),
                            "Any existing emulator folder with this name will be backed up to <save_dir>/backups/ before overwriting.",
                        );
                    }
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if is_confirming {
                        if ui.button("Cancel").clicked() {
                            *confirm_push = None;
                        }
                        if ui
                            .button(
                                RichText::new("Confirm Push")
                                    .strong()
                                    .color(Color32::from_rgb(255, 224, 148)),
                            )
                            .clicked()
                        {
                            *confirm_push = None;
                            *action = Some(SaveManagerAction::PushVaultToEmulator {
                                series_id: series_id.to_string(),
                                platform: vaulted.platform,
                                folder_name: vaulted.folder_name.clone(),
                            });
                        }
                    } else if ui
                        .button(format!("Push to {}", vaulted.platform.emulator_name()))
                        .on_hover_text(
                            "Write this vaulted save back to the emulator savedata directory (requires confirmation and creates a backup)",
                        )
                        .clicked()
                    {
                        *confirm_push = Some((vaulted.platform, vaulted.folder_name.clone()));
                    }
                });
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_platform_badges_distinctly() {
        let (psp_lbl, psp_bg, _) = platform_badge_info(NativeSavePlatform::Psp);
        let (ps3_lbl, ps3_bg, _) = platform_badge_info(NativeSavePlatform::Ps3);
        let (vita_lbl, vita_bg, _) = platform_badge_info(NativeSavePlatform::Vita);
        assert_eq!(psp_lbl, "PPSSPP");
        assert_eq!(ps3_lbl, "RPCS3");
        assert_eq!(vita_lbl, "Vita3K");
        assert_ne!(psp_bg, ps3_bg);
        assert_ne!(ps3_bg, vita_bg);
    }

    #[test]
    fn maps_encryption_badges_with_expected_labels() {
        assert_eq!(
            encryption_badge_info(NativeEncryptionStatus::Decrypted).0,
            "Decrypted"
        );
        assert_eq!(
            encryption_badge_info(NativeEncryptionStatus::PspKirkEncrypted).0,
            "PSP Encrypted"
        );
        assert_eq!(
            encryption_badge_info(NativeEncryptionStatus::Ps3PfdProtected).0,
            "PS3 Protected"
        );
        assert_eq!(
            encryption_badge_info(NativeEncryptionStatus::VitaPfsEncrypted).0,
            "Vita Encrypted"
        );
        assert_eq!(
            encryption_badge_info(NativeEncryptionStatus::Unknown).0,
            "Unknown"
        );
        assert_ne!(
            encryption_badge_info(NativeEncryptionStatus::Decrypted).1,
            encryption_badge_info(NativeEncryptionStatus::PspKirkEncrypted).1
        );
    }

    #[test]
    fn maps_fidelity_badges_with_expected_labels() {
        assert_eq!(fidelity_badge_info(ConversionFidelity::Full).0, "Full");
        assert_eq!(
            fidelity_badge_info(ConversionFidelity::SystemOnly).0,
            "System Only"
        );
        assert_eq!(
            fidelity_badge_info(ConversionFidelity::MetadataAndRawArchive).0,
            "Metadata & Raw Archive"
        );
    }

    #[test]
    fn modal_state_transitions_and_confirmation_reset() {
        let mut state = SaveManagerModalState::default();
        assert!(!state.open);
        assert_eq!(state.import_mode, SaveImportMode::Merge);
        assert!(!state.include_settings_on_export);

        state.confirm_push = Some((NativeSavePlatform::Psp, "ULJS00358000".to_string()));
        state.set_error("stale error");
        assert_eq!(state.error_message.as_deref(), Some("stale error"));

        state.open_for_series("ULJS-00358".to_string(), "Test Title".to_string());
        assert!(state.open);
        assert_eq!(state.series_id, "ULJS-00358");
        assert_eq!(state.series_title, "Test Title");
        assert!(state.confirm_push.is_none());
        assert!(state.error_message.is_none());

        state.set_status("Imported bundle");
        assert_eq!(state.status_message, "Imported bundle");
        assert!(state.error_message.is_none());

        state.set_error("Push failed");
        assert_eq!(state.error_message.as_deref(), Some("Push failed"));

        state.set_status("Recovered");
        assert!(state.error_message.is_none());
        assert_eq!(state.status_message, "Recovered");

        state.confirm_push = Some((NativeSavePlatform::Ps3, "BLJS10238000".to_string()));
        state.refresh();
        assert!(state.confirm_push.is_none());

        // Closing the modal keeps cached icons warm instead of clearing them.
        state.open = true;
        state.confirm_push = Some((NativeSavePlatform::Psp, "ULJS00358000".to_string()));
        state.icons.failed.insert(PathBuf::from("/fake/icon"));
        state.close();
        assert!(!state.open);
        assert!(state.confirm_push.is_none());
        assert!(state
            .icons
            .failed
            .contains(PathBuf::from("/fake/icon").as_path()));
    }
}
