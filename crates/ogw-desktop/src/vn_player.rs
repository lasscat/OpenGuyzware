use std::path::PathBuf;
use std::time::Instant;

use ogw_engine::{AudioCue, RuntimeBlock, SaveManager, SceneRuntime};
use ogw_gfx::{
    push_backlog_overlay_ui, push_banner_ui, push_choice_menu_ui, push_dialogue_box_ui,
    push_movie_handoff_ui, push_ois_choice_ui, push_tsukkomi_hud, BacklogLineView, BlendMode,
    CameraTransform, ChoiceButtonView, DialogueBoxView, DrawCommand, GlyphAtlas, JapaneseFont,
    MeshCommand, OisChoiceButtonView, QuadCommand, SceneCompositor, TsukkomiHudView, UiHitRect,
    ViewportRect, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_live2d::BlendMode as Live2dBlendMode;
use ogw_script::LayerSlot;
use ogw_vfs::MountedVfs;

use crate::audio_player::AudioPlayer;

/// Playable Visual Novel session bridging `SceneRuntime`, `SaveManager`, `SceneCompositor`,
/// `GlyphAtlas`, and `AudioPlayer` inside `ogw-desktop`.
pub struct VnSession {
    pub runtime: SceneRuntime,
    pub save_manager: SaveManager,
    pub glyph_atlas: GlyphAtlas,
    pub last_tick: Instant,
    pub elapsed_secs: f32,
    pub choice_hit_rects: Vec<UiHitRect>,
    pub last_viewport: ViewportRect,
    pub chapter_picker_open: bool,
    pub chapter_filter: String,
    pub save_modal_open: bool,
    pub toast_message: Option<(String, f32)>,
}

impl VnSession {
    pub fn open(
        umd_path: &PathBuf,
        override_dirs: &[PathBuf],
        verify_crc: bool,
        start_script: Option<&str>,
        save_dir: Option<&PathBuf>,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut vfs = MountedVfs::open(umd_path)?;
        vfs.set_verify_crc(verify_crc);
        for dir in override_dirs {
            vfs.push_override_dir(dir);
        }
        let disc_id = vfs.disc_id().unwrap_or("UNKNOWN").to_string();
        let runtime = SceneRuntime::open(vfs, start_script)?;
        let save_manager = match save_dir {
            Some(dir) => SaveManager::new(dir),
            None => SaveManager::default_for_disc(&disc_id),
        };
        let font = JapaneseFont::discover_system();
        let glyph_atlas = GlyphAtlas::new(font);

        Ok(Self {
            runtime,
            save_manager,
            glyph_atlas,
            last_tick: Instant::now(),
            elapsed_secs: 0.0,
            choice_hit_rects: Vec::new(),
            last_viewport: ViewportRect::fit_aspect(1200, 760),
            chapter_picker_open: false,
            chapter_filter: String::new(),
            save_modal_open: false,
            toast_message: None,
        })
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast_message = Some((msg.into(), 2.5));
    }

    /// Steps the runtime with real frame delta time and routes emitted `AudioCue`s to `rodio`.
    pub fn tick(&mut self, audio: &mut AudioPlayer) -> Result<(), String> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;
        self.elapsed_secs += dt;

        if let Some((_, ref mut rem)) = self.toast_message {
            *rem -= dt;
            if *rem <= 0.0 {
                self.toast_message = None;
            }
        }

        // Feed live voice PCM RMS & playback completion into SceneRuntime for lip-sync + Auto mode
        self.runtime
            .set_external_voice_rms(audio.current_voice_rms());
        self.runtime
            .set_voice_playback_active(audio.is_voice_playing());

        self.runtime.update(dt).map_err(|e| e.to_string())?;
        self.dispatch_audio_cues(audio);
        Ok(())
    }

    pub fn dispatch_audio_cues(&mut self, audio: &mut AudioPlayer) {
        for cue in self.runtime.drain_audio_cues() {
            match cue {
                AudioCue::PlayBgm {
                    channel,
                    track_id,
                    volume,
                } => {
                    if let Ok(Some(track)) = self.runtime.host().decode_bgm(channel, track_id) {
                        if let Some(slot) = self
                            .runtime
                            .host_mut()
                            .state
                            .active_bgm_label
                            .get_mut(usize::from(channel))
                        {
                            *slot = Some(track.track_label);
                        }
                        let _ = audio.play_bgm(channel, track.decoded, volume);
                    }
                }
                AudioCue::StopBgm { channel, .. } => {
                    audio.stop_bgm(channel);
                }
                AudioCue::PlaySe { se_id, volume } => {
                    if let Ok(Some(track)) = self.runtime.host_mut().decode_se(se_id) {
                        self.runtime.host_mut().state.last_se_label = Some(track.track_label);
                        let _ = audio.play_se(track.decoded, volume);
                    }
                }
                AudioCue::StopSe { .. } => {
                    audio.stop_all_se();
                }
                AudioCue::PlayVoice { voice_id, .. } => {
                    if let Ok(Some(track)) = self.runtime.host().decode_voice(voice_id) {
                        let _ = audio.play_voice(track.decoded);
                    }
                }
                AudioCue::StopVoice => {
                    audio.stop_voice();
                }
            }
        }
    }

    pub fn quick_save(&mut self) {
        let snap = self.runtime.save_snapshot();
        match self.save_manager.quick_save(&snap) {
            Ok(_) => self.notify("Quick Saved (F5)"),
            Err(err) => self.notify(format!("Quick Save failed: {err}")),
        }
    }

    pub fn quick_load(&mut self, audio: &mut AudioPlayer) {
        match self.save_manager.quick_load() {
            Ok(snap) => {
                audio.stop_vn_all();
                match self.runtime.restore_snapshot(snap) {
                    Ok(()) => {
                        self.dispatch_audio_cues(audio);
                        self.notify("Quick Loaded (F9)");
                    }
                    Err(err) => self.notify(format!("Quick Load restore failed: {err}")),
                }
            }
            Err(err) => self.notify(format!("No Quick Save found: {err}")),
        }
    }

    pub fn save_slot(&mut self, slot: usize) {
        let snap = self.runtime.save_snapshot();
        match self.save_manager.save_slot(slot, &snap) {
            Ok(_) => self.notify(format!("Saved to Slot {}", slot + 1)),
            Err(err) => self.notify(format!("Save Slot {} failed: {err}", slot + 1)),
        }
    }

    pub fn load_slot(&mut self, slot: usize, audio: &mut AudioPlayer) {
        match self.save_manager.load_slot(slot) {
            Ok(snap) => {
                audio.stop_vn_all();
                match self.runtime.restore_snapshot(snap) {
                    Ok(()) => {
                        self.dispatch_audio_cues(audio);
                        self.notify(format!("Loaded Slot {}", slot + 1));
                    }
                    Err(err) => self.notify(format!("Load Slot {} failed: {err}", slot + 1)),
                }
            }
            Err(err) => self.notify(format!("Slot {} empty: {err}", slot + 1)),
        }
    }

    /// Uploads needed GIM textures, builds the ordered `QuadCommand` list (world layers, portraits,
    /// fades, and HiDPI Japanese UI), and renders via `SceneCompositor`.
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
        let usable_h = ((surface_h as f32) - top_inset_px).max(1.0) as u32;
        let mut vp = ViewportRect::fit_aspect(surface_w, usable_h);
        vp.surface_height = surface_h.max(1) as f32;
        vp.offset_y += top_inset_px;
        self.last_viewport = vp;

        let mut commands: Vec<DrawCommand> = Vec::with_capacity(512);
        let mut ui_quads: Vec<QuadCommand> = Vec::with_capacity(256);

        // 1. Background & Event CG layers (world space, behind portraits)
        {
            let state = self.runtime.state();
            let bg_slots = [
                LayerSlot::Background,
                LayerSlot::BackgroundOverlay,
                LayerSlot::BackgroundSub,
                LayerSlot::EventCg,
                LayerSlot::EventCgDiff,
            ];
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
                                commands.push(DrawCommand::Quad(QuadCommand::textured_world(
                                    key,
                                    [x, y, w, h],
                                    [1.0, 1.0, 1.0, layer.alpha],
                                )));
                            }
                        }
                    }
                }
            }
        }

        // 2a. Live2D 1.x portrait actors (`OP 1500`) — HiDPI indexed triangle meshes in draw order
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
                compositor.ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                tex_keys.push(key);
            }
            let actor_tint = actor.tint;
            for mesh in actor.evaluate_meshes_virtual() {
                let Some(tex_key) = tex_keys.get(mesh.texture_index as usize) else {
                    continue;
                };
                let blend = match mesh.blend_mode {
                    Live2dBlendMode::Alpha => BlendMode::Alpha,
                    Live2dBlendMode::Additive => BlendMode::Additive,
                    Live2dBlendMode::Multiply => BlendMode::Multiply,
                };
                commands.push(DrawCommand::Mesh(MeshCommand::textured_world(
                    tex_key.clone(),
                    mesh.positions,
                    mesh.uvs,
                    mesh.indices,
                    [
                        actor_tint[0],
                        actor_tint[1],
                        actor_tint[2],
                        (actor_tint[3] * mesh.opacity).clamp(0.0, 1.0),
                    ],
                    blend,
                )));
            }
        }

        // 2b. MotionPortrait / 3D Rig actor (`OP 800..823` in Toradora! Portable!)
        if let Some(ref actor) = self.runtime.host().state.motion_portrait {
            if actor.instance.visible && actor.instance.alpha > 0.001 {
                for (key, img) in &actor.textures {
                    compositor.ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
                }
                let mut meshes = actor.evaluate_meshes_virtual();
                meshes.sort_by_key(|m| m.draw_order);
                for mesh in meshes {
                    commands.push(DrawCommand::Mesh(MeshCommand::projected_3d(
                        mesh.texture_key,
                        mesh.positions,
                        mesh.depths,
                        mesh.uvs,
                        mesh.indices,
                        [1.0, 1.0, 1.0, mesh.opacity.clamp(0.0, 1.0)],
                        mesh.depth_test,
                        mesh.depth_write,
                        mesh.cull_backface,
                        true,
                    )));
                }
            }
        }

        let state = self.runtime.state();

        // 2c. Static 2D character portraits (`5xx` fallback sprite bundles)
        let tint = state.portrait_tint;
        for portrait in state.portraits.values() {
            if !portrait.visible || portrait.alpha <= 0.001 {
                continue;
            }
            if let (Some(ref path), Some(ref layers)) = (&portrait.asset_path, &portrait.layers) {
                for layer_idx in portrait.active_layer_indices() {
                    if let Some(img) = layers.get(layer_idx) {
                        let key = format!("{path}#{layer_idx}");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let rect = portrait.dest_rect_virtual(img.width, img.height);
                        commands.push(DrawCommand::Quad(QuadCommand::textured_world(
                            key,
                            rect,
                            [tint[0], tint[1], tint[2], portrait.alpha],
                        )));
                    }
                }
            }
        }

        // 3. Foreground Cut-Ins, Effect Overlays, and Auxiliary layers
        let fg_slots = [
            LayerSlot::CutIn,
            LayerSlot::CutInAlt,
            LayerSlot::EffectOverlay,
        ];
        for (slot, layer) in state
            .layers
            .iter()
            .filter(|(s, _)| fg_slots.contains(s) || matches!(s, LayerSlot::Auxiliary(_)))
        {
            let _ = slot;
            if layer.visible && layer.alpha > 0.001 {
                if let (Some(ref path), Some(ref textures)) = (&layer.asset_path, &layer.textures) {
                    if let Some(img) = textures.first() {
                        let key = format!("{path}#0");
                        compositor
                            .ensure_texture(device, queue, &key, img.width, img.height, &img.rgba);
                        let w = VIRTUAL_WIDTH * layer.scale;
                        let h = VIRTUAL_HEIGHT * layer.scale;
                        let x = (VIRTUAL_WIDTH - w) * 0.5;
                        let y = (VIRTUAL_HEIGHT - h) * 0.5;
                        commands.push(DrawCommand::Quad(QuadCommand::textured_world(
                            key,
                            [x, y, w, h],
                            [1.0, 1.0, 1.0, layer.alpha],
                        )));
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

        // 5. Screen fade / flash color overlay (`OP 202` / `OP 203`)
        if state.screen_overlay.alpha > 0.002 {
            let [r, g, b] = state.screen_overlay.color_rgb;
            commands.push(DrawCommand::Quad(QuadCommand::solid_hud(
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [r, g, b, state.screen_overlay.alpha],
            )));
        }

        // 6. HiDPI VN UI overlays (skipped when `ui_hidden == true`)
        self.choice_hit_rects.clear();
        if !self.runtime.ui_hidden {
            if let Some(ref banner) = state.banner_text {
                let banner_alpha = (state.banner_remaining_secs).clamp(0.0, 1.0);
                push_banner_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    banner,
                    banner_alpha,
                    vp.scale,
                );
            }

            if let Some(ref dlg) = state.dialogue {
                let mouth = dlg.sample_mouth_open(self.runtime.external_voice_rms());
                push_dialogue_box_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &DialogueBoxView {
                        speaker: dlg.speaker_name.as_deref(),
                        line: &dlg.line,
                        revealed_chars: dlg.revealed_chars,
                        typewriter_complete: dlg.is_typewriter_complete(),
                        is_notice: dlg.is_notice,
                        already_read: dlg.already_read,
                        window_alpha: state.window_alpha.max(0.15),
                        auto_mode: self.runtime.auto_mode,
                        skip_read_mode: self.runtime.skip_read_mode,
                        voice_mouth_open: mouth,
                    },
                    vp.scale,
                    self.elapsed_secs,
                );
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
                self.choice_hit_rects = push_choice_menu_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &btns,
                    ch.is_debug_menu,
                    vp.scale,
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
                self.choice_hit_rects =
                    push_ois_choice_ui(&mut ui_quads, &mut self.glyph_atlas, &btns, vp.scale);
            }

            if let Some(ref tsuk) = state.tsukkomi {
                let progress = if tsuk.timeout_secs > 0.0 {
                    tsuk.remaining_secs / tsuk.timeout_secs
                } else {
                    0.0
                };
                push_tsukkomi_hud(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &TsukkomiHudView {
                        rect: tsuk.rect,
                        progress,
                    },
                    vp.scale,
                    self.elapsed_secs,
                );
            }

            if let Some(ref movie) = state.movie {
                push_movie_handoff_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &movie.filename,
                    movie.skippable,
                    vp.scale,
                );
            }

            if self.runtime.backlog_open {
                let views: Vec<BacklogLineView<'_>> = state
                    .backlog
                    .iter()
                    .map(|b| BacklogLineView {
                        speaker: b.speaker.as_deref(),
                        line: &b.line,
                        voiced: b.voice_id >= 0,
                    })
                    .collect();
                push_backlog_overlay_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &views,
                    self.runtime.backlog_scroll,
                    vp.scale,
                );
            }

            if let Some((ref msg, rem)) = self.toast_message {
                push_banner_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    msg,
                    rem.clamp(0.0, 1.0),
                    vp.scale,
                );
            }
        }

        commands.extend(ui_quads.into_iter().map(DrawCommand::Quad));

        // Upload updated HiDPI glyph atlas only when new glyphs were rasterized
        if self.glyph_atlas.is_dirty() {
            let (aw, ah) = self.glyph_atlas.dimensions();
            compositor.update_glyph_atlas(device, queue, aw, ah, self.glyph_atlas.rgba_bytes());
            self.glyph_atlas.clear_dirty();
        }

        let cam_off = state.camera.effective_offset();
        let camera = CameraTransform {
            offset_x: cam_off[0],
            offset_y: cam_off[1],
            zoom: state.camera.zoom,
        };

        compositor.render_commands(
            device,
            queue,
            encoder,
            target_view,
            vp,
            camera,
            &commands,
            wgpu::Color {
                r: 0.03,
                g: 0.035,
                b: 0.05,
                a: 1.0,
            },
        );
    }

    /// Handles a mouse move in physical window pixels (updates choice hover selection).
    pub fn handle_cursor_moved(&mut self, px: f32, py: f32) {
        if self.runtime.backlog_open || self.runtime.ui_hidden {
            return;
        }
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            return;
        };
        if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
            if let Some(ref mut ch) = self.runtime.host_mut().state.choice {
                ch.selected = hit.index;
            } else if let Some(ref mut ois) = self.runtime.host_mut().state.ois_choice {
                ois.selected = hit.index;
            }
        }
    }

    /// Handles a left mouse click in physical window pixels.
    pub fn handle_left_click(&mut self, px: f32, py: f32, audio: &mut AudioPlayer) {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            return;
        };
        if self.runtime.ui_hidden {
            self.runtime.ui_hidden = false;
            return;
        }
        if self.runtime.backlog_open {
            self.runtime.backlog_open = false;
            return;
        }
        match *self.runtime.block() {
            RuntimeBlock::Choice | RuntimeBlock::OisChoice => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.choose(idx);
                    self.dispatch_audio_cues(audio);
                }
            }
            RuntimeBlock::Tsukkomi => {
                let _ = self.runtime.click_tsukkomi_virtual(vx, vy);
                self.dispatch_audio_cues(audio);
            }
            _ => {
                let _ = self.runtime.advance();
                self.dispatch_audio_cues(audio);
            }
        }
    }

    pub fn scroll_backlog(&mut self, delta_lines: isize) {
        if !self.runtime.backlog_open && delta_lines > 0 {
            self.runtime.backlog_open = true;
            self.runtime.backlog_scroll = 0;
            return;
        }
        if self.runtime.backlog_open {
            let max_scroll = self.runtime.state().backlog.len().saturating_sub(5);
            let next = (self.runtime.backlog_scroll as isize + delta_lines)
                .clamp(0, max_scroll as isize) as usize;
            self.runtime.backlog_scroll = next;
        }
    }
}
