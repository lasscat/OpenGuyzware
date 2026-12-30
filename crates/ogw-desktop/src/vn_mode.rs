use egui::{Color32, RichText};
use ogw_engine::{
    compose_side_by_side_comparison_png_labeled, write_human_flag_bundle_with_reference,
    HumanFlagCategory, HumanFlagSeverity, PlayerAction, PlayerOverlayMode, RuntimeBlock,
    SaveSnapshot,
};
use ogw_gfx::{SceneUpscaleFilter, UiUpscaleConfig, UiUpscaleMethod};

use crate::app::{AppMode, DesktopApp};
use crate::companion::{render_companion_panel, sync_dialogue_snapshot, CompanionUiAction};
use crate::diagnostics;
use crate::library_ui::truncate_with_ellipsis;
use crate::patch_ui::{render_patch_overlays, PatchModalAction};
use crate::pmf_player::{ENDING_OVERLAY_REF_HEIGHT, ENDING_OVERLAY_REF_WIDTH};
use crate::reports_ui::{render_reports_window, ReportsUiAction};

fn ui_tex_badge_label(cfg: &UiUpscaleConfig, scene_filter: SceneUpscaleFilter) -> String {
    let base = match cfg.method {
        UiUpscaleMethod::None => "Tex: 1x".to_string(),
        UiUpscaleMethod::ExternalHdPack => "Tex: HDPack".to_string(),
        other => format!("Tex: {} {}x", other.short_label(), cfg.target_scale),
    };
    if scene_filter == SceneUpscaleFilter::Off {
        format!("{base} ▾")
    } else {
        format!("{base}+{} ▾", scene_filter.short_label())
    }
}

/// Fits a 16:9 movie viewport rectangle inside the usable screen area below `top_inset`.
fn fit_movie_viewport(screen: egui::Rect, top_inset: f32) -> egui::Rect {
    let usable_w = screen.width().max(1.0);
    let usable_h = (screen.height() - top_inset).max(1.0);
    let aspect = ENDING_OVERLAY_REF_WIDTH / ENDING_OVERLAY_REF_HEIGHT;
    let (w, h) = if usable_w / usable_h > aspect {
        (usable_h * aspect, usable_h)
    } else {
        (usable_w, usable_w / aspect)
    };
    let min_x = screen.min.x + (usable_w - w) * 0.5;
    let min_y = screen.min.y + top_inset + (usable_h - h) * 0.5;
    egui::Rect::from_min_size(egui::pos2(min_x, min_y), egui::vec2(w, h))
}

impl DesktopApp {
    pub(crate) fn render_playable_frame(&mut self) -> std::time::Duration {
        if !self.ensure_vn_session() {
            self.mode = AppMode::Library;
            self.update_window_title();
            return std::time::Duration::ZERO;
        }

        // Check if the user selected "Game Library" on the native Title Screen
        if self
            .vn
            .as_mut()
            .is_some_and(|v| v.core.take_return_to_library_request())
        {
            self.switch_mode(AppMode::Library);
            return std::time::Duration::ZERO;
        }

        // Keep window fullscreen synchronized with persisted `settings.fullscreen` (including in-game Settings toggles)
        self.sync_window_fullscreen_from_vn();

        // Drain any gamepad input buffered during idle `about_to_wait` polling plus live poll.
        let _ = self.poll_gamepad_into_pending();
        let gp_input = std::mem::take(&mut self.pending_gamepad_input);
        let companion_syncing = self.companion.is_connected() && self.companion.config.sync_enabled;
        if !gp_input.is_empty() {
            if let Some(ref mut vn) = self.vn {
                for act in gp_input.actions {
                    if act == PlayerAction::Advance {
                        if companion_syncing {
                            let before = sync_dialogue_snapshot(vn);
                            vn.handle_action(act, &mut self.audio);
                            let after = sync_dialogue_snapshot(vn);
                            self.companion.on_synced_advance(before, after, false);
                        } else {
                            vn.handle_action(act, &mut self.audio);
                        }
                    } else {
                        vn.handle_action(act, &mut self.audio);
                        if companion_syncing {
                            self.companion.mirror_player_action(act);
                        }
                    }
                }
                if gp_input.scroll_lines != 0 {
                    vn.handle_mouse_wheel(gp_input.scroll_lines, &mut self.audio);
                }
            }
        }
        self.sync_window_fullscreen_from_vn();

        let Some(gpu) = self.gpu.as_mut() else {
            return std::time::Duration::MAX;
        };
        gpu.free_textures(self.reports_ui.textures.drain_pending_free());

        if let Some(ref mut vn) = self.vn {
            if !self.was_playable_animating {
                vn.reset_idle_clock();
            }
            let companion_syncing =
                self.companion.is_connected() && self.companion.config.sync_enabled;
            let prev_snap = companion_syncing.then(|| sync_dialogue_snapshot(vn));
            if let Err(err) = vn.tick(
                &mut self.audio,
                &gpu.device,
                &gpu.queue,
                &mut gpu.compositor,
            ) {
                self.status_message = format!("VN runtime error: {err}");
            }
            if let Some(prev) = prev_snap {
                let curr_snap = sync_dialogue_snapshot(vn);
                self.companion.on_engine_tick(prev, curr_snap);
            }
            if let Some(target_key) = self.companion.take_pending_engine_reveal() {
                if vn.core.overlay_mode == PlayerOverlayMode::InGame
                    && *vn.core.runtime.block() == RuntimeBlock::Dialogue
                {
                    if let Some(ref mut dlg) = vn.core.runtime.host_mut().state.dialogue {
                        if (dlg.script_id, dlg.insn_index) == target_key {
                            dlg.reveal_all();
                        }
                    }
                }
            }
        }

        let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
        let ctx = gpu.egui_ctx.clone();
        let ppp = gpu.window.scale_factor() as f32;
        let is_fullscreen = gpu.window.fullscreen().is_some();

        let mut switch_to_library = false;
        let mut switch_to_explorer = false;
        let mut req_quick_save = false;
        let mut req_quick_load = false;
        let mut req_open_save_slots = false;
        let mut req_open_load_slots = false;
        let mut req_toggle_movie_pause = false;
        let mut req_toggle_fullscreen = false;
        let mut req_jump_script: Option<usize> = None;
        let mut req_switch_disc = false;
        let mut req_toggle_bounds = false;
        let mut req_overlay_action: Option<PlayerAction> = None;
        let mut req_open_patch_credits: Option<(String, String)> = None;
        let mut patch_modal_action: Option<PatchModalAction> = None;
        let mut companion_action: Option<CompanionUiAction> = None;
        let mut reports_action: Option<ReportsUiAction> = None;
        let current_source_path = self
            .vn
            .as_ref()
            .map(|v| {
                v.core
                    .runtime
                    .host()
                    .vfs()
                    .umd()
                    .source_path()
                    .to_path_buf()
            })
            .or_else(|| self.umd_path.clone());
        let current_disc_id = self
            .vn
            .as_ref()
            .map(|v| v.core.runtime.host().disc_id().to_string());
        let companion_connected = self.companion.is_connected();
        let companion_has_frame = self.companion.latest_frame_png().is_some();
        let active_companion_label = self.companion.active_backend_label();

        let active_patch_badge = &self.cached_active_patch_badge;

        let ui_hidden = self.vn.as_ref().is_some_and(|v| {
            v.core.overlay_mode == PlayerOverlayMode::InGame && v.core.runtime.ui_hidden
        });
        let mut measured_hud_h = if ui_hidden {
            0.0
        } else {
            self.vn_hud_height_logical.max(28.0)
        };

        let full_output = ctx.run(raw_input, |ctx| {
            let gpu_ref = &mut *gpu;
            patch_modal_action = render_patch_overlays(ctx, &mut self.patch_ui, &self.library);
            companion_action = render_companion_panel(
                ctx,
                &mut self.companion,
                current_source_path.as_deref(),
                current_disc_id.as_deref(),
                |w, h, rgba, existing| {
                    gpu_ref.update_or_upload_rgba_texture(
                        w,
                        h,
                        rgba,
                        wgpu::FilterMode::Linear,
                        existing,
                    )
                },
            );
            reports_action = render_reports_window(
                ctx,
                &mut self.reports_ui,
                current_disc_id.as_deref(),
                companion_has_frame,
                active_companion_label,
                |w, h, rgba| {
                    gpu_ref.upload_rgba_texture(w, h, rgba, wgpu::FilterMode::Linear, None)
                },
            );
            let Some(ref mut vn) = self.vn else {
                return;
            };
            vn.show_diagnostic_toast(ctx);
            if vn.core.overlay_mode == PlayerOverlayMode::InGame && vn.core.runtime.ui_hidden {
                return;
            }

            if vn.core.overlay_mode == PlayerOverlayMode::Flowchart
                && self.flowchart_search_buf != vn.core.flowchart_search_query
                && !ctx.wants_keyboard_input()
            {
                self.flowchart_search_buf = vn.core.flowchart_search_query.clone();
            }

            let panel_resp = egui::TopBottomPanel::top("vn_hud_bar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let mode = vn.core.overlay_mode;

                    // Primary playback & overlay controls
                    if ui
                        .selectable_label(vn.core.runtime.auto_mode, "Auto")
                        .on_hover_text("Toggle Auto-Advance (A)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_auto();
                    }
                    if ui
                        .selectable_label(vn.core.runtime.skip_read_mode, "Skip")
                        .on_hover_text("Toggle Skip-Read (S / Tab)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_skip_read();
                    }
                    if ui
                        .selectable_label(vn.core.runtime.backlog_open, "Log")
                        .on_hover_text("Toggle Backlog (B / L)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_backlog();
                    }
                    let save_open = mode == PlayerOverlayMode::SaveSlot;
                    let load_open = mode == PlayerOverlayMode::LoadSlot;
                    if ui
                        .selectable_label(save_open, "Save")
                        .on_hover_text("Open Save Slots (F6) • Quick Save (F5)")
                        .clicked()
                    {
                        req_open_save_slots = true;
                    }
                    if ui
                        .selectable_label(load_open, "Load")
                        .on_hover_text("Open Load Slots • Quick Load (F9)")
                        .clicked()
                    {
                        req_open_load_slots = true;
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Flowchart, "Flow")
                        .on_hover_text("Open Route Flowchart (F)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenFlowchart);
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Gallery, "Gallery")
                        .on_hover_text("Open CG / Music / Movie Gallery (G)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenGallery);
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::Settings, "Settings")
                        .on_hover_text("Open Settings (O / F7)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenSettings);
                    }
                    let modern_ui = vn.core.is_modern_ui();
                    let ui_chip_label = if modern_ui {
                        "UI: Modern"
                    } else {
                        "UI: Legacy"
                    };
                    if ui
                        .selectable_label(modern_ui, ui_chip_label)
                        .on_hover_text(
                            "Switch between Legacy (authentic native game UI, default) and Modern (OpenGuyzware procedural UI)",
                        )
                        .clicked()
                    {
                        vn.core.set_modern_ui(!modern_ui);
                    }
                    let upscale_cfg = vn.core.ui_upscale_config();
                    let scene_filter = vn.core.scene_upscale_filter();
                    let scene_strength = vn.core.scene_upscale_strength();
                    let tex_label = ui_tex_badge_label(&upscale_cfg, scene_filter);
                    let tex_hover = if modern_ui {
                        "UI texture upscaling (Legacy mode), GPU scene sharpening & loose HD pack options"
                    } else {
                        "UI texture upscaling, GPU scene sharpening & loose HD pack options"
                    };
                    ui.menu_button(tex_label, |ui| {
                        ui.label(RichText::new("Legacy UI Texture Upscaling").strong());
                        if modern_ui {
                            ui.label(
                                RichText::new("Applies to Legacy (Native) UI mode.")
                                    .size(11.0)
                                    .color(Color32::from_rgb(245, 200, 120)),
                            );
                        }
                        for method in UiUpscaleMethod::ALL {
                            if ui
                                .selectable_label(upscale_cfg.method == method, method.label())
                                .clicked()
                            {
                                vn.core.set_ui_upscale_method(method);
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label("Scale:");
                            for scale in [2u8, 3, 4] {
                                if ui
                                    .selectable_label(
                                        upscale_cfg.target_scale == scale,
                                        format!("{scale}x"),
                                    )
                                    .clicked()
                                {
                                    vn.core.set_ui_upscale_scale(scale);
                                }
                            }
                        });
                        ui.separator();
                        let mut allow_loose = upscale_cfg.allow_loose_hd_packs;
                        if ui
                            .checkbox(&mut allow_loose, "Allow Loose HD Packs (ui_hd/ & scene)")
                            .changed()
                        {
                            vn.core.set_allow_loose_hd_packs(allow_loose);
                        }
                        ui.separator();
                        ui.label(RichText::new("Scene GPU Sharpen").strong());
                        for filter in SceneUpscaleFilter::ALL {
                            if ui
                                .selectable_label(scene_filter == filter, filter.label())
                                .clicked()
                            {
                                vn.core.set_scene_upscale_filter(filter);
                            }
                        }
                        let mut strength = scene_strength;
                        let strength_resp = ui.add(
                            egui::Slider::new(&mut strength, 0.0..=1.0)
                                .text("Strength")
                                .custom_formatter(|v, _| {
                                    format!("{}%", (v * 100.0).round() as u32)
                                }),
                        );
                        if strength_resp.changed() {
                            vn.core.set_scene_upscale_strength(strength);
                        }
                    })
                    .response
                    .on_hover_text(tex_hover);
                    if ui
                        .button("Hide")
                        .on_hover_text("Hide HUD & dialogue window (H)")
                        .clicked()
                    {
                        vn.core.runtime.toggle_ui_hidden();
                    }
                    if ui
                        .selectable_label(mode == PlayerOverlayMode::TitleMenu, "Title")
                        .on_hover_text("Open Title Menu (F4)")
                        .clicked()
                    {
                        req_overlay_action = Some(PlayerAction::OpenTitleMenu);
                    }
                    if ui
                        .selectable_label(is_fullscreen, "Full")
                        .on_hover_text("Toggle Fullscreen (Alt+Enter / F12)")
                        .clicked()
                    {
                        req_toggle_fullscreen = true;
                    }

                    ui.separator();

                    // Live Flowchart search input when Flowchart overlay is active
                    if mode == PlayerOverlayMode::Flowchart {
                        ui.label(RichText::new("Search:").size(11.5).weak());
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.flowchart_search_buf)
                                .desired_width(135.0)
                                .hint_text("Node / script..."),
                        );
                        if resp.changed() {
                            vn.core.set_flowchart_search(&self.flowchart_search_buf);
                        }
                        if (!self.flowchart_search_buf.is_empty()
                            || !vn.core.flowchart_search_query.is_empty())
                            && ui
                                .small_button("×")
                                .on_hover_text("Clear flowchart search")
                                .clicked()
                        {
                            self.flowchart_search_buf.clear();
                            vn.core.clear_flowchart_search();
                        }
                        if !vn.core.flowchart_search_query.is_empty() {
                            let matches = vn.core.matching_flowchart_indices().len();
                            ui.label(
                                RichText::new(format!("{matches} match"))
                                    .size(11.0)
                                    .color(Color32::from_rgb(135, 225, 195)),
                            );
                        }
                        ui.separator();
                    }

                    // Secondary quick utilities
                    if ui
                        .button("Q.Save")
                        .on_hover_text("Quick Save (F5)")
                        .clicked()
                    {
                        req_quick_save = true;
                    }
                    if ui
                        .button("Q.Load")
                        .on_hover_text("Quick Load (F9)")
                        .clicked()
                    {
                        req_quick_load = true;
                    }
                    if !vn.core.runtime.state().inventory.is_empty()
                        && ui
                            .selectable_label(vn.core.inventory_open, "Items")
                            .on_hover_text("Toggle Inventory (I)")
                            .clicked()
                    {
                        vn.core.inventory_open = !vn.core.inventory_open;
                    }
                    if vn.core.runtime.can_switch_disc() {
                        let dnum = vn.core.runtime.active_disc_index() + 1;
                        let total = vn.core.runtime.disc_count();
                        if ui
                            .button(format!("D{dnum}/{total}"))
                            .on_hover_text("Hot-swap Disc 1 ↔ Disc 2 (F8)")
                            .clicked()
                        {
                            req_switch_disc = true;
                        }
                    }
                    if ui
                        .selectable_label(vn.chapter_picker_open, "Chapters")
                        .on_hover_text("Chapter / Script Jump (F3)")
                        .clicked()
                    {
                        vn.chapter_picker_open = !vn.chapter_picker_open;
                    }
                    if ui
                        .selectable_label(vn.core.visual_debug_bounds_visible, "Bounds")
                        .on_hover_text("Toggle Visual Debug Wireframes (Shift+F10)")
                        .clicked()
                    {
                        req_toggle_bounds = true;
                    }
                    if ui
                        .selectable_label(vn.human_flag_modal.open, "Flag Bug")
                        .on_hover_text("Flag a visual/layout bug with clean + annotated PNGs (Shift+F11)")
                        .clicked()
                    {
                        if vn.human_flag_modal.open {
                            vn.human_flag_modal.open = false;
                        } else {
                            vn.open_human_flag_modal();
                        }
                    }
                    let companion_syncing =
                        companion_connected && self.companion.config.sync_enabled;
                    let companion_label = if companion_syncing {
                        RichText::new(format!("{active_companion_label} • SYNC"))
                            .color(Color32::from_rgb(130, 240, 165))
                    } else if companion_connected {
                        RichText::new(format!("{active_companion_label} ●"))
                    } else {
                        RichText::new(active_companion_label)
                    };
                    if ui
                        .selectable_label(self.companion.panel_open, companion_label)
                        .on_hover_text("Side-by-Side Companion Sync & Teleports (Shift+F8)")
                        .clicked()
                    {
                        self.companion.panel_open = !self.companion.panel_open;
                    }
                    if ui
                        .selectable_label(self.reports_ui.open, "Reports")
                        .on_hover_text(
                            "View, edit, and raise GitHub issues for bug reports (Shift+F9)",
                        )
                        .clicked()
                    {
                        if self.reports_ui.open {
                            self.reports_ui.open = false;
                        } else {
                            self.reports_ui.open_and_reload();
                        }
                    }
                    if ui
                        .button("Explorer")
                        .on_hover_text("Switch to Asset Explorer (F1)")
                        .clicked()
                    {
                        switch_to_explorer = true;
                    }
                    if ui
                        .button("Lib")
                        .on_hover_text("Return to Game Library")
                        .clicked()
                    {
                        switch_to_library = true;
                    }
                    if let Some((ref sid, ref pid, ref code, ref pname, ref authors)) =
                        active_patch_badge
                    {
                        let tip = match authors {
                            Some(a) => format!(
                                "Active language patch: {pname} (by {a}) — click for credits/README, or drag another patch onto the window"
                            ),
                            None => format!(
                                "Active language patch: {pname} — click for credits/README, or drag another patch onto the window"
                            ),
                        };
                        if ui
                            .button(
                                RichText::new(format!("🌐 {code}"))
                                    .color(Color32::from_rgb(152, 248, 192)),
                            )
                            .on_hover_text(tip)
                            .clicked()
                        {
                            req_open_patch_credits = Some((sid.clone(), pid.clone()));
                        }
                    }
                    if vn.pmf_player.is_decoding_live() {
                        let progress_txt = vn
                            .pmf_player
                            .playback_progress(&self.audio)
                            .map(|(e, d)| format!(" {e:.0}/{d:.0}s"))
                            .unwrap_or_default();
                        let mlbl = if vn.pmf_player.is_paused() {
                            format!("▶ Movie{progress_txt}")
                        } else {
                            format!("⏸ Movie{progress_txt}")
                        };
                        if ui
                            .button(mlbl)
                            .on_hover_text("Pause / Resume Cutscene (P)")
                            .clicked()
                        {
                            req_toggle_movie_pause = true;
                        }
                        if let Some(overlay) = vn.pmf_player.ending_overlay_state() {
                            ui.label(
                                RichText::new(format!("ED{}", overlay.ending_index))
                                    .size(11.0)
                                    .color(Color32::from_rgb(255, 210, 140)),
                            )
                            .on_hover_text(format!(
                                "Ending overlay script ending{}.csv ({} CG textures)",
                                overlay.ending_index,
                                overlay.loaded_texture_count()
                            ));
                        }
                    }

                    // Concise chapter & BGM pills
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if let Some(ref bgm) = vn.core.runtime.state().active_bgm_label[0] {
                            let bgm_short = truncate_with_ellipsis(bgm, 20);
                            ui.colored_label(
                                Color32::from_rgb(135, 210, 255),
                                format!("♪ {bgm_short}"),
                            )
                            .on_hover_text(bgm);
                        }
                        if let Some(ref ch) = vn.core.runtime.state().chapter_title {
                            let ch_short = truncate_with_ellipsis(ch, 24);
                            ui.label(RichText::new(ch_short).weak().size(11.5))
                                .on_hover_text(ch);
                        } else {
                            let sid = vn.core.runtime.vm().state().script_id;
                            let sname = vn
                                .core
                                .runtime
                                .host()
                                .resolved_scripts()
                                .get(sid)
                                .map(|r| r.stem.as_str())
                                .unwrap_or("?");
                            let pill = truncate_with_ellipsis(&format!("#{sid} {sname}"), 22);
                            ui.label(RichText::new(pill).weak().size(11.5));
                        }
                    });
                });
            });
            measured_hud_h = panel_resp.response.rect.height();

            // PTS-synchronized Gen 3.0 ending movie overlay cues over the fitted 16:9 viewport
            if vn.core.overlay_mode == PlayerOverlayMode::InGame
                && *vn.core.runtime.block() == RuntimeBlock::Movie
            {
                if let Some(overlay) = vn.pmf_player.ending_overlay_state() {
                    let cues = vn.pmf_player.active_ending_overlay_cues(&self.audio);
                    if !cues.is_empty() {
                        let viewport = fit_movie_viewport(ctx.screen_rect(), measured_hud_h);
                        let painter = ctx.layer_painter(egui::LayerId::new(
                            egui::Order::Middle,
                            egui::Id::new("ending_movie_overlay"),
                        ));
                        let sx = viewport.width() / ENDING_OVERLAY_REF_WIDTH;
                        let sy = viewport.height() / ENDING_OVERLAY_REF_HEIGHT;
                        let mut max_alpha = 0.0f32;

                        for cue in &cues {
                            if cue.alpha_norm <= 0.01 {
                                continue;
                            }
                            max_alpha = max_alpha.max(cue.alpha_norm);
                            // When a decoded Event CG texture is already composited into the
                            // `@ALP`-masked video frame, keep the artwork unobstructed; draw
                            // positioned translucent cue cards for unresolved texture layers.
                            if !cue.has_texture {
                                let a = (cue.alpha_norm * 200.0).round().clamp(0.0, 200.0) as u8;
                                let border_a =
                                    (cue.alpha_norm * 235.0).round().clamp(0.0, 235.0) as u8;
                                let card_w =
                                    (220.0 * cue.layer.scale_x.abs().clamp(0.35, 2.5) * sx)
                                        .clamp(68.0, viewport.width() * 0.65);
                                let card_h = (52.0 * cue.layer.scale_y.abs().clamp(0.35, 2.5) * sy)
                                    .clamp(24.0, viewport.height() * 0.35);
                                let (pu, pv) = if cue.layer.anchor <= 8 {
                                    (
                                        f32::from(cue.layer.anchor % 3) * 0.5,
                                        f32::from(cue.layer.anchor / 3) * 0.5,
                                    )
                                } else {
                                    (0.5, 0.5)
                                };
                                let cx = viewport.min.x + cue.layer.x * sx;
                                let cy = viewport.min.y + cue.layer.y * sy;
                                let rect = egui::Rect::from_min_size(
                                    egui::pos2(cx - card_w * pu, cy - card_h * pv),
                                    egui::vec2(card_w, card_h),
                                )
                                .intersect(viewport);
                                if rect.width() >= 12.0 && rect.height() >= 12.0 {
                                    let (r, g, b) = if cue.layer.draw_layer <= 0 {
                                        (26, 38, 66)
                                    } else {
                                        (62, 34, 68)
                                    };
                                    painter.rect_filled(
                                        rect,
                                        6.0,
                                        Color32::from_rgba_unmultiplied(r, g, b, a),
                                    );
                                    painter.rect_stroke(
                                        rect,
                                        6.0,
                                        egui::Stroke::new(
                                            1.0_f32,
                                            Color32::from_rgba_unmultiplied(
                                                220, 232, 255, border_a,
                                            ),
                                        ),
                                        egui::StrokeKind::Inside,
                                    );
                                    painter.text(
                                        rect.center(),
                                        egui::Align2::CENTER_CENTER,
                                        &cue.label,
                                        egui::FontId::proportional(12.0 * sx.clamp(0.75, 1.3)),
                                        Color32::from_rgba_unmultiplied(245, 248, 255, border_a),
                                    );
                                }
                            }
                        }

                        if max_alpha > 0.01 {
                            let elapsed = vn
                                .pmf_player
                                .playback_progress(&self.audio)
                                .map(|(e, _)| e)
                                .unwrap_or(0.0);
                            let badge = format!(
                                "ED{} • {} layer{} • {:.1}s",
                                overlay.ending_index,
                                cues.len(),
                                if cues.len() == 1 { "" } else { "s" },
                                elapsed
                            );
                            let badge_a = (max_alpha * 210.0).round().clamp(90.0, 210.0) as u8;
                            let text_pos = egui::pos2(viewport.max.x - 10.0, viewport.max.y - 10.0);
                            let galley = painter.layout_no_wrap(
                                badge,
                                egui::FontId::proportional(11.0),
                                Color32::from_rgba_unmultiplied(240, 244, 255, badge_a),
                            );
                            let pill_rect = egui::Rect::from_min_max(
                                egui::pos2(
                                    text_pos.x - galley.size().x - 12.0,
                                    text_pos.y - galley.size().y - 6.0,
                                ),
                                text_pos,
                            );
                            painter.rect_filled(
                                pill_rect,
                                4.0,
                                Color32::from_rgba_unmultiplied(
                                    12,
                                    16,
                                    28,
                                    (badge_a as f32 * 0.72) as u8,
                                ),
                            );
                            painter.galley(
                                egui::pos2(pill_rect.min.x + 6.0, pill_rect.min.y + 3.0),
                                galley,
                                Color32::from_rgba_unmultiplied(240, 244, 255, badge_a),
                            );
                        }
                    }
                }
            }

            // Non-blocking Human Bug Flagger modal (`Shift+F11`)
            if vn.human_flag_modal.open {
                let mut open = vn.human_flag_modal.open;
                let disc_id = vn.core.runtime.host().disc_id().to_string();
                let vm = vn.core.runtime.vm().state();
                let script_stem = vn
                    .core
                    .runtime
                    .host()
                    .resolved_scripts()
                    .get(vm.script_id)
                    .map(|r| r.stem.as_str())
                    .unwrap_or("?");
                let ctx_line = format!("{disc_id} • {script_stem} @ {}", vm.pc);
                if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                    open = false;
                }
                egui::Window::new("Flag Bug (Shift+F11)")
                    .open(&mut open)
                    .collapsible(false)
                    .resizable(false)
                    .default_width(360.0)
                    .show(ctx, |ui| {
                        ui.label(RichText::new(ctx_line).weak().size(11.5));
                        ui.add_space(4.0);
                        ui.label(RichText::new("Title (optional)").strong());
                        ui.add(
                            egui::TextEdit::singleline(&mut vn.human_flag_modal.title)
                                .desired_width(f32::INFINITY)
                                .hint_text("Short summary (no dialogue or local paths)..."),
                        );
                        ui.add_space(4.0);
                        ui.label(RichText::new("Category").strong());
                        ui.horizontal_wrapped(|ui| {
                            for cat in HumanFlagCategory::ALL {
                                if ui
                                    .selectable_label(vn.human_flag_modal.category == cat, cat.label())
                                    .clicked()
                                {
                                    vn.human_flag_modal.category = cat;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("Severity").strong());
                        ui.horizontal(|ui| {
                            for sev in HumanFlagSeverity::ALL {
                                if ui
                                    .selectable_label(vn.human_flag_modal.severity == sev, sev.label())
                                    .clicked()
                                {
                                    vn.human_flag_modal.severity = sev;
                                }
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("Note").strong());
                        let note_resp = ui.add(
                            egui::TextEdit::multiline(&mut vn.human_flag_modal.note)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY)
                                .hint_text("Describe the visual or layout issue (no dialogue or local paths)..."),
                        );
                        if vn.human_flag_modal.focus_note {
                            note_resp.request_focus();
                            vn.human_flag_modal.focus_note = false;
                        }
                        if companion_connected || companion_has_frame {
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.checkbox(
                                    &mut vn.human_flag_modal.attach_ppsspp,
                                    format!(
                                        "Attach {active_companion_label} Reference + Side-by-Side Compare"
                                    ),
                                );
                                if companion_connected
                                    && ui
                                        .small_button(format!(
                                            "Grab Fresh {active_companion_label} Frame"
                                        ))
                                        .clicked()
                                {
                                    self.companion.request_screenshot();
                                }
                            });
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if ui.button("Submit Flag").clicked() {
                                vn.human_flag_modal.open_reports_after_submit = false;
                                vn.human_flag_modal.submit_requested = true;
                            }
                            if ui.button("Submit & View Reports").clicked() {
                                vn.human_flag_modal.open_reports_after_submit = true;
                                vn.human_flag_modal.submit_requested = true;
                            }
                            if ui.button("Cancel").clicked() {
                                vn.human_flag_modal.open_reports_after_submit = false;
                                vn.human_flag_modal.submit_requested = false;
                                vn.human_flag_modal.open = false;
                            }
                        });
                    });
                if vn.human_flag_modal.submit_requested || !open {
                    vn.human_flag_modal.open = false;
                }
            }

            // Optional Chapter / Script Selector modal
            if vn.chapter_picker_open {
                let mut open = vn.chapter_picker_open;
                egui::Window::new("Chapter / Script Jump (F3)")
                    .open(&mut open)
                    .default_width(360.0)
                    .default_height(420.0)
                    .show(ctx, |ui| {
                        ui.horizontal(|ui| {
                            ui.label("Filter:");
                            ui.text_edit_singleline(&mut vn.chapter_filter);
                        });
                        ui.separator();
                        let q = vn.chapter_filter.trim().to_ascii_lowercase();
                        egui::ScrollArea::vertical().show(ui, |ui| {
                            for entry in vn.core.runtime.host().resolved_scripts() {
                                if !q.is_empty()
                                    && !entry.stem.to_ascii_lowercase().contains(&q)
                                    && !entry.script_id.to_string().contains(&q)
                                {
                                    continue;
                                }
                                let active =
                                    vn.core.runtime.vm().state().script_id == entry.script_id;
                                let label = format!("[{:03}] {}", entry.script_id, entry.stem);
                                if ui.selectable_label(active, label).clicked() {
                                    req_jump_script = Some(entry.script_id);
                                }
                            }
                        });
                    });
                vn.chapter_picker_open = open;
            }
        });

        gpu.egui_state
            .handle_platform_output(&gpu.window, full_output.platform_output);
        let tris = gpu
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        for (id, delta) in &full_output.textures_delta.set {
            gpu.egui_renderer
                .update_texture(&gpu.device, &gpu.queue, *id, delta);
        }

        let egui_repaint_delay = full_output
            .viewport_output
            .get(&egui::ViewportId::ROOT)
            .map(|v| v.repaint_delay)
            .unwrap_or(std::time::Duration::MAX);

        let screen_desc = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [gpu.config.width, gpu.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };

        let output_frame = match gpu.surface.get_current_texture() {
            Ok(frame) => frame,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                gpu.surface.configure(&gpu.device, &gpu.config);
                return std::time::Duration::from_millis(16);
            }
            Err(_) => return std::time::Duration::from_millis(16),
        };

        // Consume F11 only after acquiring a valid frame, so resize/loss can retry.
        let dump = self
            .vn
            .as_mut()
            .is_some_and(|vn| vn.core.take_diagnostic_dump_request());
        let flag_submit = self
            .vn
            .as_mut()
            .is_some_and(|vn| std::mem::take(&mut vn.human_flag_modal.submit_requested));
        let snap_photo = self
            .vn
            .as_ref()
            .is_some_and(|vn| vn.core.has_pending_free_photo_snap());

        // Capture paired HUD-free clean.png + annotated.png BEFORE the normal swapchain frame.
        // Submit clean first so glyph-atlas uploads for annotated tags cannot overwrite clean glyphs.
        if flag_submit {
            if let Some(ref mut vn) = self.vn {
                let capture_tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("ogw-human-flag-capture"),
                    size: output_frame.texture.size(),
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: gpu.config.format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                        | wgpu::TextureUsages::TEXTURE_BINDING
                        | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let capture_view = capture_tex.create_view(&wgpu::TextureViewDescriptor::default());
                let prev_bounds = vn.core.visual_debug_bounds_visible;
                let prev_debug = vn.core.debug_overlay_visible;
                let prev_vp = vn.core.last_viewport;

                vn.core.visual_debug_bounds_visible = false;
                vn.core.debug_overlay_visible = false;
                let mut clean_enc =
                    gpu.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ogw-human-flag-clean-encoder"),
                        });
                vn.render_scene(
                    &gpu.device,
                    &gpu.queue,
                    &mut clean_enc,
                    &capture_view,
                    &mut gpu.compositor,
                    gpu.config.width,
                    gpu.config.height,
                    0.0,
                    &self.audio,
                );
                let clean_rb = diagnostics::Readback::record_texture(
                    &gpu.device,
                    &mut clean_enc,
                    &capture_tex,
                );
                gpu.queue.submit(Some(clean_enc.finish()));
                let clean_png = clean_rb.png(&gpu.device);

                vn.core.visual_debug_bounds_visible = true;
                vn.core.debug_overlay_visible = false;
                let mut ann_enc =
                    gpu.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("ogw-human-flag-annotated-encoder"),
                        });
                vn.render_scene(
                    &gpu.device,
                    &gpu.queue,
                    &mut ann_enc,
                    &capture_view,
                    &mut gpu.compositor,
                    gpu.config.width,
                    gpu.config.height,
                    0.0,
                    &self.audio,
                );
                let ann_rb =
                    diagnostics::Readback::record_texture(&gpu.device, &mut ann_enc, &capture_tex);
                gpu.queue.submit(Some(ann_enc.finish()));
                let ann_png = ann_rb.png(&gpu.device);
                let qa_flag_codes = vn.core.last_visual_qa_flag_codes().to_vec();

                vn.core.visual_debug_bounds_visible = prev_bounds;
                vn.core.debug_overlay_visible = prev_debug;
                vn.core.last_viewport = prev_vp;

                match (clean_png, ann_png) {
                    (Ok(clean_bytes), Ok(ann_bytes)) => {
                        let open_reports_after_submit =
                            std::mem::take(&mut vn.human_flag_modal.open_reports_after_submit);
                        let mut flag = vn.core.build_human_bug_flag(
                            vn.human_flag_modal.category,
                            vn.human_flag_modal.severity,
                            &vn.human_flag_modal.note,
                            qa_flag_codes,
                        );
                        let trimmed_title = vn.human_flag_modal.title.trim();
                        flag.title = (!trimmed_title.is_empty()).then(|| trimmed_title.to_string());
                        let ref_opt = if vn.human_flag_modal.attach_ppsspp {
                            self.companion.latest_frame_png()
                        } else {
                            None
                        };
                        let ref_emu = self
                            .companion
                            .latest_frame_emulator()
                            .unwrap_or_else(|| self.companion.active_backend());
                        if ref_opt.is_some() {
                            flag.reference_emulator = Some(ref_emu.display_name().to_string());
                        }
                        let compare_bytes = ref_opt.and_then(|ref_bytes| {
                            compose_side_by_side_comparison_png_labeled(
                                &clean_bytes,
                                ref_bytes,
                                ref_emu.display_name(),
                            )
                            .ok()
                        });
                        let base_dir = self.reports_ui.flags_dir.clone();
                        match write_human_flag_bundle_with_reference(
                            &base_dir,
                            &flag,
                            &clean_bytes,
                            &ann_bytes,
                            ref_opt,
                            compare_bytes.as_deref(),
                        ) {
                            Ok(bundle_path) => {
                                if let Ok(snap_bytes) =
                                    serde_json::to_vec_pretty(&vn.core.runtime.save_snapshot())
                                {
                                    let _ = std::fs::write(
                                        bundle_path.join("engine_state.json"),
                                        snap_bytes,
                                    );
                                }
                                if self.companion.is_connected() {
                                    self.companion
                                        .save_state_to_bundle(&bundle_path, Some(&flag.disc_id));
                                }
                                let folder = bundle_path
                                    .file_name()
                                    .map(|s| s.to_string_lossy().into_owned())
                                    .unwrap_or_else(|| bundle_path.display().to_string());
                                vn.human_flag_modal.title.clear();
                                vn.human_flag_modal.note.clear();
                                let msg = format!("Flagged {} -> {folder}", flag.bug_key);
                                eprintln!("{msg}");
                                vn.set_diagnostic_toast(msg);
                                if open_reports_after_submit || self.reports_ui.open {
                                    self.reports_ui.open_select_bundle(&folder);
                                }
                            }
                            Err(err) => {
                                let msg = format!("Failed to save bug flag bundle: {err}");
                                eprintln!("{msg}");
                                vn.set_diagnostic_toast(msg);
                            }
                        }
                    }
                    (clean_res, ann_res) => {
                        let err = clean_res
                            .err()
                            .or_else(|| ann_res.err())
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| "unknown readback error".to_string());
                        let msg = format!("Bug flag screenshot capture failed: {err}");
                        eprintln!("{msg}");
                        vn.set_diagnostic_toast(msg);
                    }
                }
            }
        }

        let offscreen = if dump || snap_photo {
            diagnostics::capture_target(&gpu.device, &output_frame.texture)
        } else {
            None
        };
        let view = offscreen
            .as_ref()
            .unwrap_or(&output_frame.texture)
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = gpu
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("ogw-desktop-vn-encoder"),
            });

        if !ui_hidden && !snap_photo {
            self.vn_hud_height_logical = measured_hud_h;
        }
        let top_bar_logical_h = if ui_hidden || snap_photo {
            0.0
        } else {
            measured_hud_h
        };

        // Pass 1: Native HiDPI wgpu 2D scene compositor + Japanese ruby text & VN UI
        if let Some(ref mut vn) = self.vn {
            vn.render_scene(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                &view,
                &mut gpu.compositor,
                gpu.config.width,
                gpu.config.height,
                top_bar_logical_h * ppp,
                &self.audio,
            );
        }

        // Pass 2: Slim egui HUD bar & optional Save/Chapter modals layered on top (`LoadOp::Load`).
        // Omitted on single-frame HUD-free Free Photo snap captures.
        if !snap_photo {
            gpu.egui_renderer.update_buffers(
                &gpu.device,
                &gpu.queue,
                &mut encoder,
                &tris,
                &screen_desc,
            );
            {
                let rpass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("ogw-desktop-vn-hud-pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Load,
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                });
                let mut rpass = rpass.forget_lifetime();
                gpu.egui_renderer.render(&mut rpass, &tris, &screen_desc);
            }
        }

        let readback = (dump || snap_photo).then(|| {
            diagnostics::Readback::record(
                &gpu.device,
                &mut encoder,
                &output_frame.texture,
                offscreen.as_ref(),
            )
        });
        gpu.queue.submit(Some(encoder.finish()));
        output_frame.present();

        if let (Some(vn), Some(readback)) = (&mut self.vn, readback) {
            let png_res = readback.png(&gpu.device);
            if snap_photo {
                match &png_res {
                    Ok(bytes) => {
                        let _ = vn.core.save_free_photo_png_bytes(bytes);
                    }
                    Err(err) => {
                        let _ = vn.core.take_free_photo_snap_request();
                        vn.notify(format!("Photo capture failed: {err}"));
                    }
                }
                gpu.window.request_redraw();
            }
            if dump {
                let dir = self.library_path.with_file_name("diagnostics");
                vn.dump_diagnostics(&dir, png_res);
            }
        }

        for id in &full_output.textures_delta.free {
            gpu.egui_renderer.free_texture(id);
        }

        // Process deferred VN actions
        if let Some((sid, pid)) = req_open_patch_credits {
            self.open_patch_credits(&sid, &pid);
        }
        if let Some(pact) = patch_modal_action {
            self.handle_patch_modal_action(pact);
        }
        if switch_to_library {
            self.switch_mode(AppMode::Library);
            return std::time::Duration::ZERO;
        }
        if switch_to_explorer {
            self.switch_mode(AppMode::Explorer);
            return std::time::Duration::ZERO;
        }
        if req_toggle_fullscreen {
            self.toggle_fullscreen();
        }
        if let Some(ract) = reports_action {
            match ract {
                ReportsUiAction::JumpToScript {
                    disc_id,
                    script_id,
                    script_stem,
                } => {
                    let bundle_dir = self
                        .reports_ui
                        .selected_bundle
                        .as_deref()
                        .and_then(|sel| {
                            self.reports_ui.records.iter().find(|r| {
                                r.bundle_name == sel
                                    && r.flag.disc_id == disc_id
                                    && r.flag.script_id == script_id
                            })
                        })
                        .or_else(|| {
                            self.reports_ui.records.iter().find(|r| {
                                r.flag.disc_id == disc_id
                                    && r.flag.script_id == script_id
                                    && r.flag.script_stem.eq_ignore_ascii_case(&script_stem)
                            })
                        })
                        .map(|r| r.bundle_dir.clone());
                    if let Some(ref mut vn) = self.vn {
                        self.companion.clear_pending_text_sync();
                        vn.stop_movie(&mut self.audio);
                        self.audio.stop_vn_all();
                        let mut restored_exact = false;
                        if let Some(ref dir) = bundle_dir {
                            let snap_path = dir.join("engine_state.json");
                            if let Ok(bytes) = std::fs::read(&snap_path) {
                                if let Ok(snap) = serde_json::from_slice::<SaveSnapshot>(&bytes) {
                                    if vn.core.runtime.restore_snapshot(snap).is_ok() {
                                        vn.core.overlay_mode = PlayerOverlayMode::InGame;
                                        vn.core.dispatch_audio(&mut self.audio);
                                        restored_exact = true;
                                    }
                                }
                            }
                        }
                        if !restored_exact {
                            let _ = vn.core.runtime.start_script_id(script_id);
                            vn.core.overlay_mode = PlayerOverlayMode::InGame;
                        }
                        let active_source_path = vn.core.runtime.host().vfs().umd().source_path();
                        let companion_label = self.companion.active_backend_label();
                        let companion_msg = if self.companion.is_connected() {
                            let restored_state = bundle_dir.as_ref().is_some_and(|dir| {
                                self.companion.restore_state_from_bundle(
                                    dir,
                                    Some(&disc_id),
                                    Some(active_source_path),
                                )
                            });
                            if restored_state {
                                format!(" + {companion_label} state")
                            } else if self.companion.teleport_for_script(
                                &disc_id,
                                &script_stem,
                                Some(active_source_path),
                            ) {
                                format!(" + {companion_label} bookmark")
                            } else {
                                String::new()
                            }
                        } else {
                            String::new()
                        };
                        self.reports_ui.open = false;
                        let mode_lbl = if restored_exact {
                            "Restored exact report scene"
                        } else {
                            "Jumped to report script"
                        };
                        vn.notify(format!("{mode_lbl}: {script_stem}{companion_msg}"));
                    }
                }
                ReportsUiAction::CaptureCompanionIntoReport { bundle_dir } => {
                    self.capture_companion_into_report(&bundle_dir);
                }
            }
        }
        if let Some(ref mut vn) = self.vn {
            if let Some(c_act) = companion_action {
                match c_act {
                    CompanionUiAction::StepBoth => {
                        if self.companion.is_connected() && self.companion.config.sync_enabled {
                            let before = sync_dialogue_snapshot(vn);
                            vn.handle_action(PlayerAction::Advance, &mut self.audio);
                            let after = sync_dialogue_snapshot(vn);
                            self.companion.on_synced_advance(before, after, true);
                        } else {
                            vn.handle_action(PlayerAction::Advance, &mut self.audio);
                        }
                    }
                    CompanionUiAction::NudgeEngineAdvance => {
                        self.companion.clear_pending_text_sync();
                        vn.handle_action(PlayerAction::Advance, &mut self.audio);
                    }
                    CompanionUiAction::OpenFlagBugWithComparison => {
                        self.companion.pending_flag_capture = false;
                        if self.companion.is_connected() {
                            self.companion.request_screenshot();
                        }
                        vn.open_human_flag_modal();
                        vn.human_flag_modal.attach_ppsspp = true;
                    }
                    CompanionUiAction::OpenReports => {
                        self.reports_ui.open_and_reload();
                    }
                    CompanionUiAction::PinPairedTeleport => {
                        let disc_id = vn.core.runtime.host().disc_id().to_string();
                        let vm = vn.core.runtime.vm().state();
                        let script_id = vm.script_id;
                        let pc = vm.pc;
                        let script_stem = vn
                            .core
                            .runtime
                            .host()
                            .resolved_scripts()
                            .get(script_id)
                            .map(|r| r.stem.clone())
                            .unwrap_or_else(|| format!("script_{script_id}"));
                        match serde_json::to_vec_pretty(&vn.core.runtime.save_snapshot()) {
                            Ok(json_bytes) => {
                                match self.companion.save_paired_bookmark(
                                    &disc_id,
                                    script_id,
                                    &script_stem,
                                    pc,
                                    &json_bytes,
                                ) {
                                    Ok(_) => vn.notify(self.companion.last_status.clone()),
                                    Err(err) => vn.notify(format!("Bookmark failed: {err}")),
                                }
                            }
                            Err(err) => {
                                vn.notify(format!("Failed to serialize snapshot: {err}"));
                            }
                        }
                    }
                    CompanionUiAction::LoadPairedTeleport {
                        bookmark,
                        engine_save_path,
                        state_path: _,
                        savedata_dir: _,
                    } => {
                        self.companion.clear_pending_text_sync();
                        vn.stop_movie(&mut self.audio);
                        self.audio.stop_vn_all();
                        let restored_exact = std::fs::read(&engine_save_path)
                            .ok()
                            .and_then(|bytes| serde_json::from_slice::<SaveSnapshot>(&bytes).ok())
                            .is_some_and(|snap| vn.core.runtime.restore_snapshot(snap).is_ok());
                        if restored_exact {
                            vn.core.overlay_mode = PlayerOverlayMode::InGame;
                            vn.core.dispatch_audio(&mut self.audio);
                        } else {
                            let _ = vn.core.runtime.start_script_id(bookmark.script_id);
                            vn.core.overlay_mode = PlayerOverlayMode::InGame;
                        }
                        let active_source_path = vn.core.runtime.host().vfs().umd().source_path();
                        let companion_ok = self
                            .companion
                            .teleport_to_bookmark(&bookmark, Some(active_source_path));
                        let emu_name = bookmark.backend.display_name();
                        let msg = if companion_ok {
                            format!("Teleported both to {}", bookmark.label)
                        } else if restored_exact {
                            format!(
                                "Restored engine to {} ({emu_name} not teleported)",
                                bookmark.label
                            )
                        } else {
                            format!(
                                "Jumped engine to {} ({emu_name} not teleported)",
                                bookmark.label
                            )
                        };
                        vn.notify(msg);
                    }
                    CompanionUiAction::SyncQuickSave => {
                        req_quick_save = true;
                    }
                    CompanionUiAction::SyncQuickLoad => {
                        req_quick_load = true;
                    }
                }
            }
            if req_quick_save {
                if let Some(ref gpu) = self.gpu {
                    if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                        vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                    }
                }
                vn.quick_save();
                let disc_id = vn.core.runtime.host().disc_id().to_string();
                self.companion.sync_quick_save(&disc_id);
            }
            if req_quick_load {
                self.companion.clear_pending_text_sync();
                vn.quick_load(&mut self.audio);
                let disc_id = vn.core.runtime.host().disc_id().to_string();
                let active_source_path = vn.core.runtime.host().vfs().umd().source_path();
                self.companion
                    .sync_quick_load(&disc_id, Some(active_source_path));
            }
            if req_open_save_slots {
                if vn.core.overlay_mode == PlayerOverlayMode::SaveSlot {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    if let Some(ref gpu) = self.gpu {
                        if vn.core.overlay_mode == PlayerOverlayMode::InGame {
                            vn.refresh_gpu_thumbnail(&gpu.device, &gpu.queue, &gpu.compositor);
                        }
                    }
                    vn.core.open_save_slot_overlay(PlayerOverlayMode::InGame);
                }
            }
            if req_open_load_slots {
                if vn.core.overlay_mode == PlayerOverlayMode::LoadSlot {
                    vn.handle_action(PlayerAction::CancelOrHideUi, &mut self.audio);
                } else {
                    vn.core.open_load_slot_overlay(PlayerOverlayMode::InGame);
                }
            }
            if req_toggle_movie_pause {
                vn.toggle_movie_pause(&self.audio);
            }
            if let Some(sid) = req_jump_script {
                self.companion.clear_pending_text_sync();
                vn.stop_movie(&mut self.audio);
                self.audio.stop_vn_all();
                match vn.core.runtime.start_script_id(sid) {
                    Ok(()) => {
                        vn.core.overlay_mode = PlayerOverlayMode::InGame;
                        vn.chapter_picker_open = false;
                        let disc_id = vn.core.runtime.host().disc_id().to_string();
                        let script_stem = vn
                            .core
                            .runtime
                            .host()
                            .resolved_scripts()
                            .get(sid)
                            .map(|r| r.stem.clone())
                            .unwrap_or_default();
                        let active_source_path = vn.core.runtime.host().vfs().umd().source_path();
                        let teleported = self.companion.teleport_for_script(
                            &disc_id,
                            &script_stem,
                            Some(active_source_path),
                        );
                        let emu_label = self.companion.active_backend_label();
                        let msg = if self.companion.is_connected() {
                            if teleported {
                                format!("Jumped to script #{sid} ({emu_label} teleported)")
                            } else {
                                format!("Jumped to script #{sid} (no pinned {emu_label} state)")
                            }
                        } else {
                            format!("Jumped to script #{sid}")
                        };
                        vn.notify(msg);
                    }
                    Err(err) => vn.notify(format!("Jump failed: {err}")),
                }
            }
            if req_switch_disc {
                vn.switch_next_disc(&mut self.audio);
            }
            if req_toggle_bounds {
                vn.handle_action(PlayerAction::ToggleVisualDebugBounds, &mut self.audio);
            }
            if let Some(act) = req_overlay_action {
                vn.stop_movie(&mut self.audio);
                vn.handle_action(act, &mut self.audio);
            }
            if vn.core.take_return_to_library_request() {
                self.switch_mode(AppMode::Library);
            }
        }
        egui_repaint_delay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_tex_badge_label_with_optional_scene_sharpen_suffix() {
        let base_auto = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::Auto,
            allow_loose_hd_packs: true,
        };
        let base_off = UiUpscaleConfig {
            enabled: false,
            target_scale: 2,
            method: UiUpscaleMethod::None,
            allow_loose_hd_packs: true,
        };
        let base_pack = UiUpscaleConfig {
            enabled: true,
            target_scale: 3,
            method: UiUpscaleMethod::ExternalHdPack,
            allow_loose_hd_packs: true,
        };

        assert_eq!(
            ui_tex_badge_label(&base_auto, SceneUpscaleFilter::Off),
            "Tex: Auto 2x ▾"
        );
        assert_eq!(
            ui_tex_badge_label(&base_auto, SceneUpscaleFilter::Cas),
            "Tex: Auto 2x+CAS ▾"
        );
        assert_eq!(
            ui_tex_badge_label(&base_off, SceneUpscaleFilter::AnimeCrisp),
            "Tex: 1x+Crisp ▾"
        );
        assert_eq!(
            ui_tex_badge_label(&base_pack, SceneUpscaleFilter::Cas),
            "Tex: HDPack+CAS ▾"
        );
    }
}
