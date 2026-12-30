use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{
    compose_phyre_scene_commands, lint_ui_layout, mat4_from_offset_yaw_scale, mat4_mul,
    push_backlog_overlay_interactive_styled, push_banner_ui_at_styled, push_choice_menu_ui_styled,
    push_confirm_dialog_ui_styled, push_dialogue_box_ui_styled,
    push_mobile_touch_hud_ui_with_inset, push_movie_handoff_ui, push_movie_loading_ui,
    push_mp_topic_menu_ui_styled, push_ois_choice_ui_styled, push_ois_hit_indicator_ui,
    push_oreimo_document_ui_styled, push_panel_box, push_toradora_hud_ui_styled,
    push_toradora_map_select_ui_styled, push_tsukkomi_hud_styled, push_visual_debug_bounds_ui,
    BacklogEntryView, BlendMode, CameraTransform, ChoiceButtonView, ConfirmDialogView,
    DialogueBoxView, DrawCommand, InventoryItemView, MeshCommand, MobileTouchHudView,
    MpTopicItemView, MpTopicMenuView, MpTopicOptionView, OisChoiceButtonView, OreimoDocumentView,
    PhyreRenderOptions, PhyreScenePart, PhyreSubmesh, QuadCommand, SceneCompositor,
    TextRenderOptions, TextureRef, ToradoraHudView, ToradoraMapEventView, ToradoraMapSelectView,
    TownMapPinView, TsukkomiHudView, ViewportRect, VisualDebugBoundsView, VisualDebugBox,
    VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_live2d::BlendMode as Live2dBlendMode;
use ogw_motionportrait::FGEO2_SOLID_TEXTURE_KEY;
use ogw_script::LayerSlot;

use super::{
    ui_render_style_for, AudioOutputBackend, GalleryTab, PlayerOverlayMode, ToradoraExtraTab,
    VnPlayerCore,
};
use crate::assets::Gen3PhyrePartRole;
use crate::save::OreimoDocumentKind;
use crate::scene::{
    background_layer_slots, foreground_layer_slots, layer_renders_behind_portraits,
    layer_source_uv, layer_source_uv_for_generation, RuntimeBlock,
};

impl VnPlayerCore {
    /// Builds all world, Live2D, MotionPortrait/3D rig, video, and HiDPI UI draw commands
    /// (covering both in-game VN mode and all Milestone 7 native overlays), uploads textures and
    /// dirty glyphs, and renders the full frame via `SceneCompositor`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        compositor: &mut SceneCompositor,
        surface_w: u32,
        surface_h: u32,
        top_inset_px: f32,
    ) {
        self.render_scene_with_audio(
            device,
            queue,
            encoder,
            target_view,
            compositor,
            surface_w,
            surface_h,
            top_inset_px,
            None,
        );
    }

    /// Same as [`Self::render_scene`], additionally reading live BGM progress & loop status from
    /// `audio` when rendering the Extras Music & Cast Commentary Player or Clock Mode.
    #[allow(clippy::too_many_arguments)]
    pub fn render_scene_with_audio(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        compositor: &mut SceneCompositor,
        surface_w: u32,
        surface_h: u32,
        top_inset_px: f32,
        audio: Option<&dyn AudioOutputBackend>,
    ) {
        if self.compositor_cache_dirty {
            compositor.clear_texture_cache();
            self.portrait_gpu_keys.clear();
            self.slot_thumb_gpu_uploaded.clear();
            self.ui_skin_textures_uploaded = false;
            self.ui_skin_cache_dirty = false;
            self.compositor_cache_dirty = false;
        } else if self.ui_skin_cache_dirty {
            compositor.remove_textures_with_prefix("ui_skin/");
            self.ui_skin_textures_uploaded = false;
            self.ui_skin_cache_dirty = false;
        }
        if !self.settings.modern_ui && !self.ui_skin_textures_uploaded {
            if let Some(resolved) = &self.resolved_ui_skin {
                for (key, gim) in &resolved.textures {
                    compositor.ensure_texture(device, queue, key, gim.width, gim.height, &gim.rgba);
                }
            }
            self.ui_skin_textures_uploaded = true;
        }
        if self.transition_snapshot_dirty {
            compositor.invalidate_transition_snapshot();
            self.transition_snapshot_dirty = false;
        }
        self.glyph_atlas.begin_frame();

        let usable_h = ((surface_h as f32) - top_inset_px).max(1.0) as u32;
        let mut vp = ViewportRect::fit_aspect(surface_w, usable_h);
        vp.surface_height = surface_h.max(1) as f32;
        vp.offset_y += top_inset_px;
        self.last_viewport = vp;

        let mut commands: Vec<DrawCommand> = Vec::with_capacity(512);
        let mut ui_quads: Vec<QuadCommand> = Vec::with_capacity(256);
        let mut actor_bounds: Vec<VisualDebugBox> = Vec::new();
        self.choice_hit_rects.clear();
        self.backlog_hit_rects.clear();
        self.hud_hit_rects.clear();

        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu => {
                self.render_title_overlay(device, queue, compositor, &mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                self.render_load_slot_overlay(device, queue, compositor, &mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::Flowchart => {
                self.render_flowchart_overlay(&mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::Gallery => {
                self.render_gallery_overlay(
                    device,
                    queue,
                    compositor,
                    &mut commands,
                    &mut ui_quads,
                    vp.scale,
                    audio,
                );
            }
            PlayerOverlayMode::Settings => {
                self.render_settings_overlay(&mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::Gen3Hub => {
                self.render_gen3_hub_overlay(&mut ui_quads, vp.scale);
            }
            PlayerOverlayMode::InGame => {
                self.render_ingame_scene(
                    device,
                    queue,
                    compositor,
                    &mut commands,
                    &mut ui_quads,
                    &mut actor_bounds,
                    vp.scale,
                );
            }
        }

        if self.debug_overlay_visible && self.overlay_mode != PlayerOverlayMode::InGame {
            self.render_debug_inspector(&mut ui_quads, vp.scale, &[]);
        }

        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());

        if let Some((ref msg, rem)) = self.toast_message {
            let a = rem.clamp(0.0, 1.0);
            if a > 0.01 && !msg.is_empty() {
                let font_size = 8.2;
                let max_text_w = 260.0;
                let fitted = self
                    .glyph_atlas
                    .truncate_plain_text(msg, max_text_w, font_size, vp.scale);
                let tw = self
                    .glyph_atlas
                    .measure_plain_width(&fitted, font_size, vp.scale);
                let toast_w = (tw + 20.0).clamp(72.0, VIRTUAL_WIDTH - 24.0);
                let toast_h = 15.5;
                let toast_x = (468.0 - toast_w).max(12.0);
                let toast_y = if self.overlay_mode == PlayerOverlayMode::InGame
                    && !self.runtime.backlog_open
                {
                    152.0
                } else if self.overlay_mode == PlayerOverlayMode::Flowchart {
                    204.0
                } else {
                    228.0
                };
                if let Some(skin) = ui_style.active_legacy_skin() {
                    let pal = skin.palette;
                    push_panel_box(
                        &mut ui_quads,
                        [toast_x, toast_y, toast_w, toast_h],
                        [
                            pal.panel_fill[0],
                            pal.panel_fill[1],
                            pal.panel_fill[2],
                            pal.panel_fill[3] * a,
                        ],
                        [
                            pal.panel_border[0],
                            pal.panel_border[1],
                            pal.panel_border[2],
                            pal.panel_border[3] * a,
                        ],
                        0.8,
                        if pal.is_light_surface {
                            0.14 * a
                        } else {
                            0.26 * a
                        },
                        true,
                    );
                    ui_quads.push(QuadCommand::solid_hud(
                        [toast_x, toast_y, 2.5, toast_h],
                        [
                            pal.accent_rgb[0],
                            pal.accent_rgb[1],
                            pal.accent_rgb[2],
                            0.95 * a,
                        ],
                    ));
                    self.glyph_atlas.push_plain_text_styled(
                        &mut ui_quads,
                        &fitted,
                        toast_x + (toast_w - tw) * 0.5,
                        toast_y + 3.2,
                        font_size,
                        vp.scale,
                        [
                            pal.body_text[0],
                            pal.body_text[1],
                            pal.body_text[2],
                            pal.body_text[3] * a,
                        ],
                        pal.body_shadow.map(|s| [s[0], s[1], s[2], s[3] * a]),
                    );
                } else {
                    push_panel_box(
                        &mut ui_quads,
                        [toast_x, toast_y, toast_w, toast_h],
                        [0.04, 0.07, 0.14, 0.90 * a],
                        [0.58, 0.84, 1.0, 0.80 * a],
                        0.8,
                        0.26 * a,
                        true,
                    );
                    ui_quads.push(QuadCommand::solid_hud(
                        [toast_x, toast_y, 2.5, toast_h],
                        [0.50, 0.88, 1.0, 0.95 * a],
                    ));
                    self.glyph_atlas.push_plain_text(
                        &mut ui_quads,
                        &fitted,
                        toast_x + (toast_w - tw) * 0.5,
                        toast_y + 3.2,
                        font_size,
                        vp.scale,
                        [1.0, 0.98, 0.92, a],
                        true,
                    );
                }
            }
        }

        if let Some((pending, selected_confirm)) = self.pending_confirm {
            self.choice_hit_rects = push_confirm_dialog_ui_styled(
                &mut ui_quads,
                &mut self.glyph_atlas,
                &ConfirmDialogView {
                    title: pending.title(),
                    message: pending.message(),
                    confirm_label: pending.confirm_label(),
                    cancel_label: "Cancel",
                    selected_confirm,
                    destructive: pending.is_destructive(),
                },
                vp.scale,
                &ui_style,
            );
        }

        if self.visual_debug_bounds_visible {
            let mut all_ui_hits =
                Vec::with_capacity(self.choice_hit_rects.len() + self.backlog_hit_rects.len());
            all_ui_hits.extend_from_slice(&self.choice_hit_rects);
            all_ui_hits.extend_from_slice(&self.backlog_hit_rects);
            // Lint live UI geometry BEFORE pushing the wireframe overlay so debug quads do not lint themselves.
            let qa_flags = lint_ui_layout(&ui_quads, &all_ui_hits);
            self.last_visual_qa_flag_codes = qa_flags.iter().map(|f| f.code.clone()).collect();
            let dialogue_guide_rects = if self.overlay_mode == PlayerOverlayMode::InGame
                && !self.runtime.ui_hidden
                && self.runtime.state().dialogue.is_some()
                && (self.runtime.state().window_open || self.runtime.state().window_alpha > 0.01)
            {
                if let Some(skin) = ui_style.active_legacy_skin() {
                    Some((
                        skin.dialogue_layout.box_rect,
                        skin.dialogue_layout.nameplate_rect,
                    ))
                } else {
                    Some(([12.0, 188.0, 456.0, 76.0], [16.0, 170.0, 130.0, 16.0]))
                }
            } else {
                None
            };
            push_visual_debug_bounds_ui(
                &mut ui_quads,
                &mut self.glyph_atlas,
                &VisualDebugBoundsView {
                    ui_hit_rects: &all_ui_hits,
                    touch_hud_hits: &self.hud_hit_rects,
                    actor_bounds: &actor_bounds,
                    qa_flags: &qa_flags,
                    dialogue_guide_rects,
                },
                vp.scale,
            );
        }

        // Upload updated HiDPI glyph atlas only when new glyphs were rasterized
        if self.glyph_atlas.is_dirty() {
            let (aw, ah) = self.glyph_atlas.dimensions();
            compositor.update_glyph_atlas_region(
                device,
                queue,
                aw,
                ah,
                self.glyph_atlas.rgba_bytes(),
                self.glyph_atlas.dirty_y_range(),
            );
            self.glyph_atlas.clear_dirty();
        }

        let clear_color = wgpu::Color {
            r: 0.03,
            g: 0.035,
            b: 0.05,
            a: 1.0,
        };

        if self.overlay_mode == PlayerOverlayMode::InGame {
            let mut post_fx = self.runtime.state().build_post_effect_state();
            post_fx.scene_upscale_filter = self.settings.scene_upscale_filter;
            post_fx.scene_upscale_strength = self.settings.scene_upscale_strength;
            let capture_prev = self
                .runtime
                .host_mut()
                .state
                .scene_transition
                .take_snapshot_flag();
            let state = self.runtime.state();
            // Camera pan/zoom stay in world space; camera shake is applied uniformly in the GPU post pass.
            let camera = CameraTransform {
                offset_x: state.camera.offset_x,
                offset_y: state.camera.offset_y,
                zoom: state.camera.zoom,
            };
            let ui_cmds: Vec<DrawCommand> = ui_quads.into_iter().map(DrawCommand::Quad).collect();
            compositor.render_scene_and_ui_with_effects(
                device,
                queue,
                encoder,
                target_view,
                vp,
                camera,
                &commands,
                &ui_cmds,
                post_fx,
                capture_prev,
                clear_color,
            );
        } else {
            // For overlay screens (such as Toradora Card Viewer 3D rig preview), render overlay UI
            // quads first and any preview 3D meshes in `commands` cleanly on top (with depth buffer),
            // except Clock Mode and Gen 3.0 Free Photo Studio where `commands` holds the full-screen
            // stage/backdrop + live character render behind the HUD!
            let scene_behind_hud = self.overlay_mode == PlayerOverlayMode::Gallery
                && ((self.gallery_ui.tab == GalleryTab::ToradoraExtras
                    && self.gallery_ui.toradora_tab == ToradoraExtraTab::MpClock)
                    || self.gallery_ui.tab == GalleryTab::FreePhoto);
            let ordered: Vec<DrawCommand> = if scene_behind_hud {
                commands
                    .into_iter()
                    .chain(ui_quads.into_iter().map(DrawCommand::Quad))
                    .collect()
            } else {
                ui_quads
                    .into_iter()
                    .map(DrawCommand::Quad)
                    .chain(commands)
                    .collect()
            };
            compositor.render_commands(
                device,
                queue,
                encoder,
                target_view,
                vp,
                CameraTransform::default(),
                &ordered,
                clear_color,
            );
        }
    }

    pub(super) fn render_debug_inspector(
        &mut self,
        ui: &mut Vec<QuadCommand>,
        scale: f32,
        actors: &[String],
    ) {
        let runtime = &self.runtime;
        let vm = runtime.vm().state();
        let d = runtime.diagnostics();
        let s = runtime.state();
        let trace: Vec<_> = d
            .trace()
            .iter()
            .skip(d.trace().len().saturating_sub(12))
            .map(|op| runtime.host().expand_trace(op).summary())
            .collect();
        let layers: Vec<_> = s
            .layers
            .values()
            .filter(|l| l.visible)
            .map(|l| {
                format!(
                    "{:?} #{} α{:.2} {}",
                    l.layer,
                    l.image_id,
                    l.alpha,
                    l.asset_path.as_deref().unwrap_or("unresolved")
                )
            })
            .collect();
        let mut audio = Vec::new();
        for (i, label) in s.active_bgm_label.iter().enumerate() {
            if let Some(label) = label {
                audio.push(format!("BGM {i} {label}"));
            }
        }
        if let Some(voice) = &s.active_voice_label {
            audio.push(format!("Voice {voice}"));
        } else if let Some(v) = &s.dialogue {
            if v.voice_id >= 0 || v.voicepack_entry.is_some() {
                audio.push(format!(
                    "Voice #{} {:.0}ms lip={}",
                    v.voice_id,
                    v.voice_elapsed_ms,
                    v.voicepack_entry.is_some()
                ));
            }
        }
        if let Some(se) = &s.last_se_label {
            audio.push(format!("SE {se}"));
        }
        let warnings = d.warnings_and_errors();
        let diagnostics: Vec<_> = warnings
            .iter()
            .skip(warnings.len().saturating_sub(3))
            .map(|e| ogw_gfx::DebugDiagnosticView {
                is_error: e.severity == crate::DiagnosticSeverity::Error,
                message: &e.message,
            })
            .collect();
        let view = ogw_gfx::DebugInspectorView {
            disc_id: runtime.host().disc_id(),
            generation: &format!("{:?}", runtime.host().generation()),
            script_stem: runtime
                .host()
                .resolved_scripts()
                .get(vm.script_id)
                .map_or("?", |r| r.stem.as_str()),
            pc: vm.pc,
            frame_ms: self.frame_ms,
            fps: if self.frame_ms > 0.0 {
                1000.0 / self.frame_ms
            } else {
                0.0
            },
            warnings: d.counters.warnings,
            errors: d.counters.errors,
            trace: &trace,
            layers: &layers,
            actors,
            audio: &audio,
            diagnostics: &diagnostics,
        };
        ogw_gfx::push_debug_inspector_ui(ui, &mut self.glyph_atlas, &view, scale);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_ingame_scene(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
        commands: &mut Vec<DrawCommand>,
        ui_quads: &mut Vec<QuadCommand>,
        actor_bounds: &mut Vec<VisualDebugBox>,
        vp_scale: f32,
    ) {
        // Count the submitted meshes during the normal draw pass. Re-evaluating a rig
        // for the inspector would add work and could change its animation state.
        let mut actor_rows = Vec::new();
        let collect_bounds = self.visual_debug_bounds_visible;
        let debug_camera = if collect_bounds {
            let cam = &self.runtime.state().camera;
            CameraTransform {
                offset_x: cam.offset_x,
                offset_y: cam.offset_y,
                zoom: cam.zoom,
            }
        } else {
            CameraTransform::default()
        };
        // 0. Live PMF video frame (when external video decoder bridge is active)
        if let Some(ref video_key) = self.active_video_frame_key {
            commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                video_key.clone(),
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [1.0, 1.0, 1.0, 1.0],
            )));
        } else {
            // 1. Background & Event CG layers (world space, behind portraits)
            let gen3_chat_mode = self.runtime.host().state.gen3.chat_mode;
            {
                let state = self.runtime.state();
                if gen3_chat_mode {
                    // Render native pastel gingham Chat-ADV wallpaper when available, falling back
                    // to a dark backdrop in Modern UI or if the disc lacks `chat_1..5.dds.phyre`.
                    let chat_bg_slice =
                        ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref())
                            .active_legacy_skin()
                            .and_then(|skin| {
                                let idx = state
                                    .gen3
                                    .chat_portrait_slot
                                    .as_ref()
                                    .map(|p| (p.slot as usize).saturating_sub(1).min(4))
                                    .unwrap_or(0);
                                skin.gen3_chat_backdrops[idx].as_ref().or_else(|| {
                                    skin.gen3_chat_backdrops.iter().find_map(|s| s.as_ref())
                                })
                            });
                    if let Some(slice) = chat_bg_slice {
                        let mut quad = QuadCommand::textured_hud(
                            slice.tex_key.clone(),
                            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                            [1.0, 1.0, 1.0, 1.0],
                        );
                        quad.uv = slice.uv;
                        commands.push(DrawCommand::Quad(quad));
                    } else {
                        commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                            [0.06, 0.07, 0.13, 1.0],
                        )));
                    }
                    let dlg_top = if state.window_open && state.dialogue.is_some() {
                        184.0f32
                    } else {
                        VIRTUAL_HEIGHT
                    };
                    if let Some(ref bg_panel) = state.gen3.chat_bg_slot {
                        if bg_panel.visible && bg_panel.alpha > 0.001 {
                            if let (Some(ref path), Some(ref layers)) =
                                (&bg_panel.texture_path, &bg_panel.texture)
                            {
                                if let Some(img) = layers.first() {
                                    let key = format!("{path}#chatbg");
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    let mut rect = bg_panel.rect_virtual();
                                    let uv = layer_source_uv(img);
                                    if uv[2] < 0.999 {
                                        let cx = rect[0] + rect[2] * 0.5;
                                        rect[2] *= uv[2];
                                        rect[0] = cx - rect[2] * 0.5;
                                    }
                                    if rect[1] + rect[3] > dlg_top {
                                        rect[1] = (dlg_top - rect[3]).max(8.0);
                                    }
                                    let mut quad = QuadCommand::textured_world(
                                        key,
                                        rect,
                                        [1.0, 1.0, 1.0, bg_panel.alpha],
                                    );
                                    quad.uv = uv;
                                    commands.push(DrawCommand::Quad(quad));
                                }
                            }
                        }
                    }
                    if let Some(ref ch_panel) = state.gen3.chat_portrait_slot {
                        if ch_panel.visible && ch_panel.alpha > 0.001 {
                            if let (Some(ref path), Some(ref layers)) =
                                (&ch_panel.texture_path, &ch_panel.texture)
                            {
                                if let Some(img) = layers.first() {
                                    let key = format!("{path}#chatsp");
                                    compositor.ensure_texture(
                                        device, queue, &key, img.width, img.height, &img.rgba,
                                    );
                                    let mut rect = ch_panel.rect_virtual();
                                    if rect[1] + rect[3] > dlg_top + 2.0 {
                                        rect[1] = (dlg_top + 2.0 - rect[3]).max(6.0);
                                    }
                                    if collect_bounds {
                                        actor_bounds.push(VisualDebugBox {
                                            label: "ChatSP".into(),
                                            rect: transform_world_rect(rect, debug_camera),
                                        });
                                    }
                                    commands.push(DrawCommand::Quad(QuadCommand::textured_world(
                                        key,
                                        rect,
                                        [1.0, 1.0, 1.0, ch_panel.alpha],
                                    )));
                                }
                            }
                        }
                    }
                } else {
                    let generation = self.runtime.host().generation();
                    let bg_slots = background_layer_slots(generation);
                    for slot in bg_slots {
                        if let Some(layer) = state.layers.get(&slot) {
                            if layer.visible && layer.alpha > 0.001 {
                                if let (Some(ref path), Some(ref textures)) =
                                    (&layer.asset_path, &layer.textures)
                                {
                                    if let Some(img) = textures.first() {
                                        let key = format!("{path}#0");
                                        compositor.ensure_texture(
                                            device, queue, &key, img.width, img.height, &img.rgba,
                                        );
                                        let w = VIRTUAL_WIDTH * layer.scale;
                                        let h = VIRTUAL_HEIGHT * layer.scale;
                                        let x = (VIRTUAL_WIDTH - w) * 0.5;
                                        let y = (VIRTUAL_HEIGHT - h) * 0.5;
                                        let mut quad = QuadCommand::textured_world(
                                            key,
                                            [x, y, w, h],
                                            [1.0, 1.0, 1.0, layer.alpha],
                                        );
                                        quad.uv = layer_source_uv_for_generation(generation, img);
                                        commands.push(DrawCommand::Quad(quad));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            // 2a. Live2D 1.x portrait actors (`OP 1500`) — HiDPI indexed triangle meshes
            for actor in self.runtime.host_mut().state.live2d_portraits.values_mut() {
                if !actor.visible || actor.tint[3] <= 0.001 {
                    continue;
                }
                let mut tex_keys: Vec<String> = Vec::with_capacity(actor.textures.len());
                for (idx, img) in actor.textures.iter().enumerate() {
                    let key = actor
                        .texture_paths
                        .get(idx)
                        .cloned()
                        .unwrap_or_else(|| format!("l2d_tex_{}_{idx}", actor.model_id));
                    compositor
                        .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                    tex_keys.push(key);
                }
                let actor_tint = actor.effective_tint();
                let meshes = actor.evaluate_meshes_virtual();
                let valid_count = meshes
                    .iter()
                    .filter(|m| tex_keys.get(m.texture_index as usize).is_some())
                    .count();
                let use_alpha_group = actor_tint[3] < 0.999 && valid_count > 1;
                let mut actor_cmds: Vec<DrawCommand> = Vec::with_capacity(valid_count);
                for mesh in meshes {
                    let Some(tex_key) = tex_keys.get(mesh.texture_index as usize) else {
                        continue;
                    };
                    let blend = match mesh.blend_mode {
                        Live2dBlendMode::Alpha => BlendMode::Alpha,
                        Live2dBlendMode::Additive => BlendMode::Additive,
                        Live2dBlendMode::Multiply => BlendMode::Multiply,
                    };
                    let mesh_alpha = if use_alpha_group {
                        mesh.opacity.clamp(0.0, 1.0)
                    } else {
                        (actor_tint[3] * mesh.opacity).clamp(0.0, 1.0)
                    };
                    actor_cmds.push(DrawCommand::Mesh(MeshCommand::textured_world(
                        tex_key.clone(),
                        mesh.positions,
                        mesh.uvs,
                        mesh.indices,
                        [actor_tint[0], actor_tint[1], actor_tint[2], mesh_alpha],
                        blend,
                    )));
                }
                let mesh_count = actor_cmds.len();
                if collect_bounds {
                    if let Some(rect) = bounds_from_draw_commands(&actor_cmds, debug_camera) {
                        actor_bounds.push(VisualDebugBox {
                            label: format!("L2D#{}", actor.slot),
                            rect,
                        });
                    }
                }
                if use_alpha_group {
                    commands.push(DrawCommand::AlphaGroup {
                        commands: actor_cmds,
                        alpha: actor_tint[3],
                    });
                } else {
                    commands.extend(actor_cmds);
                }
                if self.debug_overlay_visible {
                    actor_rows.push(format!(
                        "Live2D #{} ({:.0},{:.0}) {} mesh {} tex lip {:.2}",
                        actor.slot,
                        actor.x,
                        actor.y,
                        mesh_count,
                        actor.textures.len(),
                        actor.instance.mouth_open(),
                    ));
                }
            }

            // 2b. MotionPortrait / 3D Rig actor (`OP 800..823` in Toradora! Portable!) + `.fgeo2` stage prop
            if let Some(ref actor) = self.runtime.host().state.motion_portrait {
                if actor.instance.visible && actor.instance.alpha > 0.001 {
                    for (key, img) in actor.all_textures() {
                        compositor
                            .ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                    }
                    let mut meshes = actor.evaluate_meshes_virtual();
                    if self.debug_overlay_visible {
                        let [x, y, _, _] = actor.instance.viewport;
                        actor_rows.push(format!(
                            "MP #{} ({x:.0},{y:.0}) {} mesh {} tex lip {:.2}",
                            actor.model_id,
                            meshes.len(),
                            actor.all_textures().count(),
                            actor.instance.mouth_open,
                        ));
                    }
                    meshes.sort_by_key(|m| m.draw_order);
                    let group_alpha = actor.instance.alpha.clamp(0.0, 1.0);
                    let use_alpha_group = group_alpha < 0.999 && meshes.len() > 1;
                    let mut mp_cmds: Vec<DrawCommand> = Vec::with_capacity(meshes.len());
                    for mesh in meshes {
                        let is_solid = mesh.texture_key == FGEO2_SOLID_TEXTURE_KEY;
                        let color = if is_solid {
                            let alpha = if use_alpha_group {
                                mesh.opacity.clamp(0.0, 1.0)
                            } else {
                                (mesh.opacity * group_alpha).clamp(0.0, 1.0)
                            };
                            [0.86, 0.74, 0.48, alpha]
                        } else {
                            let alpha = if use_alpha_group {
                                (mesh.opacity / group_alpha).clamp(0.0, 1.0)
                            } else {
                                mesh.opacity.clamp(0.0, 1.0)
                            };
                            [1.0, 1.0, 1.0, alpha]
                        };
                        let mut mc = MeshCommand::projected_3d(
                            mesh.texture_key,
                            mesh.positions,
                            mesh.depths,
                            mesh.uvs,
                            mesh.indices,
                            color,
                            mesh.depth_test,
                            mesh.depth_write,
                            mesh.cull_backface,
                            true,
                        );
                        if is_solid {
                            mc.texture = TextureRef::SolidWhite;
                        }
                        mp_cmds.push(DrawCommand::Mesh(mc));
                    }
                    if collect_bounds {
                        if let Some(rect) = bounds_from_draw_commands(&mp_cmds, debug_camera) {
                            actor_bounds.push(VisualDebugBox {
                                label: format!("MP#{}", actor.model_id),
                                rect,
                            });
                        }
                    }
                    if use_alpha_group {
                        commands.push(DrawCommand::AlphaGroup {
                            commands: mp_cmds,
                            alpha: group_alpha,
                        });
                    } else {
                        commands.extend(mp_cmds);
                    }
                }
            }

            // 2b-gen3. PS3 PhyreEngine 3D stage (`OP 1009`) + multi-part skinned actors (`OP 1003..1028`, `OP 1705`)
            {
                let gen3_state = &self.runtime.host().state.gen3;
                let mouth_open = self
                    .runtime
                    .state()
                    .dialogue
                    .as_ref()
                    .map(|d| d.sample_mouth_open(self.runtime.external_voice_rms()))
                    .unwrap_or(0.0);
                let has_stage = gen3_state.stage_bundle.is_some();
                let has_actors = gen3_state
                    .actors
                    .values()
                    .any(|a| a.visible && a.bundle.is_some());

                if !gen3_chat_mode && (has_stage || has_actors) {
                    type SegTexResolver<'a> = Box<dyn Fn(&PhyreSubmesh) -> Option<String> + 'a>;
                    type SegAlphaResolver<'a> =
                        Box<dyn Fn(&PhyreSubmesh) -> ogw_gfx::AlphaMode + 'a>;
                    struct PartSpec<'a> {
                        mesh: &'a ogw_gfx::PhyreMesh,
                        world_mats: Option<Vec<ogw_gfx::Mat4>>,
                        options: PhyreRenderOptions,
                        tex_resolver_idx: usize,
                        alpha_resolver_idx: Option<usize>,
                    }
                    let gen3_cam = gen3_state.effective_camera();
                    let mut resolver_fns: Vec<SegTexResolver<'_>> = Vec::new();
                    let mut alpha_resolver_fns: Vec<SegAlphaResolver<'_>> = Vec::new();
                    let mut part_specs: Vec<PartSpec<'_>> = Vec::new();
                    let mut stage_has_alpha_blend = false;

                    // Upload stage textures and queue static 3D stage geometry with per-submesh
                    // alpha mode (`Opaque` / `AlphaTest` / `AlphaBlend`).
                    if let Some(ref stage_bundle) = gen3_state.stage_bundle {
                        stage_has_alpha_blend = stage_bundle
                            .texture_alpha_modes
                            .values()
                            .any(|m| matches!(m, ogw_gfx::AlphaMode::AlphaBlend));
                        for (key, img) in &stage_bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        for part in &stage_bundle.parts {
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let resolver_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            let seg_alphas: Vec<ogw_gfx::AlphaMode> = part
                                .segment_textures
                                .iter()
                                .map(|tex_opt| {
                                    tex_opt
                                        .as_deref()
                                        .or(part.default_texture_key.as_deref())
                                        .and_then(|k| stage_bundle.texture_alpha_modes.get(k))
                                        .copied()
                                        .unwrap_or(ogw_gfx::AlphaMode::Opaque)
                                })
                                .collect();
                            let default_alpha = part
                                .default_texture_key
                                .as_deref()
                                .and_then(|k| stage_bundle.texture_alpha_modes.get(k))
                                .copied()
                                .unwrap_or(ogw_gfx::AlphaMode::Opaque);
                            let alpha_idx = alpha_resolver_fns.len();
                            alpha_resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_alphas.get(i).copied())
                                    .unwrap_or(default_alpha)
                            }));
                            part_specs.push(PartSpec {
                                mesh: &part.mesh,
                                world_mats: None,
                                options: PhyreRenderOptions::stage_opaque(),
                                tex_resolver_idx: resolver_idx,
                                alpha_resolver_idx: Some(alpha_idx),
                            });
                        }
                    }

                    let stage_part_end = part_specs.len();

                    // Upload character + accessory textures and evaluate hierarchical FK rigs.
                    let mut total_rig_parts = 0usize;
                    let mut total_tex = 0usize;
                    let mut actor_part_ranges: Vec<(String, usize, usize)> = Vec::new();
                    for actor in gen3_state.actors.values() {
                        if !actor.visible {
                            continue;
                        }
                        let Some(ref bundle) = actor.bundle else {
                            continue;
                        };
                        if bundle.parts.is_empty() {
                            continue;
                        }
                        let part_start = part_specs.len();
                        for (key, img) in &bundle.textures {
                            compositor.ensure_texture(
                                device, queue, key, img.width, img.height, &img.rgba,
                            );
                        }
                        total_tex += bundle.textures.len();
                        let eval_rig = actor.evaluate_rig_poses(mouth_open);
                        let actor_world = mat4_from_offset_yaw_scale(
                            [actor.x_offset, 0.0, 0.0],
                            actor.yaw_rad,
                            actor.scale,
                        );
                        let mut char_opts = PhyreRenderOptions::character();
                        char_opts.model_matrix = actor_world;

                        for part in &bundle.parts {
                            let world_mats = match part.role {
                                Gen3PhyrePartRole::Body => eval_rig.body_world.clone(),
                                Gen3PhyrePartRole::Hair => eval_rig.hair_world.clone(),
                                Gen3PhyrePartRole::Face => eval_rig.face_world.clone(),
                                _ => None,
                            };
                            let mesh_ptr = &*part.mesh;
                            let seg_textures = part.segment_textures.clone();
                            let default_tex = part.default_texture_key.clone();
                            let resolver_idx = resolver_fns.len();
                            resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                mesh_ptr
                                    .submeshes
                                    .iter()
                                    .position(|s| std::ptr::eq(s, sub))
                                    .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                    .or_else(|| default_tex.clone())
                            }));
                            part_specs.push(PartSpec {
                                mesh: &part.mesh,
                                world_mats,
                                options: char_opts,
                                tex_resolver_idx: resolver_idx,
                                alpha_resolver_idx: None,
                            });
                            total_rig_parts += 1;
                        }

                        for (acc_idx, acc) in actor.accessories.iter().enumerate() {
                            for (key, img) in &acc.textures {
                                compositor.ensure_texture(
                                    device, queue, key, img.width, img.height, &img.rgba,
                                );
                            }
                            let acc_root = eval_rig
                                .accessory_roots
                                .get(acc_idx)
                                .copied()
                                .unwrap_or_else(ogw_gfx::mat4_identity);
                            let mut acc_opts = PhyreRenderOptions::character();
                            acc_opts.model_matrix = mat4_mul(&acc_root, &actor_world);
                            for part in &acc.parts {
                                let mesh_ptr = &*part.mesh;
                                let seg_textures = part.segment_textures.clone();
                                let default_tex = part.default_texture_key.clone();
                                let resolver_idx = resolver_fns.len();
                                resolver_fns.push(Box::new(move |sub: &PhyreSubmesh| {
                                    mesh_ptr
                                        .submeshes
                                        .iter()
                                        .position(|s| std::ptr::eq(s, sub))
                                        .and_then(|i| seg_textures.get(i).and_then(|o| o.clone()))
                                        .or_else(|| default_tex.clone())
                                }));
                                part_specs.push(PartSpec {
                                    mesh: &part.mesh,
                                    world_mats: None,
                                    options: acc_opts,
                                    tex_resolver_idx: resolver_idx,
                                    alpha_resolver_idx: None,
                                });
                            }
                        }
                        if collect_bounds {
                            actor_part_ranges.push((
                                format!("3D:{}", actor.name),
                                part_start,
                                part_specs.len(),
                            ));
                        }
                    }

                    let scene_parts: Vec<PhyreScenePart<'_>> = part_specs
                        .iter()
                        .map(|spec| PhyreScenePart {
                            mesh: spec.mesh,
                            world_mats: spec.world_mats.as_deref(),
                            options: spec.options,
                            resolve_texture: resolver_fns[spec.tex_resolver_idx].as_ref(),
                            resolve_alpha_mode: spec
                                .alpha_resolver_idx
                                .map(|i| alpha_resolver_fns[i].as_ref()),
                        })
                        .collect();
                    let has_alpha_blend = stage_has_alpha_blend
                        || scene_parts.iter().any(|p| {
                            matches!(p.options.alpha_mode, ogw_gfx::AlphaMode::AlphaBlend)
                        });
                    let phyre_cmds = if collect_bounds && !has_alpha_blend {
                        // Emit stage once and each actor slice once so debug bounds reuse the
                        // already-emitted draw commands instead of skinning/projecting twice.
                        let mut emitted = Vec::new();
                        if stage_part_end > 0 {
                            emitted.extend(compose_phyre_scene_commands(
                                &scene_parts[..stage_part_end],
                                &gen3_cam,
                            ));
                        }
                        let mut cursor = stage_part_end;
                        for (label, start, end) in actor_part_ranges {
                            if start > cursor {
                                emitted.extend(compose_phyre_scene_commands(
                                    &scene_parts[cursor..start],
                                    &gen3_cam,
                                ));
                            }
                            let cmd_start = emitted.len();
                            emitted.extend(compose_phyre_scene_commands(
                                &scene_parts[start..end],
                                &gen3_cam,
                            ));
                            if let Some(rect) =
                                bounds_from_draw_commands(&emitted[cmd_start..], debug_camera)
                            {
                                actor_bounds.push(VisualDebugBox { label, rect });
                            }
                            cursor = end;
                        }
                        if cursor < scene_parts.len() {
                            emitted.extend(compose_phyre_scene_commands(
                                &scene_parts[cursor..],
                                &gen3_cam,
                            ));
                        }
                        emitted
                    } else {
                        let emitted = compose_phyre_scene_commands(&scene_parts, &gen3_cam);
                        if collect_bounds && !actor_part_ranges.is_empty() {
                            // Project each actor slice directly when transparent draws are
                            // present so global alpha-blend sorting and variable submesh command
                            // counts never misalign debug bounds.
                            for (label, start, end) in actor_part_ranges {
                                let actor_cmds = compose_phyre_scene_commands(
                                    &scene_parts[start..end],
                                    &gen3_cam,
                                );
                                if let Some(rect) =
                                    bounds_from_draw_commands(&actor_cmds, debug_camera)
                                {
                                    actor_bounds.push(VisualDebugBox { label, rect });
                                }
                            }
                        }
                        emitted
                    };
                    let total_cmds = phyre_cmds.len();
                    commands.extend(phyre_cmds);

                    if self.debug_overlay_visible {
                        actor_rows.push(format!(
                            "Phyre3D stage={} parts={} cmds={} tex={}",
                            gen3_state.stage_bundle_name.as_deref().unwrap_or("none"),
                            total_rig_parts,
                            total_cmds,
                            total_tex,
                        ));
                    }
                }
            }

            // 2c. Static 2D character portraits (`5xx` fallback sprite bundles)
            let tint = self.runtime.state().portrait_tint;
            let is_bustup_backend = matches!(
                self.runtime.host().vfs().features().portrait_backend,
                ogw_vfs::PortraitBackend::LayeredSprite2d
                    | ogw_vfs::PortraitBackend::Live2dAndLayeredSprite2d
            );
            let gen3_chat_mode = self.runtime.host().state.gen3.chat_mode;
            for portrait in self.runtime.host_mut().state.portraits.values_mut() {
                if !portrait.visible || portrait.alpha <= 0.001 {
                    continue;
                }
                if gen3_chat_mode {
                    continue;
                }
                if self.debug_overlay_visible {
                    let path = portrait.asset_path.as_deref().unwrap_or_default();
                    let kind = if path
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case("sup"))
                    {
                        "Sup"
                    } else if is_bustup_backend || path.to_ascii_lowercase().contains("bustup") {
                        "BustUp"
                    } else {
                        "Sprite"
                    };
                    actor_rows.push(format!(
                        "{kind} #{} ({:.0},{:.0}) 0 mesh {} tex lip {:.2}",
                        portrait.slot,
                        portrait.x,
                        portrait.y,
                        portrait.layers.as_ref().map_or(0, |layers| layers.len()),
                        portrait.mouth_open,
                    ));
                }
                if let Some(composed) = portrait.composed_sprite_mut() {
                    let path = portrait.asset_path.as_deref().unwrap_or_default();
                    let gpu_key = format!("portrait_comp_slot_{}", portrait.slot);
                    let needs_upload = self
                        .portrait_gpu_keys
                        .get(&portrait.slot)
                        .is_none_or(|(p, s)| p != path || s != &composed.key_suffix);
                    if needs_upload {
                        compositor.upsert_texture(
                            device,
                            queue,
                            &gpu_key,
                            composed.image.width,
                            composed.image.height,
                            &composed.image.rgba,
                        );
                        self.portrait_gpu_keys
                            .insert(portrait.slot, (path.to_string(), composed.key_suffix));
                    }
                    if collect_bounds {
                        actor_bounds.push(VisualDebugBox {
                            label: format!("P#{}", portrait.slot),
                            rect: transform_world_rect(composed.dest_rect, debug_camera),
                        });
                    }
                    let mut quad = QuadCommand::textured_world(
                        gpu_key,
                        composed.dest_rect,
                        [tint[0], tint[1], tint[2], portrait.alpha],
                    );
                    quad.uv = composed.src_uv;
                    commands.push(DrawCommand::Quad(quad));
                } else if let Some(ref path) = portrait.asset_path {
                    if let Some(ref layers) = portrait.layers {
                        let mut part_min_x = f32::INFINITY;
                        let mut part_min_y = f32::INFINITY;
                        let mut part_max_x = f32::NEG_INFINITY;
                        let mut part_max_y = f32::NEG_INFINITY;
                        for part in portrait.render_parts() {
                            if let Some(img) = layers.get(part.layer_index) {
                                let key = format!("{path}#{}", part.layer_index);
                                compositor.ensure_texture(
                                    device, queue, &key, img.width, img.height, &img.rgba,
                                );
                                if collect_bounds {
                                    let [x, y, w, h] = part.dest_rect;
                                    part_min_x = part_min_x.min(x);
                                    part_min_y = part_min_y.min(y);
                                    part_max_x = part_max_x.max(x + w);
                                    part_max_y = part_max_y.max(y + h);
                                }
                                let mut quad = QuadCommand::textured_world(
                                    key,
                                    part.dest_rect,
                                    [tint[0], tint[1], tint[2], portrait.alpha],
                                );
                                quad.uv = part.src_uv;
                                commands.push(DrawCommand::Quad(quad));
                            }
                        }
                        if collect_bounds
                            && part_min_x.is_finite()
                            && part_min_y.is_finite()
                            && part_max_x >= part_min_x
                            && part_max_y >= part_min_y
                        {
                            actor_bounds.push(VisualDebugBox {
                                label: format!("P#{}", portrait.slot),
                                rect: transform_world_rect(
                                    [
                                        part_min_x,
                                        part_min_y,
                                        part_max_x - part_min_x,
                                        part_max_y - part_min_y,
                                    ],
                                    debug_camera,
                                ),
                            });
                        }
                    }
                }
            }

            let state = self.runtime.state();

            // 3. Foreground Cut-Ins, Effect Overlays, and Auxiliary layers
            let generation = self.runtime.host().generation();
            let fg_slots = foreground_layer_slots(generation);
            for (_, layer) in state.layers.iter().filter(|(s, _)| {
                fg_slots.contains(s)
                    || (matches!(**s, LayerSlot::Auxiliary(_))
                        && !layer_renders_behind_portraits(generation, **s))
            }) {
                if layer.visible && layer.alpha > 0.001 {
                    if let (Some(ref path), Some(ref textures)) =
                        (&layer.asset_path, &layer.textures)
                    {
                        if let Some(img) = textures.first() {
                            let key = format!("{path}#0");
                            compositor.ensure_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
                            let w = VIRTUAL_WIDTH * layer.scale;
                            let h = VIRTUAL_HEIGHT * layer.scale;
                            let x = (VIRTUAL_WIDTH - w) * 0.5;
                            let y = (VIRTUAL_HEIGHT - h) * 0.5;
                            let mut quad = QuadCommand::textured_world(
                                key,
                                [x, y, w, h],
                                [1.0, 1.0, 1.0, layer.alpha],
                            );
                            quad.uv = layer_source_uv(img);
                            commands.push(DrawCommand::Quad(quad));
                        }
                    }
                }
            }

            // 4. Tsukkomi cut-in sprite (if active)
            if let Some(ref tsuk) = state.tsukkomi {
                if let (Some(ref path), Some(ref textures)) =
                    (&tsuk.cutin_asset_path, &tsuk.cutin_texture)
                {
                    if let Some(img) = textures.first() {
                        let key = format!("{path}#0");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let w = (img.width as f32).min(VIRTUAL_WIDTH);
                        let h = (img.height as f32).min(VIRTUAL_HEIGHT);
                        commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                            key,
                            [(VIRTUAL_WIDTH - w) * 0.5, (VIRTUAL_HEIGHT - h) * 0.5, w, h],
                            [1.0, 1.0, 1.0, 1.0],
                        )));
                    }
                }
            }

            // 5. Screen fade overlay (`OP 202` mode 0; flashes `OP 203` & GPU wipe/iris/curtain transitions run in `pipeline_post`)
            if !state.screen_overlay.is_flash
                && !state.scene_transition.is_active()
                && state.screen_overlay.alpha > 0.002
            {
                let [r, g, b] = state.screen_overlay.color_rgb;
                commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                    [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                    [r, g, b, state.screen_overlay.alpha],
                )));
            }
        }

        if self.debug_overlay_visible {
            self.render_debug_inspector(ui_quads, vp_scale, &actor_rows);
        }

        // 6. HiDPI VN UI overlays (skipped when `ui_hidden == true`)
        let ui_style = ui_render_style_for(&self.settings, self.resolved_ui_skin.as_ref());
        let state = self.runtime.state();
        if !self.runtime.ui_hidden {
            let inv_views: Vec<InventoryItemView<'_>> = state
                .inventory
                .iter()
                .map(|item| InventoryItemView {
                    name: &item.name,
                    description: &item.description,
                })
                .collect();
            let pin_views: Vec<TownMapPinView<'_>> = state
                .map_pins
                .iter()
                .map(|p| TownMapPinView {
                    name: &p.name,
                    x: p.x,
                    y: p.y,
                })
                .collect();
            let map_labels: Vec<&str> = state.map_event_labels.iter().map(String::as_str).collect();
            let sos_hud_label = if state.location_name.is_some() {
                state.location_name.clone()
            } else if state.sos_state.active {
                Some(format!(
                    "S.O.S. • Tension:{} • Mood:{}/{}/{}/{}",
                    state.sos_state.tension,
                    state.sos_state.mood[0],
                    state.sos_state.mood[1],
                    state.sos_state.mood[2],
                    state.sos_state.mood[3],
                ))
            } else if state.sos2_state.active || state.sos2_state.day > 0 {
                let phase = state.sos2_state.phase_id.as_deref().unwrap_or("A01");
                Some(format!(
                    "S.O.S. II • {} Day {} {:02}:{:02}",
                    phase,
                    state.sos2_state.day.max(1),
                    state.sos2_state.hour,
                    state.sos2_state.minute,
                ))
            } else if let Some(ref tag) = state.toaru.current_day_hour_tag {
                Some(format!("Toaru • {tag}"))
            } else if !state.anohana.unlocked_keywords.is_empty() {
                Some(format!(
                    "Anohana • Keywords: {}",
                    state.anohana.unlocked_keywords.len()
                ))
            } else if let Some(match_id) = state.henneko.daihinmin_match_id {
                Some(format!("Daihinmin • Match #{match_id}"))
            } else {
                state
                    .henneko
                    .manpu_id
                    .map(|manpu_id| format!("Manpu #{manpu_id}"))
            };
            if *self.runtime.block() != RuntimeBlock::Halted
                && (state.calendar_date.is_some()
                    || sos_hud_label.is_some()
                    || !inv_views.is_empty()
                    || self.inventory_open
                    || (state.map_overlay_active && !pin_views.is_empty()))
            {
                push_toradora_hud_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &ToradoraHudView {
                        calendar_date: state.calendar_date,
                        location_name: sos_hud_label.as_deref(),
                        inventory: &inv_views,
                        inventory_open: self.inventory_open,
                        map_overlay_active: state.map_overlay_active
                            && state
                                .map_select
                                .as_ref()
                                .is_none_or(|m| m.toradora_hub.is_none()),
                        map_pins: &pin_views,
                        map_event_labels: &map_labels,
                    },
                    vp_scale,
                    &ui_style,
                );
            }

            if let Some(ref banner) = state.banner_text {
                let banner_alpha = state.banner_remaining_secs.clamp(0.0, 1.0);
                if self.show_touch_hud {
                    let top_inset_virtual =
                        (self.touch_hud_top_inset_px.max(0.0) / vp_scale.max(0.5)).clamp(0.0, 28.0);
                    push_banner_ui_at_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        banner,
                        banner_alpha,
                        Some(8.0),
                        25.0 + top_inset_virtual,
                        vp_scale,
                        &ui_style,
                    );
                } else {
                    push_banner_ui_at_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        banner,
                        banner_alpha,
                        None,
                        5.0,
                        vp_scale,
                        &ui_style,
                    );
                }
            } else if let (Some(ref key), Some(ref img)) =
                (&state.banner_texture_key, &state.banner_texture)
            {
                let banner_alpha = state.banner_remaining_secs.clamp(0.0, 1.0);
                if banner_alpha > 0.001 && img.width > 0 && img.height > 0 {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                    let iw = img.width as f32;
                    let ih = img.height as f32;
                    let rect = if ih > iw {
                        // Vertical side-margin graphic banner (e.g. `sg_titlename*.gim`).
                        let scale = (144.0 / ih).min(1.0);
                        let w = iw * scale;
                        let h = ih * scale;
                        [VIRTUAL_WIDTH - w - 8.0, 34.0, w, h]
                    } else {
                        let scale = (240.0 / iw).min(48.0 / ih).min(1.0);
                        let w = iw * scale;
                        let h = ih * scale;
                        [(VIRTUAL_WIDTH - w) * 0.5, 30.0, w, h]
                    };
                    ui_quads.push(QuadCommand::textured_hud(
                        key.clone(),
                        rect,
                        [1.0, 1.0, 1.0, banner_alpha],
                    ));
                }
            }

            // Gen 2.0c (*Haganai Portable*) keyword unlock toast (`OP 1004`).
            if let Some(ref toast) = state.keyword_toast {
                let toast_alpha = toast.remaining_secs.clamp(0.0, 1.0);
                let msg = format!("キーワード取得: {}", toast.display_name);
                push_banner_ui_at_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &msg,
                    toast_alpha,
                    None,
                    5.0,
                    vp_scale,
                    &ui_style,
                );
            }

            // Gen 2.0c (*Haganai Portable*) Neighbor's Club `AAA` floating speech bubbles (`OP 1012`).
            if !state.haganai.aaa_bubbles.is_empty() {
                for bubble in &state.haganai.aaa_bubbles {
                    let alpha = if bubble.fade_ms > 0 && bubble.remaining_ms < bubble.fade_ms as f32
                    {
                        (bubble.remaining_ms / bubble.fade_ms as f32).clamp(0.0, 1.0)
                    } else {
                        1.0
                    };
                    let bx = (bubble.pos_x as f32).clamp(24.0, 320.0);
                    let by = (bubble.pos_y as f32).clamp(18.0, 185.0);
                    let label = match bubble.speaker_name.as_deref() {
                        Some(sp) => format!("{sp}: {}", bubble.text),
                        None => bubble.text.clone(),
                    };
                    let bw = (label.chars().count().clamp(6, 26) as f32 * 8.5 + 14.0).min(240.0);
                    let bh = 22.0f32;
                    ui_quads.push(QuadCommand::solid_hud(
                        [bx, by, bw, bh],
                        [0.08, 0.12, 0.24, 0.86 * alpha],
                    ));
                    ui_quads.push(QuadCommand::solid_hud(
                        [bx, by + bh - 1.5, bw, 1.5],
                        [0.98, 0.62, 0.22, 0.95 * alpha],
                    ));
                    self.glyph_atlas.push_plain_text(
                        ui_quads,
                        &label,
                        bx + 6.0,
                        by + 5.0,
                        9.0,
                        vp_scale,
                        [1.0, 1.0, 1.0, alpha],
                        true,
                    );
                }
            }

            if let Some(ref dlg) = state.dialogue {
                if state.window_open || state.window_alpha > 0.01 {
                    let win_face = if state.window_open && state.window_alpha > 0.01 {
                        match (
                            &state.gen3.window_face_path,
                            &state.gen3.window_face_texture,
                        ) {
                            (Some(path), Some(layers)) => layers.first().map(|img| (path, img)),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    let (face_rect, text_left_inset) = if win_face.is_some() {
                        if let Some(skin) = ui_style.active_legacy_skin() {
                            let layout = skin.dialogue_layout;
                            let rect = if layout.window_face_rect[2] > 4.0
                                && layout.window_face_rect[3] > 4.0
                            {
                                layout.window_face_rect
                            } else {
                                [18.0, 194.0, 80.0, 64.0]
                            };
                            let base_text_x = layout.box_rect[0] + layout.text_padding[0].max(0.0);
                            let inset = (rect[0] + rect[2] + 8.0 - base_text_x).max(8.0);
                            (rect, inset)
                        } else {
                            ([18.0, 194.0, 80.0, 64.0], 96.0)
                        }
                    } else {
                        ([18.0, 194.0, 80.0, 64.0], 0.0)
                    };
                    let mouth = dlg.sample_mouth_open(self.runtime.external_voice_rms());
                    let effective_alpha =
                        (state.window_alpha * self.settings.dialogue_box_opacity).clamp(0.0, 1.0);
                    let text_opts = TextRenderOptions {
                        show_ruby: self.settings.show_ruby,
                        ruby_scale: 0.48,
                        line_height_mult: 1.22,
                        font_scale: self.settings.font_scale,
                        ..TextRenderOptions::default()
                    };
                    push_dialogue_box_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &DialogueBoxView {
                            speaker: dlg.speaker_name.as_deref(),
                            line: &dlg.line,
                            revealed_chars: dlg.revealed_chars,
                            typewriter_complete: dlg.is_typewriter_complete(),
                            is_notice: dlg.is_notice,
                            already_read: dlg.already_read,
                            window_alpha: effective_alpha,
                            auto_mode: self.runtime.auto_mode,
                            skip_read_mode: self.runtime.skip_read_mode,
                            voice_mouth_open: mouth,
                            text_left_inset,
                        },
                        vp_scale,
                        self.elapsed_secs,
                        text_opts,
                        &ui_style,
                    );
                    // Gen 3.0 transparent dialogue-window face inset (`script_window_face.dat`).
                    if let Some((path, img)) = win_face {
                        let key = format!("{path}#winface");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let alpha = state.window_alpha.clamp(0.0, 1.0);
                        ui_quads.push(QuadCommand::textured_hud(
                            key,
                            face_rect,
                            [1.0, 1.0, 1.0, alpha],
                        ));
                    }
                }
            }

            if let Some(ref ch) = state.choice {
                let mut btns: Vec<ChoiceButtonView<'_>> = ch
                    .options
                    .iter()
                    .map(|o| ChoiceButtonView {
                        index: o.index,
                        label: &o.text,
                        visited: o.visited,
                        enabled: o.enabled,
                        selected: ch.selected == o.index,
                    })
                    .collect();
                if let Some(ref cancel) = ch.cancel_option {
                    btns.push(ChoiceButtonView {
                        index: cancel.index,
                        label: &cancel.text,
                        visited: cancel.visited,
                        enabled: cancel.enabled,
                        selected: ch.selected == cancel.index,
                    });
                }
                self.choice_hit_rects = push_choice_menu_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &btns,
                    ch.is_debug_menu,
                    vp_scale,
                    &ui_style,
                );
            }

            if let Some(ref ois) = state.ois_choice {
                let btns: Vec<OisChoiceButtonView> = ois
                    .options
                    .iter()
                    .map(|o| OisChoiceButtonView {
                        index: o.index,
                        icon_id: o.icon_id,
                        visited: o.visited,
                        selected: ois.selected == o.index,
                    })
                    .collect();
                self.choice_hit_rects = push_ois_choice_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &btns,
                    vp_scale,
                    &ui_style,
                );
            }

            // Gen 1.1 Toradora town-map hub / Gen 2.0c `OP 1005` / Gen 2.2 `OP 1003` Map Select overlay.
            if let Some(ref ms) = state.map_select {
                if let Some(ref hub) = ms.toradora_hub {
                    let events: Vec<ToradoraMapEventView<'_>> = ms
                        .places
                        .iter()
                        .enumerate()
                        .map(|(i, p)| ToradoraMapEventView {
                            index: i,
                            zone: &p.map_name,
                            label: &p.place_name,
                            x: p.x,
                            y: p.y,
                            in_current_zone: p.map_name == hub.current_zone,
                            is_jump: p.is_jump,
                            selected: ms.selected == i,
                        })
                        .collect();
                    self.choice_hit_rects = push_toradora_map_select_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &ToradoraMapSelectView {
                            current_zone: &hub.current_zone,
                            trigger_scene_title: hub.trigger_scene_title.as_deref(),
                            trigger_scene_actors: &hub.trigger_scene_actors,
                            events: &events,
                        },
                        vp_scale,
                        &ui_style,
                    );
                } else {
                    let labels: Vec<String> = ms
                        .places
                        .iter()
                        .map(|p| {
                            if p.map_name.is_empty() {
                                p.place_name.clone()
                            } else {
                                format!("{} — {} ({},{})", p.map_name, p.place_name, p.x, p.y)
                            }
                        })
                        .collect();
                    let btns: Vec<ChoiceButtonView<'_>> = labels
                        .iter()
                        .enumerate()
                        .map(|(i, lbl)| ChoiceButtonView {
                            index: i,
                            label: lbl.as_str(),
                            visited: false,
                            enabled: true,
                            selected: ms.selected == i,
                        })
                        .collect();
                    self.choice_hit_rects = push_choice_menu_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &btns,
                        false,
                        vp_scale,
                        &ui_style,
                    );
                }
            }

            // Gen 2.0c (*Haganai Portable*) `OP 1010` Neighbor's Club `AAA` timed choice overlay.
            if let Some(ref aaa) = state.aaa_choice {
                let pct = if aaa.timeout_secs > 0.0 {
                    (aaa.remaining_secs / aaa.timeout_secs).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                ui_quads.push(QuadCommand::solid_hud(
                    [120.0, 22.0, 240.0, 6.0],
                    [0.08, 0.10, 0.18, 0.85],
                ));
                ui_quads.push(QuadCommand::solid_hud(
                    [120.0, 22.0, 240.0 * pct, 6.0],
                    [0.98, 0.45, 0.25, 0.95],
                ));
                let btns: Vec<ChoiceButtonView<'_>> = aaa
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| ChoiceButtonView {
                        index: i,
                        label: opt.text.as_str(),
                        visited: false,
                        enabled: true,
                        selected: aaa.selected == i,
                    })
                    .collect();
                self.choice_hit_rects = push_choice_menu_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &btns,
                    false,
                    vp_scale,
                    &ui_style,
                );
            }

            if let Some(ref mp_menu) = state.mp_topic_menu {
                let topic_views: Vec<MpTopicItemView<'_>> = mp_menu
                    .slots
                    .iter()
                    .enumerate()
                    .map(|(i, s)| MpTopicItemView {
                        index: i,
                        title: &s.title,
                        selected: mp_menu.selected_topic == i,
                    })
                    .collect();
                let (expanded_title, opt_views): (Option<&str>, Vec<MpTopicOptionView<'_>>) =
                    if let Some(tidx) = mp_menu.expanded_topic {
                        if let Some(slot) = mp_menu.slots.get(tidx) {
                            let opts = slot
                                .options
                                .iter()
                                .enumerate()
                                .map(|(oi, o)| MpTopicOptionView {
                                    index: oi,
                                    label: &o.label,
                                    selected: mp_menu.selected_option == oi,
                                })
                                .collect();
                            (Some(slot.title.as_str()), opts)
                        } else {
                            (None, Vec::new())
                        }
                    } else {
                        (None, Vec::new())
                    };
                let has_top_hud = state.calendar_date.is_some()
                    || sos_hud_label.is_some()
                    || !inv_views.is_empty();
                let header_y = if self.show_touch_hud {
                    let top_inset_virtual =
                        (self.touch_hud_top_inset_px.max(0.0) / vp_scale.max(0.5)).clamp(0.0, 28.0);
                    Some(25.0 + top_inset_virtual)
                } else if has_top_hud {
                    Some(26.0)
                } else {
                    Some(14.0)
                };
                let dlg_visible =
                    state.dialogue.is_some() && (state.window_open || state.window_alpha > 0.01);
                let max_bottom_y = if dlg_visible {
                    let dlg_top = ui_style
                        .active_legacy_skin()
                        .map(|s| {
                            if s.dialogue_layout.nameplate_integrated {
                                s.dialogue_layout.box_rect[1]
                            } else {
                                s.dialogue_layout.box_rect[1]
                                    .min(s.dialogue_layout.nameplate_rect[1])
                            }
                        })
                        .unwrap_or(170.0);
                    Some(dlg_top - 4.0)
                } else {
                    None
                };
                self.choice_hit_rects = push_mp_topic_menu_ui_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &MpTopicMenuView {
                        emotion_label: mp_menu.header_label(),
                        topics: &topic_views,
                        expanded_topic_title: expanded_title,
                        options: &opt_views,
                        header_y,
                        max_bottom_y,
                    },
                    vp_scale,
                    &ui_style,
                );
            }

            if let Some(ref doc) = state.document_popup {
                if doc.visible {
                    push_oreimo_document_ui_styled(
                        ui_quads,
                        &mut self.glyph_atlas,
                        &OreimoDocumentView {
                            is_mail_bbs: doc.kind == OreimoDocumentKind::MailBbs,
                            title: doc.title.as_deref(),
                            author: doc.author.as_deref(),
                            date: doc.date.as_deref(),
                            lines: &doc.lines,
                        },
                        vp_scale,
                        self.elapsed_secs,
                        &ui_style,
                    );
                }
            }

            if let Some(ref hit) = state.last_ois_hit {
                let lbl = format!("{} [Zone {}]", hit.mask_name, hit.zone_index);
                push_ois_hit_indicator_ui(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &lbl,
                    state.last_ois_hit_remaining_secs.clamp(0.0, 1.0),
                    vp_scale,
                );
            }

            if let Some(ref tsuk) = state.tsukkomi {
                let progress = if tsuk.timeout_secs > 0.0 {
                    tsuk.remaining_secs / tsuk.timeout_secs
                } else {
                    0.0
                };
                push_tsukkomi_hud_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &TsukkomiHudView {
                        rect: tsuk.rect,
                        progress,
                    },
                    vp_scale,
                    self.elapsed_secs,
                    &ui_style,
                );
            }

            if self.active_video_frame_key.is_none() {
                if let Some(ref movie) = state.movie {
                    if self.movie_loading {
                        push_movie_loading_ui(
                            ui_quads,
                            &mut self.glyph_atlas,
                            &movie.filename,
                            vp_scale,
                        );
                    } else {
                        push_movie_handoff_ui(
                            ui_quads,
                            &mut self.glyph_atlas,
                            &movie.filename,
                            movie.skippable,
                            vp_scale,
                        );
                    }
                }
            }

            if self.runtime.backlog_open {
                let views: Vec<BacklogEntryView<'_>> = state
                    .backlog
                    .iter()
                    .enumerate()
                    .map(|(i, b)| BacklogEntryView {
                        entry_index: i,
                        speaker: b.speaker.as_deref(),
                        line: &b.line,
                        voiced: b.voice_id >= 0 || b.voice_name.is_some(),
                        is_playing: self.backlog_playing_entry == Some(i),
                    })
                    .collect();
                self.backlog_hit_rects = push_backlog_overlay_interactive_styled(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &views,
                    self.runtime.backlog_scroll,
                    vp_scale,
                    self.show_touch_hud,
                    &ui_style,
                );
            }

            if self.show_touch_hud {
                let disc_lbl = format!("D{}", self.runtime.active_disc_index() + 1);
                self.hud_hit_rects = push_mobile_touch_hud_ui_with_inset(
                    ui_quads,
                    &mut self.glyph_atlas,
                    &MobileTouchHudView {
                        auto_mode: self.runtime.auto_mode,
                        skip_read_mode: self.runtime.skip_read_mode,
                        backlog_open: self.runtime.backlog_open,
                        disc_label: Some(&disc_lbl),
                        can_switch_disc: self.runtime.can_switch_disc(),
                    },
                    vp_scale,
                    self.touch_hud_top_inset_px,
                );
            }
        }
    }
}

fn transform_world_rect(rect: [f32; 4], camera: CameraTransform) -> [f32; 4] {
    let p0 = camera.apply_point([rect[0], rect[1]]);
    let p1 = camera.apply_point([rect[0] + rect[2], rect[1] + rect[3]]);
    [p0[0], p0[1], p1[0] - p0[0], p1[1] - p0[1]]
}

fn bounds_from_draw_commands(cmds: &[DrawCommand], camera: CameraTransform) -> Option<[f32; 4]> {
    let mut min_x = f32::INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    let mut include_pt = |pt: [f32; 2], apply_camera: bool| {
        let p = if apply_camera {
            camera.apply_point(pt)
        } else {
            pt
        };
        if p[0].is_finite() && p[1].is_finite() {
            min_x = min_x.min(p[0]);
            min_y = min_y.min(p[1]);
            max_x = max_x.max(p[0]);
            max_y = max_y.max(p[1]);
        }
    };
    fn visit(cmd: &DrawCommand, include_pt: &mut impl FnMut([f32; 2], bool)) {
        match cmd {
            DrawCommand::Quad(q) => {
                let [x, y, w, h] = q.rect;
                include_pt([x, y], q.apply_camera);
                include_pt([x + w, y + h], q.apply_camera);
            }
            DrawCommand::Mesh(m) => {
                for &p in &m.positions {
                    include_pt(p, m.apply_camera);
                }
            }
            DrawCommand::Mesh3d(m) => {
                for &p in &m.positions {
                    include_pt(p, m.apply_camera);
                }
            }
            DrawCommand::AlphaGroup { commands, .. } => {
                for c in commands {
                    visit(c, include_pt);
                }
            }
        }
    }
    for cmd in cmds {
        visit(cmd, &mut include_pt);
    }
    if min_x.is_finite() && min_y.is_finite() && max_x >= min_x && max_y >= min_y {
        Some([min_x, min_y, max_x - min_x, max_y - min_y])
    } else {
        None
    }
}

pub(super) fn format_generation_label(gen: ogw_vfs::EngineGeneration) -> &'static str {
    use ogw_vfs::EngineGeneration as G;
    match gen {
        G::Gen1_0 => "PSP · Gen 1.0",
        G::Gen1_1 => "PSP · Gen 1.1",
        G::Gen1_1b => "PSP · Gen 1.1b",
        G::Gen2_0 => "PSP · Gen 2.0",
        G::Gen2_0b => "PSP · Gen 2.0b",
        G::Gen2_0c => "PSP · Gen 2.0c",
        G::Gen2_1 => "PSP · Gen 2.1",
        G::Gen2_2 => "PSP · Gen 2.2",
        G::CpkAno => "PSP · CPK-ANO",
        G::CpkSsb => "PSP · CPK-SSB",
        G::Gen3_0 => "PS3 · Gen 3.0",
        G::Unknown => "Unknown",
    }
}

/// Computes current UTC/wall-clock `("HH:MM:SS", "YYYY-MM-DD")` cleanly with zero external crates.
pub(super) fn current_wall_clock_strings() -> (String, String) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;
    let s = rem % 60;

    // Civil date from Unix days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    (
        format!("{h:02}:{m:02}:{s:02}"),
        format!("{yr:04}-{mo:02}-{d:02}"),
    )
}
