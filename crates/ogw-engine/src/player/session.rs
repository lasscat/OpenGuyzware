use ogw_audio::DecodedAudio;

use super::{GalleryTab, PlayerOverlayMode, ToradoraExtraTab, VnPlayerCore, SAVE_SLOT_COUNT};
use crate::profile::PortraitActor;
use crate::save::{SAVE_THUMB_HEIGHT, SAVE_THUMB_WIDTH};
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

    /// Updates independent channel volume multipliers (`0.0..=1.0`) from `settings.json`.
    fn set_channel_volumes(&mut self, _master: f32, _bgm: f32, _se: f32, _voice: f32) {}

    /// Starts BGM with an optional fade-in duration (defaults to immediate [`Self::play_bgm`]).
    fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        _fade_in_ms: u32,
    ) -> std::result::Result<(), String> {
        self.play_bgm(channel, decoded, volume)
    }

    /// Stops BGM with an optional fade-out duration (defaults to immediate [`Self::stop_bgm`]).
    fn stop_bgm_faded(&mut self, channel: u8, _fade_out_ms: u32) {
        self.stop_bgm(channel);
    }

    /// Stops all active sound effects with an optional fade-out (defaults to [`Self::stop_all_se`]).
    fn stop_all_se_faded(&mut self, _fade_out_ms: u32) {
        self.stop_all_se();
    }

    /// Plays a voice clip with a per-clip volume multiplier (defaults to [`Self::play_voice`]).
    fn play_voice_with_volume(
        &mut self,
        decoded: DecodedAudio,
        _volume: f32,
    ) -> std::result::Result<(), String> {
        self.play_voice(decoded)
    }

    /// Advances backend-managed audio fades each frame.
    fn tick_audio(&mut self, _dt_seconds: f32) {}

    /// Toggles loop mode on a BGM channel (used by the Gallery Music & Commentary Player).
    fn set_bgm_looping(&mut self, _channel: u8, _looping: bool) {}
    fn is_bgm_looping(&self, _channel: u8) -> bool {
        true
    }
    fn is_bgm_playing(&self, _channel: u8) -> bool {
        false
    }
    fn is_bgm_paused(&self, _channel: u8) -> bool {
        false
    }
    fn toggle_bgm_pause(&mut self, _channel: u8) {}
    /// Returns `(elapsed_seconds, total_duration_seconds)` for the active BGM channel, if any.
    fn bgm_playback_progress(&self, _channel: u8) -> Option<(f64, f64)> {
        None
    }
}

/// Null audio backend useful for headless tests and platforms without audio output.
#[derive(Debug)]
pub struct NullAudioBackend {
    pub bgm_started: usize,
    pub se_started: usize,
    pub voice_started: usize,
    pub stopped_all: usize,
    pub master_volume: f32,
    pub bgm_volume: f32,
    pub se_volume: f32,
    pub voice_volume: f32,
    pub bgm_looping: [bool; 2],
    pub bgm_playing: [bool; 2],
    pub bgm_paused: [bool; 2],
    pub bgm_duration_secs: [f64; 2],
}

impl Default for NullAudioBackend {
    fn default() -> Self {
        Self {
            bgm_started: 0,
            se_started: 0,
            voice_started: 0,
            stopped_all: 0,
            master_volume: 0.85,
            bgm_volume: 0.80,
            se_volume: 0.90,
            voice_volume: 1.0,
            bgm_looping: [true, true],
            bgm_playing: [false, false],
            bgm_paused: [false, false],
            bgm_duration_secs: [0.0, 0.0],
        }
    }
}

impl AudioOutputBackend for NullAudioBackend {
    fn play_bgm(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        _volume: f32,
    ) -> std::result::Result<(), String> {
        let idx = usize::from(channel.min(1));
        self.bgm_started += 1;
        self.bgm_playing[idx] = true;
        self.bgm_paused[idx] = false;
        self.bgm_duration_secs[idx] = decoded.info.duration_seconds();
        Ok(())
    }

    fn stop_bgm(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] = false;
        self.bgm_paused[idx] = false;
    }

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
        self.bgm_playing = [false, false];
        self.bgm_paused = [false, false];
    }

    fn current_voice_rms(&self) -> f32 {
        0.0
    }

    fn is_voice_playing(&self) -> bool {
        false
    }

    fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        self.master_volume = master;
        self.bgm_volume = bgm;
        self.se_volume = se;
        self.voice_volume = voice;
    }

    fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        self.bgm_looping[usize::from(channel.min(1))] = looping;
    }

    fn is_bgm_looping(&self, channel: u8) -> bool {
        self.bgm_looping[usize::from(channel.min(1))]
    }

    fn is_bgm_playing(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] && !self.bgm_paused[idx]
    }

    fn is_bgm_paused(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_playing[idx] && self.bgm_paused[idx]
    }

    fn toggle_bgm_pause(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if self.bgm_playing[idx] {
            self.bgm_paused[idx] = !self.bgm_paused[idx];
        }
    }

    fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        let idx = usize::from(channel.min(1));
        if self.bgm_playing[idx] {
            Some((0.0, self.bgm_duration_secs[idx]))
        } else {
            None
        }
    }
}

/// Dispatches all queued `AudioCue`s from `SceneRuntime` into any [`AudioOutputBackend`].
pub fn dispatch_audio_cues(runtime: &mut SceneRuntime, audio: &mut impl AudioOutputBackend) {
    use crate::{DiagnosticCategory::Audio, DiagnosticSeverity};
    for cue in runtime.drain_audio_cues() {
        let result = match &cue {
            AudioCue::PlayBgm {
                channel, track_id, ..
            } => runtime.host().decode_bgm(*channel, *track_id),
            AudioCue::PlaySe { se_id, .. } => runtime.host_mut().decode_se(*se_id),
            AudioCue::PlayVoice { voice_id, .. } => runtime.host().decode_voice(*voice_id),
            AudioCue::PlayNamedBgm { path, .. } => runtime.host_mut().decode_named_bgm(path),
            AudioCue::PlayNamedSe { path, .. } => runtime.host_mut().decode_named_se(path),
            AudioCue::PlayNamedVoice { path, .. } => runtime.host_mut().decode_named_voice(path),
            AudioCue::StopBgm { channel, fade_ms } => {
                if let Some(slot) = runtime
                    .host_mut()
                    .state
                    .active_bgm_label
                    .get_mut(usize::from(*channel))
                {
                    *slot = None;
                }
                audio.stop_bgm_faded(*channel, *fade_ms);
                continue;
            }
            AudioCue::StopSe { fade_ms } => {
                audio.stop_all_se_faded(*fade_ms);
                continue;
            }
            AudioCue::StopVoice => {
                runtime.host_mut().state.active_voice_label = None;
                audio.stop_voice();
                continue;
            }
        };
        // Construct labels only on failure. Debug-printing a full voice cue would
        // include its entire lip-sync envelope.
        let label = || match &cue {
            AudioCue::PlayBgm {
                channel, track_id, ..
            } => format!("BGM ch={channel} track={track_id}"),
            AudioCue::PlaySe { se_id, .. } => format!("SE #{se_id}"),
            AudioCue::PlayVoice { voice_id, .. } => format!("Voice bank clip #{voice_id}"),
            AudioCue::PlayNamedBgm { path, .. } => format!("BGM {path}"),
            AudioCue::PlayNamedSe { path, .. } => format!("SE {path}"),
            AudioCue::PlayNamedVoice { path, .. } => format!("Voice {path}"),
            _ => unreachable!(),
        };
        let track = match result {
            Ok(Some(track)) => track,
            Ok(None) => {
                // On `CpkAno` (*Anohana*), silent ellipsis-only lines (e.g. `"「…………」"`)
                // occasionally carry sequential unrecorded voice tags absent from `VOICE.acb`.
                let silent_ano_voice = runtime.host().generation()
                    == ogw_vfs::EngineGeneration::CpkAno
                    && matches!(cue, AudioCue::PlayNamedVoice { .. })
                    && runtime
                        .state()
                        .dialogue
                        .as_ref()
                        .is_some_and(|d| crate::scene::is_silence_only_dialogue(&d.line));
                if silent_ano_voice {
                    continue;
                }
                let bank = if runtime.host().generation() == ogw_vfs::EngineGeneration::CpkAno
                    && !matches!(cue, AudioCue::PlayNamedSe { .. })
                {
                    " in ACB/AWB"
                } else {
                    ""
                };
                runtime.diagnostics_mut().emit(
                    DiagnosticSeverity::Warn,
                    Audio,
                    "missing_asset",
                    format!("{} not found{bank}", label()),
                );
                continue;
            }
            Err(err) => {
                runtime.diagnostics_mut().emit(
                    DiagnosticSeverity::Error,
                    Audio,
                    "audio_decode",
                    format!("{} decode failed: {err}", label()),
                );
                continue;
            }
        };
        let playback = match &cue {
            AudioCue::PlayNamedBgm {
                volume, fade_ms, ..
            }
            | AudioCue::PlayBgm {
                volume, fade_ms, ..
            } => {
                let channel = if let AudioCue::PlayBgm { channel, .. } = cue {
                    channel
                } else {
                    0
                };
                if let Some(slot) = runtime
                    .host_mut()
                    .state
                    .active_bgm_label
                    .get_mut(usize::from(channel))
                {
                    *slot = Some(track.track_label);
                }
                audio.set_bgm_looping(channel, true);
                audio.play_bgm_faded(channel, track.decoded, *volume, *fade_ms)
            }
            AudioCue::PlaySe { volume, .. } | AudioCue::PlayNamedSe { volume, .. } => {
                runtime.host_mut().state.last_se_label = Some(track.track_label);
                audio.play_se(track.decoded, *volume)
            }
            AudioCue::PlayVoice { .. } | AudioCue::PlayNamedVoice { .. } => {
                let result = audio.play_voice_with_volume(track.decoded, 1.0);
                runtime.host_mut().state.active_voice_label =
                    result.is_ok().then_some(track.track_label);
                result
            }
            _ => unreachable!(),
        };
        if let Err(err) = playback {
            runtime.diagnostics_mut().emit(
                DiagnosticSeverity::Error,
                Audio,
                "audio_output",
                format!("{} playback failed: {err}", label()),
            );
        }
    }
}

impl VnPlayerCore {
    pub fn notify(&mut self, msg: impl Into<String>) {
        self.toast_message = Some((msg.into(), 2.5));
    }

    /// Persists `settings.json` and syncs settings to `SceneRuntime` & `AudioOutputBackend`.
    pub fn persist_settings(&mut self) {
        self.settings_save_dirty_secs = None;
        self.settings = self.settings.clone().sanitized();
        self.runtime.apply_settings(&self.settings);
        self.audio_volumes_synced = false;
        if let Err(err) = self.save_manager.save_settings(&self.settings) {
            self.runtime.diagnostics_mut().emit(
                crate::DiagnosticSeverity::Error,
                crate::DiagnosticCategory::Save,
                "save_settings",
                err.to_string(),
            );
        }
    }

    /// Applies settings immediately in memory and schedules a debounced write to `settings.json`
    /// so dragging sliders doesn't hit disk on every pointer event.
    pub(super) fn schedule_settings_save(&mut self) {
        const SETTINGS_SAVE_DEBOUNCE_SECS: f32 = 0.35;
        self.settings = self.settings.clone().sanitized();
        self.runtime.apply_settings(&self.settings);
        self.audio_volumes_synced = false;
        self.settings_save_dirty_secs = Some(SETTINGS_SAVE_DEBOUNCE_SECS);
    }

    /// Immediately writes any pending debounced `settings.json` changes to disk.
    pub fn flush_pending_settings_save(&mut self) {
        if self.settings_save_dirty_secs.take().is_some() {
            self.persist_settings();
        }
    }

    /// Returns `true` when the active screen has time-varying visuals or pending timers
    /// that require continued ticking and redrawing without user input.
    ///
    /// Conservative by design: returns `true` for active fades, transitions, typewriter reveals,
    /// auto/skip modes, live 2D/3D/Live2D/MotionPortrait rigs, Clock Mode, Free Photo animation,
    /// active toasts, pending settings writes, and movies. Returns `false` on clearly static
    /// screens (Title Menu, Save/Load, Flowchart, Settings, Backlog, CG/Music/Movies/Voice/SNS
    /// tabs, Gen3Hub, and settled static 2D dialogue lines).
    pub fn needs_continuous_redraw(&self) -> bool {
        if self.toast_message.is_some()
            || self.settings_save_dirty_secs.is_some()
            || self.free_photo_snap_requested
            || self.compositor_cache_dirty
            || self.ui_skin_cache_dirty
            || self.transition_snapshot_dirty
        {
            return true;
        }
        match self.overlay_mode {
            PlayerOverlayMode::TitleMenu
            | PlayerOverlayMode::SaveSlot
            | PlayerOverlayMode::LoadSlot
            | PlayerOverlayMode::Flowchart
            | PlayerOverlayMode::Settings
            | PlayerOverlayMode::Gen3Hub => false,
            PlayerOverlayMode::Gallery => match self.gallery_ui.tab {
                GalleryTab::Cg | GalleryTab::Music | GalleryTab::Movies | GalleryTab::Sns => false,
                GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                    ToradoraExtraTab::CardAlbum => {
                        self.gallery_ui.card_auto_spin || self.gallery_ui.card_rig_preview.is_some()
                    }
                    ToradoraExtraTab::MpClock => true,
                    ToradoraExtraTab::VoiceGallery => false,
                },
                GalleryTab::FreePhoto => {
                    self.gallery_ui.free_photo.auto_turntable
                        || self.gallery_ui.free_photo.actor.as_ref().is_some_and(|a| {
                            a.visible
                                && a.motion_bundle.is_some()
                                && (a.active_body_clip.is_some()
                                    || a.active_hair_clip.is_some()
                                    || a.face_clip_name.is_some())
                        })
                }
            },
            PlayerOverlayMode::InGame => {
                let block = self.runtime.block();
                if self.active_video_frame_key.is_some()
                    || self.movie_loading
                    || *block == RuntimeBlock::Movie
                    || self.runtime.auto_mode
                    || self.runtime.skip_read_mode
                    || self.backlog_playing_entry.is_some()
                {
                    return true;
                }
                if matches!(
                    *block,
                    RuntimeBlock::Ready
                        | RuntimeBlock::Wait { .. }
                        | RuntimeBlock::Tsukkomi
                        | RuntimeBlock::AaaChoice
                ) {
                    return true;
                }
                let state = self.runtime.state();
                if *block == RuntimeBlock::Halted
                    && (state.screen_overlay.is_fading() || state.banner_remaining_secs > 0.0)
                {
                    return true;
                }
                if state
                    .toradora_map
                    .as_ref()
                    .is_some_and(|m| m.active_scene.is_some())
                {
                    return true;
                }
                if let Some(ref dlg) = state.dialogue {
                    if !dlg.is_typewriter_complete()
                        || dlg.auto_wait_ms.is_some()
                        || dlg.voice_playing
                    {
                        return true;
                    }
                }
                if state.screen_overlay.is_fading()
                    || state.scene_transition.is_active()
                    || state.color_grading.is_fading()
                    || state.camera.is_animating()
                    || state.is_window_fading()
                    || state.banner_remaining_secs > 0.0
                    || state.last_ois_hit_remaining_secs > 0.0
                    || state.keyword_toast.is_some()
                    || !state.haganai.aaa_bubbles.is_empty()
                {
                    return true;
                }
                if state.layers.values().any(|l| l.is_animating())
                    || state.portraits.values().any(|p| p.is_animating())
                    || state
                        .live2d_portraits
                        .values()
                        .any(|a| a.visible && a.tint[3] > 0.001)
                    || state
                        .motion_portrait
                        .as_ref()
                        .is_some_and(|a| a.instance.visible && a.instance.alpha > 0.001)
                    || state.gen3.has_active_animation()
                {
                    return true;
                }
                false
            }
        }
    }

    /// Syncs `UserSettings` channel volumes into `audio` immediately.
    pub fn sync_audio_settings(&mut self, audio: &mut (impl AudioOutputBackend + ?Sized)) {
        audio.set_channel_volumes(
            self.settings.master_volume,
            self.settings.bgm_volume,
            self.settings.se_volume,
            self.settings.voice_volume,
        );
        self.audio_volumes_synced = true;
    }

    /// Advances the scene simulation (or active Gallery 3D / Clock animation) by `dt_seconds`,
    /// feeds live audio lip-sync RMS, and dispatches newly emitted `AudioCue`s to `audio`.
    pub fn tick(
        &mut self,
        dt_seconds: f32,
        audio: &mut impl AudioOutputBackend,
    ) -> std::result::Result<(), String> {
        self.frame_ms = dt_seconds.max(0.0) * 1000.0;
        let dt = dt_seconds.clamp(0.0, 0.1);
        self.elapsed_secs += dt;

        if !self.audio_volumes_synced {
            self.sync_audio_settings(audio);
        }
        audio.tick_audio(dt);
        if self.backlog_playing_entry.is_some() && !audio.is_voice_playing() {
            self.backlog_playing_entry = None;
        }

        if let Some((_, ref mut rem)) = self.toast_message {
            *rem -= dt;
            if *rem <= 0.0 {
                self.toast_message = None;
            }
        }
        if let Some(ref mut rem) = self.settings_save_dirty_secs {
            *rem -= dt;
            if *rem <= 0.0 {
                self.flush_pending_settings_save();
            }
        }

        // If a Movie Theater .pmf cutscene finished/skipped, return cleanly to Movie Theater!
        if self.gallery_ui.return_to_movie_theater
            && self.overlay_mode == PlayerOverlayMode::InGame
            && *self.runtime.block() != RuntimeBlock::Movie
        {
            self.gallery_ui.return_to_movie_theater = false;
            self.overlay_mode = PlayerOverlayMode::Gallery;
            self.gallery_ui.tab = GalleryTab::Movies;
            return Ok(());
        }

        match self.overlay_mode {
            PlayerOverlayMode::InGame => {
                self.runtime
                    .set_external_voice_rms(audio.current_voice_rms());
                self.runtime
                    .set_voice_playback_active(audio.is_voice_playing());
                self.runtime.update(dt).map_err(|e| e.to_string())?;
                self.dispatch_audio(audio);
                if *self.runtime.block() == RuntimeBlock::Halted {
                    let state = self.runtime.state();
                    if !state.screen_overlay.is_fading() && state.banner_remaining_secs <= 0.0 {
                        if self.should_enter_gen3_hub_on_halt() {
                            self.enter_gen3_hub(audio);
                        } else {
                            self.enter_title_screen(audio);
                        }
                    }
                }
            }
            PlayerOverlayMode::Gallery => match self.gallery_ui.tab {
                GalleryTab::ToradoraExtras => match self.gallery_ui.toradora_tab {
                    ToradoraExtraTab::CardAlbum => {
                        if self.gallery_ui.card_auto_spin {
                            self.gallery_ui.card_yaw_deg =
                                (self.gallery_ui.card_yaw_deg + dt * 26.0) % 360.0;
                        }
                        if let Some((_, ref mut inst, _)) = self.gallery_ui.card_rig_preview {
                            inst.camera.orbit_yaw_deg = self.gallery_ui.card_yaw_deg;
                            inst.camera.distance = self.gallery_ui.card_zoom_distance;
                            inst.update(dt);
                        }
                    }
                    ToradoraExtraTab::MpClock => {
                        let rms = audio.current_voice_rms();
                        if let Some(ref mut actor) = self.gallery_ui.clock_actor {
                            actor.set_mouth_open((rms * 3.2).clamp(0.0, 1.0));
                            actor.update(dt);
                        }
                    }
                    ToradoraExtraTab::VoiceGallery => {}
                },
                GalleryTab::FreePhoto => {
                    self.tick_gen3_free_photo(dt);
                }
                _ => {}
            },
            PlayerOverlayMode::Gen3Hub
            | PlayerOverlayMode::TitleMenu
            | PlayerOverlayMode::SaveSlot
            | PlayerOverlayMode::LoadSlot
            | PlayerOverlayMode::Flowchart
            | PlayerOverlayMode::Settings => {}
        }

        Ok(())
    }

    pub fn dispatch_audio(&mut self, audio: &mut impl AudioOutputBackend) {
        dispatch_audio_cues(&mut self.runtime, audio);
    }

    /// Persists the shared cross-disc `system.json` (global flags, `zz2`, `zz3`, CGs, BGMs, flowchart nodes).
    pub fn persist_system_save(&mut self) {
        self.system_save = self.runtime.export_system_save(Some(&self.system_save));
        if let Err(err) = self.save_manager.save_system_save(&self.system_save) {
            self.runtime.diagnostics_mut().emit(
                crate::DiagnosticSeverity::Error,
                crate::DiagnosticCategory::Save,
                "system_save",
                err.to_string(),
            );
        }
    }

    fn notify_save_failure(&mut self, message: String) {
        self.runtime.diagnostics_mut().emit(
            crate::DiagnosticSeverity::Error,
            crate::DiagnosticCategory::Save,
            "save_failure",
            &message,
        );
        self.notify(message);
    }

    pub fn quick_save(&mut self) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        let thumb_rgba = if self.overlay_mode == PlayerOverlayMode::InGame {
            self.last_ingame_thumb
                .clone()
                .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba())
        } else {
            self.last_ingame_thumb
                .clone()
                .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba())
        };
        match self.save_manager.quick_save_with_thumbnail(
            &snap,
            Some((SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT, &thumb_rgba)),
        ) {
            Ok(_) => {
                self.invalidate_slot_thumb_row(0);
                self.notify("Quick Saved");
            }
            Err(err) => self.notify_save_failure(format!("Quick Save failed: {err}")),
        }
    }

    pub fn quick_load(&mut self, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.quick_load() {
            Ok(snap) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                self.restore_loaded_snapshot(snap, "Quick Loaded", audio);
            }
            Err(err) => self.notify(format!("No Quick Save found: {err}")),
        }
    }

    pub fn save_slot(&mut self, slot: usize) {
        self.persist_system_save();
        let snap = self.runtime.save_snapshot();
        let thumb_rgba = self
            .last_ingame_thumb
            .clone()
            .unwrap_or_else(|| self.runtime.capture_thumbnail_rgba());
        match self.save_manager.save_slot_with_thumbnail(
            slot,
            &snap,
            Some((SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT, &thumb_rgba)),
        ) {
            Ok(_) => {
                self.invalidate_slot_thumb_row(slot + 1);
                self.notify(format!("Saved to Slot {}", slot + 1));
            }
            Err(err) => self.notify_save_failure(format!("Save Slot {} failed: {err}", slot + 1)),
        }
    }

    /// Deletes a numbered save slot (`0..SAVE_SLOT_COUNT`), invalidates its thumbnail cache, and shows a toast.
    pub fn delete_save_slot(&mut self, slot: usize) -> bool {
        match self.save_manager.delete_slot(slot) {
            Ok(true) => {
                self.invalidate_slot_thumb_row(slot + 1);
                self.notify(format!("Deleted Slot {}", slot + 1));
                true
            }
            Ok(false) => {
                self.notify(format!("Slot {} is already empty", slot + 1));
                false
            }
            Err(err) => {
                self.notify_save_failure(format!("Delete Slot {} failed: {err}", slot + 1));
                false
            }
        }
    }

    /// Replays the voice line attached to backlog entry `entry_index`.
    pub fn replay_backlog_entry(
        &mut self,
        entry_index: usize,
        audio: &mut impl AudioOutputBackend,
    ) -> bool {
        if self.runtime.replay_backlog_voice(entry_index) {
            self.dispatch_audio(audio);
            self.backlog_playing_entry = Some(entry_index);
            true
        } else {
            false
        }
    }

    pub fn load_slot(&mut self, slot: usize, audio: &mut impl AudioOutputBackend) {
        match self.save_manager.load_slot(slot) {
            Ok(snap) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                self.restore_loaded_snapshot(snap, &format!("Loaded Slot {}", slot + 1), audio);
            }
            Err(err) => self.notify(format!("Slot {} empty: {err}", slot + 1)),
        }
    }

    /// Loads the latest save across `quicksave.json` and `slot_00..slot_10.json` (for Title Screen `Continue`).
    pub fn continue_latest_save(&mut self, audio: &mut impl AudioOutputBackend) -> bool {
        if let Some((label, snap)) = self.save_manager.latest_save_snapshot(SAVE_SLOT_COUNT) {
            self.overlay_mode = PlayerOverlayMode::InGame;
            self.restore_loaded_snapshot(snap, &format!("Continued ({label})"), audio);
            true
        } else {
            self.notify("No save file found yet");
            false
        }
    }

    fn restore_loaded_snapshot(
        &mut self,
        snap: crate::save::SaveSnapshot,
        ok_msg: &str,
        audio: &mut impl AudioOutputBackend,
    ) {
        audio.stop_vn_all();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        // Auto-swap disc if this save belongs to another mounted disc in our multi-disc set!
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
                    self.reload_title_assets();
                }
            }
        }
        match self.runtime.restore_snapshot(snap) {
            Ok(()) => {
                self.runtime.apply_system_save(&self.system_save);
                self.runtime.apply_settings(&self.settings);
                if self.runtime.state().gen3.progression.hub_active {
                    self.ensure_gen3_catalogs_loaded();
                    self.overlay_mode = PlayerOverlayMode::Gen3Hub;
                }
                self.dispatch_audio(audio);
                self.notify(ok_msg);
            }
            Err(err) => self.notify_save_failure(format!("Restore failed: {err}")),
        }
    }

    /// Hot-swaps seamlessly to the next mounted disc (`Disc 1` ↔ `Disc 2`), saving & re-applying `system.json`.
    pub fn switch_next_disc(&mut self, audio: &mut impl AudioOutputBackend) {
        if !self.runtime.can_switch_disc() {
            self.notify("Single disc mounted (add Disc 2 to switch)");
            return;
        }
        audio.stop_vn_all();
        self.runtime.host_mut().state.active_bgm_label = [None, None];
        self.runtime.host_mut().state.last_se_label = None;
        self.runtime.host_mut().state.active_voice_label = None;
        self.reset_player_transient_visual_state();
        self.slot_thumb_cache.clear();
        self.slot_thumb_gpu_uploaded.clear();
        self.slot_thumb_cache_gen = self.slot_thumb_cache_gen.wrapping_add(1);
        self.invalidate_save_slot_cache();
        let mut sys = self.system_save.clone();
        match self.runtime.switch_next_disc(None, &mut sys) {
            Ok(disc_id) => {
                self.system_save = sys;
                let _ = self.save_manager.save_system_save(&self.system_save);
                self.runtime.apply_settings(&self.settings);
                self.compositor_cache_dirty = true;
                self.reload_title_assets();
                let disc_num = self.runtime.active_disc_index() + 1;
                self.notify(format!("Switched to Disc {disc_num} ({disc_id})"));
            }
            Err(err) => self.notify(format!("Disc switch failed: {err}")),
        }
    }

    pub fn scroll_backlog(&mut self, delta_lines: isize) {
        if self.overlay_mode != PlayerOverlayMode::InGame {
            return;
        }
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
