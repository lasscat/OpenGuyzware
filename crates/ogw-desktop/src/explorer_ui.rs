use egui::{Color32, RichText, TextureId, Vec2};
use ogw_motionportrait::MotionPortraitSource;

use crate::audio_player::AudioPlayer;
use crate::explorer::{ExplorerActions, ExplorerState, MpPreviewKind, MpSidebarSubtab, SidebarTab};
use crate::model::{is_previewable_asset_name, AssetCatalog};

#[allow(clippy::too_many_arguments)]
pub(crate) fn render_explorer_ui(
    ctx: &egui::Context,
    explorer: &mut ExplorerState,
    catalog: &mut AssetCatalog,
    audio: &mut AudioPlayer,
    status_message: &str,
    ppp: f32,
    live2d_tex_id: Option<TextureId>,
    phyre_tex_id: Option<TextureId>,
    mp_tex_id: Option<TextureId>,
) -> ExplorerActions {
    let mut actions = ExplorerActions::default();

    render_top_bar(ctx, catalog, &mut actions);
    render_audio_bar(ctx, audio, status_message);
    render_browser_sidebar(ctx, explorer, catalog, &mut actions);
    render_live2d_params_panel(ctx, explorer);
    render_mp_controls_panel(ctx, explorer, catalog, &mut actions);
    render_central_preview(
        ctx,
        explorer,
        ppp,
        live2d_tex_id,
        phyre_tex_id,
        mp_tex_id,
        &mut actions,
    );

    actions
}

fn render_top_bar(ctx: &egui::Context, catalog: &mut AssetCatalog, actions: &mut ExplorerActions) {
    egui::TopBottomPanel::top("top_bar").show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui
                .button("Library")
                .on_hover_text("Return to Game Library Launcher")
                .clicked()
            {
                actions.switch_to_library = true;
            }
            if ui
                .button("Play Visual Novel (F1)")
                .on_hover_text("Switch to playable Visual Novel mode")
                .clicked()
            {
                actions.switch_to_playable = true;
            }
            ui.separator();
            ui.label(
                RichText::new(format!(
                    "OpenGuyzware Explorer — {} [{}]",
                    catalog.disc_title, catalog.disc_id
                ))
                .strong(),
            );
            ui.separator();
            let f = catalog.vfs.features();
            ui.label(format!(
                "{:?} | {:?} | {:?}",
                f.generation, f.audio_middleware, f.portrait_backend
            ));
            ui.separator();
            let mut crc = catalog.vfs.verify_crc();
            if ui.checkbox(&mut crc, "Verify CRC32").changed() {
                catalog.vfs.set_verify_crc(crc);
            }
            if !catalog.vfs.override_dirs().is_empty() {
                ui.separator();
                ui.colored_label(
                    Color32::from_rgb(120, 220, 140),
                    format!("Overrides: {}", catalog.vfs.override_dirs().len()),
                );
            }
        });
    });
}

fn render_audio_bar(ctx: &egui::Context, audio: &mut AudioPlayer, status_message: &str) {
    egui::TopBottomPanel::bottom("audio_bar").show(ctx, |ui| {
        ui.horizontal_wrapped(|ui| {
            if let Some(label) = audio.track_label.clone() {
                let play_label = if audio.is_playing() {
                    "Pause"
                } else if audio.is_paused() {
                    "Resume"
                } else {
                    "Play"
                };
                if ui.button(play_label).clicked() {
                    audio.toggle_pause();
                }
                if ui.button("Stop").clicked() {
                    audio.stop();
                }
                let mut looping = audio.loop_enabled();
                if ui.checkbox(&mut looping, "Loop").changed() {
                    audio.set_loop_enabled(looping);
                }
                ui.separator();
                ui.label(RichText::new(label).strong());
                if let Some(ref info) = audio.track_info {
                    let pos = audio.playback_seconds();
                    let dur = info.duration_seconds();
                    ui.label(format!(
                        "{:?} {} Hz {}ch | {:.1}s / {:.1}s",
                        info.codec, info.sample_rate, info.channels, pos, dur
                    ));
                    if info.loop_points.is_some() {
                        ui.colored_label(Color32::from_rgb(120, 200, 255), "[LOOP]");
                    }
                }
                let rms = audio.current_rms();
                ui.separator();
                ui.label("RMS:");
                ui.add(egui::ProgressBar::new((rms * 2.2).clamp(0.0, 1.0)).desired_width(90.0));
            } else if let Some(ref err) = audio.backend_error {
                ui.colored_label(Color32::YELLOW, err);
            } else {
                ui.label("Audio idle — select a track from Audio Banks or first.dat");
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(status_message).weak());
            });
        });
    });
}

fn render_browser_sidebar(
    ctx: &egui::Context,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    egui::SidePanel::left("browser_panel")
        .default_width(320.0)
        .min_width(220.0)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut explorer.tab, SidebarTab::Seekmap, "Seekmap");
                if !catalog.live2d_models.is_empty() {
                    ui.selectable_value(
                        &mut explorer.tab,
                        SidebarTab::Live2d,
                        format!("Live2D ({})", catalog.live2d_models.len()),
                    );
                }
                if catalog.has_motionportrait_assets() {
                    ui.selectable_value(
                        &mut explorer.tab,
                        SidebarTab::MotionPortrait,
                        "MP / 3D Rig",
                    );
                }
                ui.selectable_value(&mut explorer.tab, SidebarTab::Audio, "Audio");
                ui.selectable_value(&mut explorer.tab, SidebarTab::FirstDat, "first.dat");
                ui.selectable_value(&mut explorer.tab, SidebarTab::Pmf, "PMF");
            });
            ui.separator();

            match explorer.tab {
                SidebarTab::MotionPortrait => {
                    render_mp_sidebar(ui, explorer, catalog, actions);
                }
                SidebarTab::Live2d => {
                    render_live2d_sidebar(ui, explorer, catalog, actions);
                }
                SidebarTab::Seekmap => {
                    render_seekmap_sidebar(ui, explorer, catalog, actions);
                }
                SidebarTab::Audio => {
                    render_audio_sidebar(ui, explorer, catalog, actions);
                }
                SidebarTab::FirstDat => {
                    render_first_dat_sidebar(ui, catalog, actions);
                }
                SidebarTab::Pmf => {
                    render_pmf_sidebar(ui, catalog);
                }
            }
        });
}

fn render_mp_sidebar(
    ui: &mut egui::Ui,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Mp25d,
            format!("MP 2.5D ({})", catalog.mp_bundles().len()),
        );
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Rig3d,
            format!("3D Rigs ({})", catalog.rig_characters.len()),
        );
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Fmot,
            format!(".fmot ({})", catalog.fmot_entries.len()),
        );
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Aim,
            format!(".aim ({})", catalog.aim_entries.len()),
        );
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Fgeo2,
            format!(".fgeo2 ({})", catalog.fgeo2_entries.len()),
        );
        ui.selectable_value(
            &mut explorer.mp_subtab,
            MpSidebarSubtab::Fmdl,
            format!(".fmdl ({})", catalog.fmdl_entries.len()),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.text_edit_singleline(&mut explorer.mp_filter);
    });
    if explorer.mp_subtab == MpSidebarSubtab::Fmot {
        if let Some(ref mut mp) = explorer.mp_preview {
            ui.horizontal(|ui| {
                ui.checkbox(&mut mp.fmot_looping, "Loop");
                if ui.button("Stop Motion").clicked() {
                    mp.instance.stop_fmot();
                    mp.playing_fmot = None;
                }
            });
        }
    }
    ui.separator();

    let q = explorer.mp_filter.trim().to_ascii_lowercase();
    egui::ScrollArea::vertical()
        .id_salt("mp_sidebar_scroll")
        .show(ui, |ui| match explorer.mp_subtab {
            MpSidebarSubtab::Mp25d => {
                for (idx, b) in catalog.mp_bundles().iter().enumerate() {
                    let label = match &b.script_stem {
                        Some(st) => format!("[{idx:02}] {} ({st})", b.bundle_name),
                        None => format!("[{idx:02}] {}", b.bundle_name),
                    };
                    if !q.is_empty() && !label.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    let selected = explorer.mp_preview.as_ref().is_some_and(|p| {
                        matches!(
                            p.kind,
                            MpPreviewKind::Mp25d { bundle_idx, .. }
                                if bundle_idx == idx
                        )
                    });
                    if ui.selectable_label(selected, label).clicked() {
                        actions.pending_mp_bundle = Some(idx);
                    }
                }
            }
            MpSidebarSubtab::Rig3d => {
                for (idx, ch) in catalog.rig_characters.iter().enumerate() {
                    let label = format!(
                        "[{idx:02}] {} ({}, {}, {} faces, {} parts)",
                        ch.char_id, ch.manifest_source, ch.skeleton, ch.face_count, ch.part_count
                    );
                    if !q.is_empty() && !label.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    let selected = explorer.mp_preview.as_ref().is_some_and(|p| {
                        matches!(
                            p.kind,
                            MpPreviewKind::Rig3d { char_idx, .. }
                                if char_idx == idx
                        )
                    });
                    if ui.selectable_label(selected, label).clicked() {
                        actions.pending_rig_char = Some((idx, 0, 0));
                    }
                }
            }
            MpSidebarSubtab::Fmot => {
                let mut shown = 0usize;
                for (idx, entry) in catalog.fmot_entries.iter().enumerate() {
                    if !q.is_empty() && !entry.name.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    if shown >= 400 {
                        ui.label(RichText::new("... narrow filter to see more").weak());
                        break;
                    }
                    shown += 1;
                    let active = explorer
                        .mp_preview
                        .as_ref()
                        .is_some_and(|p| p.playing_fmot.as_deref() == Some(&entry.name));
                    if ui
                        .selectable_label(active, format!("[{idx:04}] {}", entry.name))
                        .clicked()
                    {
                        actions.pending_fmot = Some(idx);
                    }
                }
            }
            MpSidebarSubtab::Aim => {
                for (idx, entry) in catalog.aim_entries.iter().enumerate() {
                    if !q.is_empty() && !entry.name.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    let active = explorer.mp_preview.as_ref().is_some_and(|p| {
                        p.active_aim.as_ref().is_some_and(|(n, _)| n == &entry.name)
                    });
                    if ui
                        .selectable_label(active, format!("[{idx:03}] {}", entry.name))
                        .clicked()
                    {
                        actions.pending_aim = Some(idx);
                    }
                }
            }
            MpSidebarSubtab::Fgeo2 => {
                for (idx, entry) in catalog.fgeo2_entries.iter().enumerate() {
                    if !q.is_empty() && !entry.name.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    let active = explorer.mp_preview.as_ref().is_some_and(|p| {
                        p.inspected_fgeo2
                            .as_ref()
                            .is_some_and(|(n, _)| n == &entry.name)
                    });
                    if ui
                        .selectable_label(active, format!("[{idx:03}] {}", entry.name))
                        .clicked()
                    {
                        actions.pending_fgeo2 = Some(idx);
                    }
                }
            }
            MpSidebarSubtab::Fmdl => {
                let mut shown = 0usize;
                for (idx, entry) in catalog.fmdl_entries.iter().enumerate() {
                    if !q.is_empty() && !entry.name.to_ascii_lowercase().contains(&q) {
                        continue;
                    }
                    if shown >= 400 {
                        ui.label(RichText::new("... narrow filter to see more").weak());
                        break;
                    }
                    shown += 1;
                    let selected = explorer.mp_preview.as_ref().is_some_and(|p| {
                        matches!(
                            p.kind,
                            MpPreviewKind::StandaloneFmdl { fmdl_idx }
                                if fmdl_idx == idx
                        )
                    });
                    if ui
                        .selectable_label(selected, format!("[{idx:04}] {}", entry.name))
                        .clicked()
                    {
                        actions.pending_standalone_fmdl = Some(idx);
                    }
                }
            }
        });
}

fn render_live2d_sidebar(
    ui: &mut egui::Ui,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    ui.label(RichText::new(format!("Models ({} .moc)", catalog.live2d_models.len())).strong());
    egui::ScrollArea::vertical()
        .id_salt("live2d_models_scroll")
        .max_height(240.0)
        .show(ui, |ui| {
            for (idx, entry) in catalog.live2d_models.iter().enumerate() {
                let selected = explorer
                    .live2d_preview
                    .as_ref()
                    .is_some_and(|p| p.model_idx == idx);
                let label = format!("[{idx:02}] {}", entry.name);
                if ui.selectable_label(selected, label).clicked() {
                    actions.pending_live2d_model = Some(idx);
                }
            }
        });

    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Motions ({} .mtn)", catalog.live2d_motions.len())).strong(),
        );
        if let Some(ref mut l2d) = explorer.live2d_preview {
            ui.checkbox(&mut l2d.motion_looping, "Loop");
            if ui.button("Stop").clicked() {
                l2d.instance.stop_motion();
                l2d.playing_motion_name = None;
            }
        }
    });

    let mtn_query = if let Some(ref mut l2d) = explorer.live2d_preview {
        ui.horizontal(|ui| {
            ui.label("Filter:");
            ui.text_edit_singleline(&mut l2d.motion_filter);
        });
        l2d.motion_filter.trim().to_ascii_lowercase()
    } else {
        ui.label(RichText::new("Select a .moc model above to play motions.").weak());
        String::new()
    };

    egui::ScrollArea::vertical()
        .id_salt("live2d_motions_scroll")
        .show(ui, |ui| {
            for (idx, entry) in catalog.live2d_motions.iter().enumerate() {
                if !mtn_query.is_empty() && !entry.name.to_ascii_lowercase().contains(&mtn_query) {
                    continue;
                }
                let active = explorer
                    .live2d_preview
                    .as_ref()
                    .is_some_and(|p| p.playing_motion_name.as_deref() == Some(&entry.name));
                let label = format!("[{idx:03}] {}", entry.name);
                if ui.selectable_label(active, label).clicked() {
                    actions.pending_live2d_motion = Some(idx);
                }
            }
        });
}

fn render_seekmap_sidebar(
    ui: &mut egui::Ui,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    ui.horizontal(|ui| {
        ui.label("Filter:");
        ui.text_edit_singleline(&mut explorer.search_query);
    });
    ui.checkbox(&mut explorer.gim_only, "Previewable textures / models only");
    ui.separator();

    let cache_stale = !explorer.seekmap_cache.initialized
        || explorer.seekmap_cache.disc_id != catalog.disc_id
        || explorer.seekmap_cache.query != explorer.search_query
        || explorer.seekmap_cache.gim_only != explorer.gim_only
        || explorer.seekmap_cache.groups.len() != catalog.seekmap_groups.len();
    if cache_stale {
        let q = explorer.search_query.trim().to_ascii_lowercase();
        let gim_only = explorer.gim_only;
        explorer.seekmap_cache.groups = catalog
            .seekmap_groups
            .iter()
            .map(|group| {
                group
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(_, e)| {
                        if gim_only && !is_previewable_asset_name(&e.name) {
                            return false;
                        }
                        q.is_empty() || e.path.to_ascii_lowercase().contains(&q)
                    })
                    .map(|(idx, _)| idx)
                    .collect()
            })
            .collect();
        explorer.seekmap_cache.disc_id.clear();
        explorer.seekmap_cache.disc_id.push_str(&catalog.disc_id);
        explorer.seekmap_cache.query.clear();
        explorer
            .seekmap_cache
            .query
            .push_str(&explorer.search_query);
        explorer.seekmap_cache.gim_only = gim_only;
        explorer.seekmap_cache.initialized = true;
    }

    egui::ScrollArea::vertical().show(ui, |ui| {
        for (group, filtered_indices) in catalog
            .seekmap_groups
            .iter()
            .zip(explorer.seekmap_cache.groups.iter())
        {
            if filtered_indices.is_empty() {
                continue;
            }
            let header = format!("{} ({})", group.container, filtered_indices.len());
            egui::CollapsingHeader::new(header)
                .default_open(!explorer.search_query.is_empty())
                .show(ui, |ui| {
                    for &entry_idx in filtered_indices.iter().take(400) {
                        let entry = &group.entries[entry_idx];
                        let selected = explorer
                            .preview
                            .as_ref()
                            .is_some_and(|p| p.source_path == entry.path)
                            || explorer
                                .phyre_mesh_preview
                                .as_ref()
                                .is_some_and(|p| p.source_path == entry.path)
                            || explorer
                                .phyre_anim_preview
                                .as_ref()
                                .is_some_and(|p| p.source_path == entry.path);
                        let is_previewable = is_previewable_asset_name(&entry.name);
                        let label = format!("{} ({} B)", entry.name, entry.size);
                        if ui.selectable_label(selected, label).clicked() && is_previewable {
                            actions.pending_seekmap_gim = Some(entry.clone());
                        }
                    }
                    if filtered_indices.len() > 400 {
                        ui.label(
                            RichText::new(format!(
                                "... {} more (narrow filter)",
                                filtered_indices.len() - 400
                            ))
                            .weak(),
                        );
                    }
                });
        }
    });
}

fn render_audio_sidebar(
    ui: &mut egui::Ui,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    if catalog.audio_banks.is_empty() {
        ui.label("No .afs or .awb audio banks found on disc.");
    } else {
        ui.horizontal_wrapped(|ui| {
            for (idx, bank) in catalog.audio_banks.iter().enumerate() {
                let label = format!("{} ({})", bank.display_name, bank.track_count);
                ui.selectable_value(&mut explorer.selected_bank, idx, label);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Search:");
            ui.text_edit_singleline(&mut explorer.audio_search);
        });
        ui.separator();

        if let Some(bank) = catalog.audio_banks.get(explorer.selected_bank) {
            let cache_stale = !explorer.audio_cache.initialized
                || explorer.audio_cache.disc_id != catalog.disc_id
                || explorer.audio_cache.bank_idx != explorer.selected_bank
                || explorer.audio_cache.query != explorer.audio_search;
            if cache_stale {
                let q = explorer.audio_search.trim().to_ascii_lowercase();
                explorer.audio_cache.indices = bank
                    .track_names
                    .iter()
                    .enumerate()
                    .filter(|(i, name)| {
                        q.is_empty()
                            || name.to_ascii_lowercase().contains(&q)
                            || i.to_string().contains(&q)
                    })
                    .map(|(i, _)| i)
                    .collect();
                explorer.audio_cache.disc_id.clear();
                explorer.audio_cache.disc_id.push_str(&catalog.disc_id);
                explorer.audio_cache.bank_idx = explorer.selected_bank;
                explorer.audio_cache.query.clear();
                explorer.audio_cache.query.push_str(&explorer.audio_search);
                explorer.audio_cache.initialized = true;
            }

            let row_h = ui.text_style_height(&egui::TextStyle::Body) + 6.0;
            let matching = &explorer.audio_cache.indices;
            egui::ScrollArea::vertical().show_rows(ui, row_h, matching.len(), |ui, row_range| {
                for &idx in &matching[row_range] {
                    let name = &bank.track_names[idx];
                    let label = format!("[{idx:05}] {name}");
                    if ui.button(label).clicked() {
                        actions.pending_bank_track = Some((explorer.selected_bank, idx));
                    }
                }
            });
        }
    }
}

fn render_first_dat_sidebar(
    ui: &mut egui::Ui,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        for asset in &catalog.resident_assets {
            let tag = if asset.is_gim { "GIM" } else { "AUD" };
            let label = format!(
                "[{tag}] {}/{} ({} B)",
                asset.container, asset.name, asset.size
            );
            if ui.button(label).clicked() {
                if asset.is_gim {
                    actions.pending_resident_gim = Some(asset.clone());
                } else if asset.is_audio {
                    actions.pending_resident_audio = Some(asset.clone());
                }
            }
        }
    });
}

fn render_pmf_sidebar(ui: &mut egui::Ui, catalog: &AssetCatalog) {
    egui::ScrollArea::vertical().show(ui, |ui| {
        for pmf in &catalog.pmf_entries {
            ui.group(|ui| {
                ui.label(RichText::new(&pmf.display_name).strong());
                if let Some(ref h) = pmf.header {
                    ui.label(format!(
                        "PSMF {} | {}x{} H.264 | {}ch {} Hz AT3+ | {:.1}s",
                        h.version,
                        h.video_width,
                        h.video_height,
                        h.audio_channels,
                        h.audio_sample_rate,
                        h.duration_seconds()
                    ));
                } else if let Some(ref u) = pmf.usm_info {
                    let fps = if u.fps_den > 0 {
                        f64::from(u.fps_num) / f64::from(u.fps_den)
                    } else {
                        0.0
                    };
                    ui.label(format!(
                        "USM | {}x{} @ {:.2} fps | {:?} / {:?} | {}ch {} Hz | {:.1}s",
                        u.width,
                        u.height,
                        fps,
                        u.video_codec,
                        u.audio_codec,
                        u.audio_channels,
                        u.audio_sample_rate,
                        u.duration_secs
                    ));
                    if let Some(ref alp) = u.alpha_info {
                        ui.colored_label(
                            Color32::from_rgb(130, 215, 255),
                            format!(
                                "@ALP matte: {}x{} ({} frames, alpha_type={}, color_space={})",
                                alp.width,
                                alp.height,
                                alp.total_frames,
                                alp.alpha_type,
                                alp.color_space
                            ),
                        );
                    } else if u.has_alpha {
                        ui.colored_label(
                            Color32::from_rgb(130, 215, 255),
                            "@ALP alpha stream present",
                        );
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "{} ({:.2} MiB)",
                        pmf.umd_path,
                        pmf.size as f64 / (1024.0 * 1024.0)
                    ))
                    .weak(),
                );
            });
        }
    });
}

fn render_live2d_params_panel(ctx: &egui::Context, explorer: &mut ExplorerState) {
    if explorer.tab != SidebarTab::Live2d {
        return;
    }
    let Some(ref mut l2d) = explorer.live2d_preview else {
        return;
    };
    egui::SidePanel::right("live2d_params_panel")
        .default_width(290.0)
        .min_width(220.0)
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Parameters").strong());
                if ui.button("Reset All").clicked() {
                    l2d.instance.reset_params_to_default();
                    l2d.mouth_slider = 0.0;
                    l2d.blush = false;
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut l2d.instance.auto_blink, "Auto Blink");
                ui.checkbox(&mut l2d.instance.auto_breath, "Breath");
                ui.checkbox(&mut l2d.blush, "Blush");
            });
            ui.add(egui::Slider::new(&mut l2d.mouth_slider, 0.0..=1.0).text("Lip-Sync"));
            ui.horizontal(|ui| {
                ui.label("Filter:");
                ui.text_edit_singleline(&mut l2d.param_filter);
            });
            ui.separator();

            let q = l2d.param_filter.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("live2d_params_scroll")
                .show(ui, |ui| {
                    for (idx, (id, id_lower, min, max)) in l2d.param_meta.iter().enumerate() {
                        if !q.is_empty() && !id_lower.contains(&q) {
                            continue;
                        }
                        let mut val = l2d.instance.param_values()[idx];
                        let resp = ui.add(
                            egui::Slider::new(&mut val, *min..=*max)
                                .text(id)
                                .step_by(0.01),
                        );
                        if resp.changed() {
                            l2d.instance.set_param_by_index(idx, val);
                        }
                    }
                });
        });
}

fn render_mp_controls_panel(
    ctx: &egui::Context,
    explorer: &mut ExplorerState,
    catalog: &AssetCatalog,
    actions: &mut ExplorerActions,
) {
    if explorer.tab != SidebarTab::MotionPortrait {
        return;
    }
    let Some(ref mut mp) = explorer.mp_preview else {
        return;
    };
    let mp_table = catalog.resolver.mp_emotion_table();
    egui::SidePanel::right("mp_controls_panel")
        .default_width(300.0)
        .min_width(230.0)
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("mp_controls_scroll")
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Pose & Rig Controls").strong());
                        if ui.button("Reset Pose").clicked() {
                            mp.head_pitch = 0.0;
                            mp.head_yaw = 0.0;
                            mp.head_roll = 0.0;
                            mp.gaze_x = 0.0;
                            mp.gaze_y = 0.0;
                            mp.mouth_slider = 0.0;
                            mp.manual_blink = false;
                            mp.blink_slider = 0.0;
                            mp.orbit_yaw = 0.0;
                            mp.orbit_pitch = 2.0;
                            mp.cam_distance = match mp.kind {
                                MpPreviewKind::Mp25d { .. } => 2.0,
                                _ => 3.1,
                            };
                            mp.zoom = 1.0;
                        }
                    });
                    ui.separator();

                    ui.label(RichText::new("Head Orientation (OP 813)").strong());
                    ui.add(egui::Slider::new(&mut mp.head_pitch, -4.0..=4.0).text("Pitch"));
                    ui.add(egui::Slider::new(&mut mp.head_yaw, -4.0..=4.0).text("Yaw"));
                    ui.add(egui::Slider::new(&mut mp.head_roll, -6.0..=6.0).text("Roll"));
                    ui.separator();

                    ui.label(RichText::new("Eye Gaze & Blink (OP 811/816)").strong());
                    ui.add(egui::Slider::new(&mut mp.gaze_x, -0.08..=0.08).text("Gaze X"));
                    ui.add(egui::Slider::new(&mut mp.gaze_y, -0.08..=0.08).text("Gaze Y"));
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut mp.auto_blink, "Auto Blink");
                        ui.checkbox(&mut mp.manual_blink, "Manual");
                    });
                    if mp.manual_blink {
                        ui.add(
                            egui::Slider::new(&mut mp.blink_slider, 0.0..=1.0).text("Blink Closed"),
                        );
                    } else {
                        ui.add(
                            egui::ProgressBar::new(mp.instance.blink_closed()).text("Blink State"),
                        );
                    }
                    ui.separator();

                    ui.label(RichText::new("Lip-Sync").strong());
                    ui.add(egui::Slider::new(&mut mp.mouth_slider, 0.0..=1.0).text("Mouth Open"));
                    ui.checkbox(&mut mp.sync_mouth_to_audio, "Sync to Audio RMS");
                    ui.separator();

                    match mp.kind {
                        MpPreviewKind::Mp25d { preset_count, .. } => {
                            ui.label(
                                RichText::new(format!(
                                    "Expression Preset (OP 807, {} total)",
                                    preset_count
                                ))
                                .strong(),
                            );
                            if preset_count > 1 {
                                ui.add(
                                    egui::Slider::new(&mut mp.preset_id, 0..=(preset_count - 1))
                                        .text("Preset"),
                                );
                            }
                            if let Some(tbl) = mp_table {
                                ui.separator();
                                ui.label(
                                    RichText::new(format!(
                                        "mptable.dat ({} tables)",
                                        tbl.characters.len()
                                    ))
                                    .strong(),
                                );
                                if let Some(first_t) = tbl.characters.first() {
                                    if !first_t.entries.is_empty() {
                                        let max_r = first_t.entries.len() - 1;
                                        mp.emotion_row = mp.emotion_row.min(max_r);
                                        ui.add(
                                            egui::Slider::new(&mut mp.emotion_row, 0..=max_r)
                                                .text("Emotion Row"),
                                        );
                                        let level = first_t.entries[mp.emotion_row];
                                        ui.label(
                                            RichText::new(format!(
                                                "{} — {} (slot {})",
                                                first_t.character_key,
                                                level.label(),
                                                level.as_slot_index()
                                            ))
                                            .weak(),
                                        );
                                    }
                                }
                            }
                        }
                        MpPreviewKind::Rig3d {
                            char_idx,
                            face_idx,
                            face_count,
                            hand_idx,
                            hand_count,
                        } => {
                            ui.label(RichText::new("3D Rig Face & Hands").strong());
                            if face_count > 1 {
                                let mut next_face = face_idx;
                                if ui
                                    .add(
                                        egui::Slider::new(&mut next_face, 0..=(face_count - 1))
                                            .text("FACE Texture"),
                                    )
                                    .changed()
                                {
                                    actions.pending_rig_char =
                                        Some((char_idx, next_face, hand_idx));
                                }
                            }
                            if hand_count > 1 {
                                let mut next_hand = hand_idx;
                                if ui
                                    .add(
                                        egui::Slider::new(&mut next_hand, 0..=(hand_count - 1))
                                            .text("Hand Pose"),
                                    )
                                    .changed()
                                {
                                    actions.pending_rig_char =
                                        Some((char_idx, face_idx, next_hand));
                                }
                            }
                        }
                        MpPreviewKind::StandaloneFmdl { .. } => {}
                    }

                    ui.separator();
                    ui.label(RichText::new("Camera / Viewport").strong());
                    ui.add(egui::Slider::new(&mut mp.orbit_yaw, -180.0..=180.0).text("Orbit Yaw°"));
                    ui.add(
                        egui::Slider::new(&mut mp.orbit_pitch, -60.0..=60.0).text("Orbit Pitch°"),
                    );
                    ui.add(egui::Slider::new(&mut mp.cam_distance, 0.8..=6.0).text("Distance"));

                    if let Some((ref name, ref scene)) = mp.active_aim {
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                ".aim {name} ({} nodes, {} links)",
                                scene.nodes.len(),
                                scene.links.len()
                            ))
                            .strong(),
                        );
                        for node in scene.nodes.iter().take(4) {
                            ui.label(
                                RichText::new(format!(
                                    "• {} ({} directives)",
                                    node.name,
                                    node.directives.len()
                                ))
                                .weak(),
                            );
                        }
                    }

                    if let Some((ref name, ref geo)) = mp.inspected_fgeo2 {
                        ui.separator();
                        ui.label(
                            RichText::new(format!(
                                ".fgeo2 {name} ({} segments, crc=0x{:08X})",
                                geo.segments.len(),
                                geo.crc32
                            ))
                            .strong(),
                        );
                    }
                });
        });
}

fn render_central_preview(
    ctx: &egui::Context,
    explorer: &mut ExplorerState,
    ppp: f32,
    live2d_tex_id: Option<TextureId>,
    phyre_tex_id: Option<TextureId>,
    mp_tex_id: Option<TextureId>,
    actions: &mut ExplorerActions,
) {
    egui::CentralPanel::default().show(ctx, |ui| {
        if explorer.tab == SidebarTab::MotionPortrait {
            if let Some(ref mut mp) = explorer.mp_preview {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&mp.label).strong());
                    ui.separator();
                    let kind_summary = match mp.instance.source() {
                        MotionPortraitSource::MotionPortrait25d(b) => format!(
                            "2.5D MP | {} presets | {} contours",
                            b.change_list.presets.len(),
                            b.face.contours.len()
                        ),
                        MotionPortraitSource::SkinnedRig3d {
                            skeleton, parts, ..
                        } => format!(
                            "3D Rig | {} bones | {} parts",
                            skeleton.bones.len(),
                            parts.len()
                        ),
                    };
                    ui.label(format!(
                        "{kind_summary} | {} meshes ({} tris)",
                        mp.last_mesh_count, mp.last_tri_count
                    ));
                    ui.separator();
                    ui.add(egui::Slider::new(&mut mp.zoom, 0.4..=2.5).text("Zoom"));
                    if let Some(ref mname) = mp.playing_fmot {
                        ui.colored_label(Color32::from_rgb(130, 215, 255), format!("▶ {mname}"));
                    }
                });
                ui.separator();

                let avail = ui.available_size();
                let px_w = ((avail.x * ppp).round() as u32).clamp(256, 2048);
                let px_h = ((avail.y * ppp).round() as u32).clamp(256, 2048);
                mp.desired_px = (px_w, px_h);

                if let Some(tex_id) = mp_tex_id {
                    ui.centered_and_justified(|ui| {
                        ui.image(egui::load::SizedTexture::new(tex_id, avail));
                    });
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(
                            "Select a 2.5D MotionPortrait bundle (MP_*.dat) or 3D Character Rig on the left\n\
                             to inspect skeletal meshes, play .fmot/.aim animations, and scrub head angle,\n\
                             eye gaze, blink, expression presets, and lip-sync in real time at native HiDPI.",
                        )
                        .weak(),
                    );
                });
            }
        } else if explorer.tab == SidebarTab::Live2d {
            if let Some(ref mut l2d) = explorer.live2d_preview {
                let model = l2d.instance.model();
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(&l2d.model_name).strong());
                    ui.separator();
                    ui.label(format!(
                        "moc v{} | {}x{} | {} params | {} deformers | {} drawables ({} active)",
                        model.version,
                        model.canvas_width,
                        model.canvas_height,
                        model.params.len(),
                        model.deformers.len(),
                        model.drawables.len(),
                        l2d.last_mesh_count
                    ));
                    ui.separator();
                    ui.add(egui::Slider::new(&mut l2d.zoom, 0.5..=2.5).text("Zoom"));
                    if let Some(ref mname) = l2d.playing_motion_name {
                        ui.colored_label(Color32::from_rgb(130, 215, 255), format!("▶ {mname}"));
                    }
                });
                ui.separator();

                let avail = ui.available_size();
                let px_w = ((avail.x * ppp).round() as u32).clamp(256, 2048);
                let px_h = ((avail.y * ppp).round() as u32).clamp(256, 2048);
                l2d.desired_px = (px_w, px_h);

                if let Some(tex_id) = live2d_tex_id {
                    ui.centered_and_justified(|ui| {
                        ui.image(egui::load::SizedTexture::new(tex_id, avail));
                    });
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new(
                            "Select a Live2D .moc model on the left to inspect its rig,\n\
                             scrub parameters in real time, and play .mtn motion curves at native HiDPI.",
                        )
                        .weak(),
                    );
                });
            }
        } else if let Some(ref mut pmesh) = explorer.phyre_mesh_preview {
            let mesh = &pmesh.mesh;
            let total_verts: usize = mesh.submeshes.iter().map(|s| s.positions.len()).sum();
            let total_tris: usize = mesh.submeshes.iter().map(|s| s.indices.len() / 3).sum();
            let bone_count = mesh.skeleton.as_ref().map_or(0, |s| s.default_pose.len());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&pmesh.source_path).strong());
                if pmesh.from_override {
                    ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                }
                ui.separator();
                ui.label(format!(
                    "{} submeshes | {} verts | {} tris | {} bones | {} nodes | {} mats | {} tex",
                    mesh.submeshes.len(),
                    total_verts,
                    total_tris,
                    bone_count,
                    mesh.nodes.len(),
                    mesh.materials.len(),
                    pmesh.texture_keys.len()
                ));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(format!(
                    "BBox [{:.2}, {:.2}, {:.2}] .. [{:.2}, {:.2}, {:.2}]",
                    mesh.bounds_min[0],
                    mesh.bounds_min[1],
                    mesh.bounds_min[2],
                    mesh.bounds_max[0],
                    mesh.bounds_max[1],
                    mesh.bounds_max[2]
                ));
                ui.separator();
                ui.add(egui::Slider::new(&mut pmesh.orbit_yaw_deg, -180.0..=180.0).text("Yaw"));
                ui.add(egui::Slider::new(&mut pmesh.orbit_pitch_deg, -75.0..=75.0).text("Pitch"));
                ui.add(egui::Slider::new(&mut pmesh.zoom, 0.35..=4.0).text("Zoom"));
                if ui.button("Reset").clicked() {
                    pmesh.orbit_yaw_deg = 0.0;
                    pmesh.orbit_pitch_deg = 8.0;
                    pmesh.zoom = 1.0;
                }
            });
            if !mesh.texture_refs.is_empty() {
                egui::CollapsingHeader::new(format!(
                    "Texture references ({}) | {} draw cmds",
                    mesh.texture_refs.len(),
                    pmesh.last_cmd_count
                ))
                .default_open(false)
                .show(ui, |ui| {
                    for tref in mesh.texture_refs.iter().take(48) {
                        ui.label(RichText::new(tref).monospace().small());
                    }
                });
            }
            ui.separator();

            let avail = ui.available_size();
            let px_w = ((avail.x * ppp).round() as u32).clamp(256, 2048);
            let px_h = ((avail.y * ppp).round() as u32).clamp(256, 2048);
            pmesh.desired_px = (px_w, px_h);

            if let Some(tex_id) = phyre_tex_id {
                ui.centered_and_justified(|ui| {
                    ui.image(egui::load::SizedTexture::new(tex_id, avail));
                });
            }
        } else if let Some(ref mut panim) = explorer.phyre_anim_preview {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&panim.source_path).strong());
                if panim.from_override {
                    ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                }
                ui.separator();
                ui.label(format!(
                    "{} clips | {} target bones",
                    panim.anim.clips.len(),
                    panim.anim.targets.len()
                ));
            });
            ui.horizontal(|ui| {
                ui.label("Clip filter:");
                ui.text_edit_singleline(&mut panim.clip_filter);
            });
            ui.separator();
            let q = panim.clip_filter.trim().to_ascii_lowercase();
            egui::ScrollArea::vertical().show(ui, |ui| {
                egui::Grid::new("phyre_anim_clip_grid")
                    .striped(true)
                    .min_col_width(60.0)
                    .show(ui, |ui| {
                        ui.strong("Clip");
                        ui.strong("Duration");
                        ui.strong("Anim Ch");
                        ui.strong("Const Ch");
                        ui.strong("Bone Range");
                        ui.end_row();
                        for (clip_idx, clip) in panim.anim.clips.iter().enumerate() {
                            let short = clip.short_name();
                            if !q.is_empty()
                                && !clip.name.to_ascii_lowercase().contains(&q)
                                && !short.to_ascii_lowercase().contains(&q)
                            {
                                continue;
                            }
                            let bone_range = panim
                                .bone_ranges
                                .get(clip_idx)
                                .map(String::as_str)
                                .unwrap_or("-");
                            ui.label(short).on_hover_text(&clip.name);
                            ui.label(format!("{:.3}s", clip.duration()));
                            ui.label(clip.channels.len().to_string());
                            ui.label(clip.constant_channels.len().to_string());
                            ui.label(bone_range);
                            ui.end_row();
                        }
                    });
            });
        } else if let Some(ref mut prev) = explorer.preview {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&prev.source_path).strong());
                if prev.from_override {
                    ui.colored_label(Color32::from_rgb(120, 220, 140), "[OVERRIDE]");
                }
                ui.separator();
                if let Some(layer) = prev.layers.get(prev.active_layer) {
                    ui.label(format!(
                        "{}x{} {:?} (swizzled={})",
                        layer.image.width,
                        layer.image.height,
                        layer.image.pixel_format,
                        layer.image.swizzled
                    ));
                }
                ui.separator();
                ui.checkbox(&mut explorer.fit_to_window, "Fit");
                if !explorer.fit_to_window {
                    ui.add(egui::Slider::new(&mut explorer.zoom_scale, 0.25..=4.0).text("Zoom"));
                }
                if ui
                    .checkbox(&mut explorer.nearest_filter, "Nearest")
                    .changed()
                {
                    actions.filter_changed = true;
                }
            });

            if prev.layers.len() > 1 {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!("Sprite bundle ({} layers):", prev.layers.len()));
                    for (i, layer) in prev.layers.iter().enumerate() {
                        if ui
                            .selectable_label(prev.active_layer == i, format!("#{i}"))
                            .on_hover_text(&layer.label)
                            .clicked()
                        {
                            prev.active_layer = i;
                            actions.layer_changed = true;
                        }
                    }
                });
            }
            ui.separator();

            if let (Some(tex_id), Some(layer)) =
                (prev.texture_id, prev.layers.get(prev.active_layer))
            {
                let img_w = layer.image.width as f32;
                let img_h = layer.image.height as f32;
                let avail = ui.available_size();
                let draw_size = if explorer.fit_to_window {
                    let scale = (avail.x / img_w).min(avail.y / img_h).max(0.05);
                    Vec2::new(img_w * scale, img_h * scale)
                } else {
                    Vec2::new(img_w * explorer.zoom_scale, img_h * explorer.zoom_scale)
                };

                egui::ScrollArea::both().show(ui, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.image(egui::load::SizedTexture::new(tex_id, draw_size));
                    });
                });
            }
        } else {
            ui.centered_and_justified(|ui| {
                ui.label(
                    RichText::new(
                        "Select a GIM texture from Seekmap or first.dat to preview live via wgpu,\n\
                         select a CRI audio track from Audio Banks to play,\n\
                         or click 'Play Visual Novel (F1)' to run the game live.",
                    )
                    .weak(),
                );
            });
        }
    });
}
