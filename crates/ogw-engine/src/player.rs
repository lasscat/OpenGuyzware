use std::path::PathBuf;

use ogw_audio::DecodedAudio;
use ogw_gfx::{
    push_backlog_overlay_ui, push_banner_ui, push_choice_menu_ui, push_dialogue_box_ui,
    push_mobile_touch_hud_ui, push_movie_handoff_ui, push_mp_topic_menu_ui, push_ois_choice_ui,
    push_ois_hit_indicator_ui, push_oreimo_document_ui, push_toradora_hud_ui, push_tsukkomi_hud,
    BacklogLineView, BlendMode, CameraTransform, ChoiceButtonView, DialogueBoxView, DrawCommand,
    GlyphAtlas, InventoryItemView, JapaneseFont, MeshCommand, MobileTouchHudView, MpTopicItemView,
    MpTopicMenuView, MpTopicOptionView, OisChoiceButtonView, OreimoDocumentView, QuadCommand,
    SceneCompositor, ToradoraHudView, TouchHudButton, TouchHudHitRect, TownMapPinView,
    TsukkomiHudView, UiHitRect, ViewportRect, VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_live2d::BlendMode as Live2dBlendMode;
use ogw_script::LayerSlot;
use ogw_vfs::MultiDiscMount;

use crate::fingerprint::Result;
use crate::save::{OreimoDocumentKind, SaveManager, SystemSave};
use crate::scene::{AudioCue, RuntimeBlock, SceneRuntime};

/// Platform-agnostic multi-channel VN audio output backend implemented by
/// `ogw-desktop` (`rodio`) and `ogw-android` (NDK AAudio / software mixer).
pub trait AudioOutputBackend {
    fn play_bgm(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
    ) -> std::result::Result<(), String>;
    fn stop_bgm(&mut self, channel: u8);
    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> std::result::Result<(), String>;
    fn stop_all_se(&mut self);
    fn play_voice(&mut self, decoded: DecodedAudio) -> std::result::Result<(), String>;
    fn stop_voice(&mut self);
    fn stop_vn_all(&mut self);
    fn current_voice_rms(&self) -> f32;
    fn is_voice_playing(&self) -> bool;
}

/// Null audio backend useful for headless tests and platforms without audio output.
#[derive(Debug, Default)]
pub struct NullAudioBackend {
    pub bgm_started: usize,
    pub se_started: usize,
    pub voice_started: usize,
    pub stopped_all: usize,
}

impl AudioOutputBackend for NullAudioBackend {
    fn play_bgm(
        &mut self,
        _channel: u8,
        _decoded: DecodedAudio,
        _volume: f32,
    ) -> std::result::Result<(), String> {
        self.bgm_started += 1;
        Ok(())
    }

    fn stop_bgm(&mut self, _channel: u8) {}

    fn play_se(&mut self, _decoded: DecodedAudio, _volume: f32) -> std::result::Result<(), String> {
        self.se_started += 1;
        Ok(())
    }

    fn stop_all_se(&mut self) {}

    fn play_voice(&mut self, _decoded: DecodedAudio) -> std::result::Result<(), String> {
        self.voice_started += 1;
        Ok(())
    }

    fn stop_voice(&mut self) {}

    fn stop_vn_all(&mut self) {
        self.stopped_all += 1;
    }

    fn current_voice_rms(&self) -> f32 {
        0.0
    }

    fn is_voice_playing(&self) -> bool {
        false
    }
}

/// Platform-independent player action shared across keyboard, gamepad, and mobile touch gestures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlayerAction {
    Advance,
    CancelOrHideUi,
    NavigateUp,
    NavigateDown,
    NavigateLeft,
    NavigateRight,
    ChooseIndex(usize),
    ToggleAuto,
    ToggleSkipRead,
    ToggleBacklog,
    ScrollBacklog(isize),
    ToggleUiHidden,
    ToggleInventory,
    QuickSave,
    QuickLoad,
    SwitchDisc,
    ToggleSaveModal,
}

/// Dispatches all queued `AudioCue`s from `SceneRuntime` into any [`AudioOutputBackend`].
pub fn dispatch_audio_cues(runtime: &mut SceneRuntime, audio: &mut impl AudioOutputBackend) {
    for cue in runtime.drain_audio_cues() {
        match cue {
            AudioCue::PlayBgm {
                channel,
                track_id,
                volume,
            } => {
                if let Ok(Some(track)) = runtime.host().decode_bgm(channel, track_id) {
                    if let Some(slot) = runtime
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
                if let Ok(Some(track)) = runtime.host_mut().decode_se(se_id) {
                    runtime.host_mut().state.last_se_label = Some(track.track_label);
                    let _ = audio.play_se(track.decoded, volume);
                }
            }
            AudioCue::StopSe { .. } => {
                audio.stop_all_se();
            }
            AudioCue::PlayVoice { voice_id, .. } => {
                if let Ok(Some(track)) = runtime.host().decode_voice(voice_id) {
                    let _ = audio.play_voice(track.decoded);
                }
            }
            AudioCue::StopVoice => {
                audio.stop_voice();
            }
        }
    }
}

/// Reusable Visual Novel player core shared identically by `ogw-desktop` and `ogw-android`:
/// combines `SceneRuntime`, `SaveManager` + shared `SystemSave`, HiDPI `GlyphAtlas`,
/// `wgpu` `SceneCompositor` command builder, virtual `480×272` touch/pointer hit-testing,
/// and multi-channel audio cue dispatching with zero platform duplication.
pub struct VnPlayerCore {
    pub runtime: SceneRuntime,
    pub save_manager: SaveManager,
    pub system_save: SystemSave,
    pub glyph_atlas: GlyphAtlas,
    pub elapsed_secs: f32,
    pub choice_hit_rects: Vec<UiHitRect>,
    pub hud_hit_rects: Vec<TouchHudHitRect>,
    pub last_viewport: ViewportRect,
    pub toast_message: Option<(String, f32)>,
    pub show_touch_hud: bool,
    pub inventory_open: bool,
    /// Optional GPU texture key rendered full-bleed inside `480×272` when an external
    /// PMF video bridge is actively presenting decoded cutscene frames.
    pub active_video_frame_key: Option<String>,
    compositor_cache_dirty: bool,
}

impl VnPlayerCore {
    /// Opens a shared VN player core over a [`MultiDiscMount`] (1 or more discs),
    /// loading and applying the shared cross-disc `system.json` automatically.
    pub fn open(
        mount: MultiDiscMount,
        start_script: Option<&str>,
        save_dir: Option<&PathBuf>,
        show_touch_hud: bool,
    ) -> Result<Self> {
        let series_id = mount.logical_series_id().to_string();
        let mut runtime = SceneRuntime::open_multi_disc(mount, start_script)?;
        let save_manager = match save_dir {
            Some(dir) => SaveManager::new(dir),
            None => SaveManager::default_for_series(&series_id),
        };
        let system_save = save_manager
            .load_or_init_system_save(&series_id)
            .unwrap_or_else(|_| SystemSave::new(&series_id));
        runtime.apply_system_save(&system_save);

        let font = JapaneseFont::discover_system();
        let glyph_atlas = GlyphAtlas::new(font);

        Ok(Self {
            runtime,
            save_manager,
            system_save,
            glyph_atlas,
            elapsed_secs: 0.0,
            choice_hit_rects: Vec::new(),
            hud_hit_rects: Vec::new(),
            last_viewport: ViewportRect::fit_aspect(1280, 720),
            toast_message: None,
            show_touch_hud,
            inventory_open: false,
            active_video_frame_key: None,
            compositor_cache_dirty: false,
        })
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast_message = Some((msg.into(), 2.5));
    }

    /// Advances the scene simulation by `dt_seconds`, feeds live audio lip-sync RMS,
    /// and dispatches newly emitted `AudioCue`s to `audio`.
    pub fn tick(
        &mut self,
        dt_seconds: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> std::result::Result<(), String> {
        let dt = dt_seconds.clamp(0.0, 0.1);
        self.elapsed_secs += dt;

        if let Some((_, ref mut rem)) = self.toast_message {
            *rem -= dt;
            if *rem <= 0.0 {
                self.toast_message = None;
            }
        }

        self.runtime
            .set_external_voice_rms(audio.current_voice_rms());
        self.runtime
            .set_voice_playback_active(audio.is_voice_playing());

        self.runtime.update(dt).map_err(|e| e.to_string())?;
        self.dispatch_audio(audio);
        Ok(())
    }

    pub fn dispatch_audio(&mut self, audio: &mut impl AudioOutputBackend) {
        dispatch_audio_cues(&mut self.runtime, audio);
    }

    /// Persists the shared cross-disc `system.json` (global flags, `zz2` choices, `zz3` read text, CGs, endings).
    pub fn persist_system_save(&mut self) {
        self.system_save = self.runtime.export_system_save(Some(&self.system_save));
        let _ = self.save_manager.save_system_save(&self.system_save);
    }

    pub fn quick_save(&mut self) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        match self.save_manager.quick_save(&snap) {
            Ok(_) => self.notify("Quick Saved"),
            Err(err) => self.notify(format!("Quick Save failed: {err}")),
        }
    }

    pub fn quick_load(&mut self, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.quick_load() {
            Ok(snap) => self.restore_loaded_snapshot(snap, "Quick Loaded", audio),
            Err(err) => self.notify(format!("No Quick Save found: {err}")),
        }
    }

    pub fn save_slot(&mut self, slot: usize) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        match self.save_manager.save_slot(slot, &snap) {
            Ok(_) => self.notify(format!("Saved to Slot {}", slot + 1)),
            Err(err) => self.notify(format!("Save Slot {} failed: {err}", slot + 1)),
        }
    }

    pub fn load_slot(&mut self, slot: usize, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.load_slot(slot) {
            Ok(snap) => {
                self.restore_loaded_snapshot(snap, &format!("Loaded Slot {}", slot + 1), audio)
            }
            Err(err) => self.notify(format!("Slot {} empty: {err}", slot + 1)),
        }
    }

    fn restore_loaded_snapshot(
        &mut self,
        snap: crate::save::SaveSnapshot,
        ok_msg: &str,
        audio: &mut impl AudioOutputBackend,
    ) {
        audio.stop_vn_all();
        // If this save belongs to another mounted disc in our multi-disc set, auto-swap to it first!
        if ogw_vfs::normalize_disc_id(&snap.disc_id)
            != ogw_vfs::normalize_disc_id(self.runtime.host().disc_id())
        {
            if let Some(target_idx) = self.runtime.disc_slots().iter().position(|s| {
                ogw_vfs::normalize_disc_id(&s.disc_id) == ogw_vfs::normalize_disc_id(&snap.disc_id)
            }) {
                let mut sys = self.system_save.clone();
                if self.runtime.switch_disc(target_idx, None, &mut sys).is_ok() {
                    self.system_save = sys;
                    self.compositor_cache_dirty = true;
                }
            }
        }
        match self.runtime.restore_snapshot(snap) {
            Ok(()) => {
                self.runtime.apply_system_save(&self.system_save);
                self.dispatch_audio(audio);
                self.notify(ok_msg);
            }
            Err(err) => self.notify(format!("Restore failed: {err}")),
        }
    }

    /// Hot-swaps seamlessly to the next mounted disc (`Disc 1` ↔ `Disc 2`), saving & re-applying `system.json`.
    pub fn switch_next_disc(&mut self, audio: &mut impl AudioOutputBackend) {
        if !self.runtime.can_switch_disc() {
            self.notify("Single disc mounted (add Disc 2 to switch)");
            return;
        }
        audio.stop_vn_all();
        self.active_video_frame_key = None;
        let mut sys = self.system_save.clone();
        match self.runtime.switch_next_disc(None, &mut sys) {
            Ok(disc_id) => {
                self.system_save = sys;
                let _ = self.save_manager.save_system_save(&self.system_save);
                self.compositor_cache_dirty = true;
                let disc_num = self.runtime.active_disc_index() + 1;
                self.notify(format!("Switched to Disc {disc_num} ({disc_id})"));
            }
            Err(err) => self.notify(format!("Disc switch failed: {err}")),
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

    /// Unified high-level player action handler (keyboard, gamepad, and Android touch gestures).
    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut impl AudioOutputBackend) {
        match action {
            PlayerAction::Advance => {
                if self.inventory_open {
                    self.inventory_open = false;
                    return;
                }
                let _ = self.runtime.advance();
                self.dispatch_audio(audio);
            }
            PlayerAction::CancelOrHideUi => {
                if self.inventory_open {
                    self.inventory_open = false;
                } else if self.runtime.backlog_open {
                    self.runtime.backlog_open = false;
                } else if self.runtime.collapse_mp_topic() {
                    // Returned from Toradora OP 803 intensity submenu to topic list
                } else {
                    self.runtime.toggle_ui_hidden();
                }
            }
            PlayerAction::NavigateUp | PlayerAction::NavigateLeft => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(1);
                } else {
                    self.runtime.move_choice_selection(-1);
                }
            }
            PlayerAction::NavigateDown | PlayerAction::NavigateRight => {
                if self.runtime.backlog_open {
                    self.scroll_backlog(-1);
                } else {
                    self.runtime.move_choice_selection(1);
                }
            }
            PlayerAction::ChooseIndex(idx) => {
                if self.runtime.choose(idx).is_ok() {
                    self.dispatch_audio(audio);
                }
            }
            PlayerAction::ToggleAuto => {
                self.runtime.toggle_auto();
                self.notify(if self.runtime.auto_mode {
                    "Auto Mode: ON"
                } else {
                    "Auto Mode: OFF"
                });
            }
            PlayerAction::ToggleSkipRead => {
                self.runtime.toggle_skip_read();
                self.notify(if self.runtime.skip_read_mode {
                    "Skip-Read Mode: ON"
                } else {
                    "Skip-Read Mode: OFF"
                });
            }
            PlayerAction::ToggleBacklog => {
                self.runtime.toggle_backlog();
            }
            PlayerAction::ScrollBacklog(delta) => {
                self.scroll_backlog(delta);
            }
            PlayerAction::ToggleUiHidden => {
                self.runtime.toggle_ui_hidden();
            }
            PlayerAction::ToggleInventory => {
                self.inventory_open = !self.inventory_open;
            }
            PlayerAction::QuickSave => {
                self.quick_save();
            }
            PlayerAction::QuickLoad => {
                self.quick_load(audio);
            }
            PlayerAction::SwitchDisc => {
                self.switch_next_disc(audio);
            }
            PlayerAction::ToggleSaveModal => {
                // Handled by host shell (egui modal on desktop; quick-save on touch-only shells)
                self.quick_save();
            }
        }
    }

    /// Handles pointer hover movement in physical surface pixels (updates choice/topic highlight).
    pub fn handle_pointer_moved(&mut self, px: f32, py: f32) {
        if self.runtime.backlog_open || self.runtime.ui_hidden || self.inventory_open {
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
            } else if let Some(ref mut mp) = self.runtime.host_mut().state.mp_topic_menu {
                if mp.expanded_topic.is_some() {
                    mp.selected_option = hit.index;
                } else {
                    mp.selected_topic = hit.index;
                }
            }
        }
    }

    /// Handles a primary pointer click or touch tap in physical surface pixels.
    ///
    /// Hit-tests in virtual `480×272` space:
    /// 1. Slim mobile Touch HUD bar buttons (when `show_touch_hud` is enabled and UI is visible).
    /// 2. Choice / O.I.S. Choice / Toradora `OP 803` MotionPortrait Topic Menu cards.
    /// 3. Oreimo Tsukkomi timed hit rectangle (`OP 1400`).
    /// 4. Oreimo Live2D `hit*.txt` interaction mask during O.I.S. (`OP 130x`) scenes.
    /// 5. Dialogue / Document Popup / Movie Advance.
    pub fn handle_pointer_tap(
        &mut self,
        px: f32,
        py: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> Option<TouchHudButton> {
        let Some((vx, vy)) = self.last_viewport.physical_to_virtual(px, py) else {
            // Allow tapping outside letterbox bars to unhide UI cleanly on mobile.
            if self.runtime.ui_hidden {
                self.runtime.ui_hidden = false;
            }
            return None;
        };

        if self.runtime.ui_hidden {
            self.runtime.ui_hidden = false;
            return None;
        }

        // 1. Mobile Touch HUD bar buttons
        if self.show_touch_hud {
            if let Some(hud_hit) = self.hud_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                let btn = hud_hit.button;
                match btn {
                    TouchHudButton::Auto => self.handle_action(PlayerAction::ToggleAuto, audio),
                    TouchHudButton::SkipRead => {
                        self.handle_action(PlayerAction::ToggleSkipRead, audio)
                    }
                    TouchHudButton::Backlog => {
                        self.handle_action(PlayerAction::ToggleBacklog, audio)
                    }
                    TouchHudButton::QuickSave => self.handle_action(PlayerAction::QuickSave, audio),
                    TouchHudButton::QuickLoad => self.handle_action(PlayerAction::QuickLoad, audio),
                    TouchHudButton::HideUi => {
                        self.handle_action(PlayerAction::ToggleUiHidden, audio)
                    }
                    TouchHudButton::SwitchDisc => {
                        self.handle_action(PlayerAction::SwitchDisc, audio)
                    }
                }
                return Some(btn);
            }
        }

        if self.inventory_open {
            self.inventory_open = false;
            return None;
        }
        if self.runtime.backlog_open {
            self.runtime.backlog_open = false;
            return None;
        }

        match *self.runtime.block() {
            RuntimeBlock::Choice | RuntimeBlock::OisChoice | RuntimeBlock::MpTopicMenu => {
                if let Some(hit) = self.choice_hit_rects.iter().find(|r| r.contains(vx, vy)) {
                    let idx = hit.index;
                    let _ = self.runtime.choose(idx);
                    self.dispatch_audio(audio);
                    return None;
                }
                if *self.runtime.block() == RuntimeBlock::OisChoice {
                    // Clicking directly on the Live2D portrait during O.I.S. tests `hit*.txt` masks
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                    }
                }
            }
            RuntimeBlock::Tsukkomi => {
                let _ = self.runtime.click_tsukkomi_virtual(vx, vy);
                self.dispatch_audio(audio);
            }
            _ => {
                // During active Oreimo O.I.S. scenes, tapping the Live2D portrait tests `hit*.txt`
                // masks (tapping the dialogue box area vy >= 184 still advances dialogue immediately).
                if self.runtime.state().ois_active
                    && !self.runtime.state().live2d_portraits.is_empty()
                    && vy < 184.0
                {
                    if let Some(l2d_hit) = self.runtime.hit_test_live2d_virtual(vx, vy) {
                        self.notify(format!(
                            "O.I.S. Hit: {} (Zone {})",
                            l2d_hit.mask_name, l2d_hit.zone_index
                        ));
                        return None;
                    }
                }
                let _ = self.runtime.advance();
                self.dispatch_audio(audio);
            }
        }
        None
    }

    /// Builds all world, Live2D, MotionPortrait/3D rig, video, and HiDPI UI draw commands,
    /// uploads textures and dirty glyphs, and renders the full frame via `SceneCompositor`.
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
        if self.compositor_cache_dirty {
            compositor.clear_texture_cache();
            self.compositor_cache_dirty = false;
        }

        let usable_h = ((surface_h as f32) - top_inset_px).max(1.0) as u32;
        let mut vp = ViewportRect::fit_aspect(surface_w, usable_h);
        vp.surface_height = surface_h.max(1) as f32;
        vp.offset_y += top_inset_px;
        self.last_viewport = vp;

        let mut commands: Vec<DrawCommand> = Vec::with_capacity(512);
        let mut ui_quads: Vec<QuadCommand> = Vec::with_capacity(256);

        // 0. Live PMF video frame (when external video decoder bridge is active)
        if let Some(ref video_key) = self.active_video_frame_key {
            commands.push(DrawCommand::Quad(QuadCommand::textured_hud(
                video_key.clone(),
                [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
                [1.0, 1.0, 1.0, 1.0],
            )));
        } else {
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
                        compositor
                            .ensure_texture(device, queue, key, img.width, img.height, &img.rgba);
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
                if let (Some(ref path), Some(ref layers)) = (&portrait.asset_path, &portrait.layers)
                {
                    for layer_idx in portrait.active_layer_indices() {
                        if let Some(img) = layers.get(layer_idx) {
                            let key = format!("{path}#{layer_idx}");
                            compositor.ensure_texture(
                                device, queue, &key, img.width, img.height, &img.rgba,
                            );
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
            for (_, layer) in state
                .layers
                .iter()
                .filter(|(s, _)| fg_slots.contains(s) || matches!(s, LayerSlot::Auxiliary(_)))
            {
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
        }

        // 6. HiDPI VN UI overlays (skipped when `ui_hidden == true`)
        let state = self.runtime.state();
        self.choice_hit_rects.clear();
        self.hud_hit_rects.clear();

        if !self.runtime.ui_hidden {
            // Toradora HUD (calendar date, placename.txt.gz location, inventory, town map pins)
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
            if state.calendar_date.is_some()
                || state.location_name.is_some()
                || !inv_views.is_empty()
                || self.inventory_open
                || (state.map_overlay_active && !pin_views.is_empty())
            {
                push_toradora_hud_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &ToradoraHudView {
                        calendar_date: state.calendar_date,
                        location_name: state.location_name.as_deref(),
                        inventory: &inv_views,
                        inventory_open: self.inventory_open,
                        map_overlay_active: state.map_overlay_active,
                        map_pins: &pin_views,
                        map_event_labels: &map_labels,
                    },
                    vp.scale,
                );
            }

            if let Some(ref banner) = state.banner_text {
                let banner_alpha = state.banner_remaining_secs.clamp(0.0, 1.0);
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

            // Toradora `OP 803` MotionPortrait topic & intensity menu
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
                self.choice_hit_rects = push_mp_topic_menu_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &MpTopicMenuView {
                        emotion_label: mp_menu.emotion_level.label(),
                        topics: &topic_views,
                        expanded_topic_title: expanded_title,
                        options: &opt_views,
                    },
                    vp.scale,
                );
            }

            // Oreimo `OP 1600` (Clue/Chat) & `OP 1700` (Mail/BBS) document popup
            if let Some(ref doc) = state.document_popup {
                if doc.visible {
                    push_oreimo_document_ui(
                        &mut ui_quads,
                        &mut self.glyph_atlas,
                        &OreimoDocumentView {
                            is_mail_bbs: doc.kind == OreimoDocumentKind::MailBbs,
                            title: doc.title.as_deref(),
                            author: doc.author.as_deref(),
                            date: doc.date.as_deref(),
                            lines: &doc.lines,
                        },
                        vp.scale,
                        self.elapsed_secs,
                    );
                }
            }

            if let Some(ref hit) = state.last_ois_hit {
                let lbl = format!("{} [Zone {}]", hit.mask_name, hit.zone_index);
                push_ois_hit_indicator_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &lbl,
                    state.last_ois_hit_remaining_secs.clamp(0.0, 1.0),
                    vp.scale,
                );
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

            // Show graceful PMF handoff card when no live PMF video frame is being rendered
            if self.active_video_frame_key.is_none() {
                if let Some(ref movie) = state.movie {
                    push_movie_handoff_ui(
                        &mut ui_quads,
                        &mut self.glyph_atlas,
                        &movie.filename,
                        movie.skippable,
                        vp.scale,
                    );
                }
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

            if self.show_touch_hud {
                let disc_lbl = format!("D{}", self.runtime.active_disc_index() + 1);
                self.hud_hit_rects = push_mobile_touch_hud_ui(
                    &mut ui_quads,
                    &mut self.glyph_atlas,
                    &MobileTouchHudView {
                        auto_mode: self.runtime.auto_mode,
                        skip_read_mode: self.runtime.skip_read_mode,
                        backlog_open: self.runtime.backlog_open,
                        disc_label: Some(&disc_lbl),
                        can_switch_disc: self.runtime.can_switch_disc(),
                    },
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
}
