use std::path::{Path, PathBuf};

use ogw_engine::{
    inspect_community_patch, install_community_patch_standalone, GalleryTab,
    InstalledLanguagePatch, PlayerAction, PlayerOverlayMode, RuntimeBlock, VnPlayerCore,
    SAVE_TOTAL_ROWS,
};
use ogw_gfx::{SceneCompositor, TouchHudButton, ViewportRect};
use ogw_vfs::MultiDiscMount;
use serde::{Deserialize, Serialize};

use crate::audio::AndroidAudioBridge;
use crate::gamepad::AndroidGamepadState;
use crate::gesture::{TouchGesture, TouchGestureRecognizer, TouchPhase};
use crate::movie::{prepare_android_movie_outcome, AndroidMovieOutcome, PreparedAndroidMovie};

#[cfg(target_os = "android")]
fn log_diagnostic(event: &ogw_engine::DiagnosticEvent) {
    use ogw_engine::DiagnosticSeverity;
    let message = format!(
        "[{:?}] {}#{}:{} {} {}",
        event.category, event.script_stem, event.script_id, event.pc, event.code, event.message
    );
    match event.severity {
        DiagnosticSeverity::Error => log::error!(target: "OpenGuyzware", "{message}"),
        DiagnosticSeverity::Warn => log::warn!(target: "OpenGuyzware", "{message}"),
        _ => {}
    }
}

/// Launch configuration handed from Kotlin `MainActivity` (Storage Access Framework `.iso`/folder
/// picker + app-local save directory + optional mod override dirs & custom font) into `ogw-android`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidLaunchConfig {
    pub disc1_path: PathBuf,
    pub disc2_path: Option<PathBuf>,
    pub save_dir: PathBuf,
    pub override_dirs: Vec<PathBuf>,
    pub custom_font_path: Option<PathBuf>,
    pub start_script: Option<String>,
}

/// Persisted Android launcher & mod configuration saved alongside `saves/android_session.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct AndroidSessionConfig {
    pub schema_version: u32,
    pub disc1_path: Option<PathBuf>,
    pub disc2_path: Option<PathBuf>,
    pub override_dirs: Vec<PathBuf>,
    pub custom_font_path: Option<PathBuf>,
}

impl AndroidSessionConfig {
    pub fn config_path(save_dir: &Path) -> PathBuf {
        save_dir.join("android_session.json")
    }

    pub fn load_or_default(save_dir: &Path) -> Self {
        let path = Self::config_path(save_dir);
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or(Self {
                schema_version: 1,
                ..Default::default()
            })
    }

    pub fn save(&self, save_dir: &Path) -> Result<PathBuf, String> {
        std::fs::create_dir_all(save_dir).map_err(|e| e.to_string())?;
        let path = Self::config_path(save_dir);
        let tmp = path.with_extension("json.tmp");
        let mut copy = self.clone();
        copy.schema_version = 1;
        let json = serde_json::to_string_pretty(&copy).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

#[cfg(test)]
#[derive(Debug, Clone, PartialEq)]
enum GalleryGestureTrace {
    Drag {
        dx: f32,
        dy: f32,
        is_pan: bool,
        consumed: bool,
    },
    Pinch {
        delta: f32,
        consumed: bool,
    },
    SwipeRoute(i8),
    SuppressedSwipe,
}

/// Platform-independent Android player session state integrating:
/// - Shared [`VnPlayerCore`] (rendering, virtual `480×272` hit-testing, glyph atlas, audio cues, save thumbnails)
/// - Mobile [`TouchGestureRecognizer`] (tap, drag/orbit, two-finger pan, pinch zoom, two-finger tap, long-press, swipe)
/// - Hardware [`AndroidGamepadState`] (analog stick scrolling, L2/R2 Quick-Load/Disc Switch, Back overlay nav)
/// - Native `.pmf` cutscene demuxing bridge (`ogw-video::PsmfDemuxer` -> Kotlin `MediaCodec` + `AudioTrack`)
/// - Persistent [`AndroidSessionConfig`] (disc paths, loose-file override dirs, custom `.ttf`/`.otf` font)
pub struct AndroidPlayerState {
    pub player: Option<VnPlayerCore>,
    pub gestures: TouchGestureRecognizer,
    pub gamepad: AndroidGamepadState,
    pub surface_size: (u32, u32),
    pub top_inset_px: f32,
    pub paused: bool,
    pub auto_quicksave_count: usize,
    pub last_error: Option<String>,
    pub save_dir: Option<PathBuf>,
    pub session_config: AndroidSessionConfig,
    library_picker_requested: bool,
    attempted_movie_filename: Option<String>,
    movie_playing_externally: bool,
    #[cfg(test)]
    gallery_gesture_trace: Vec<GalleryGestureTrace>,
}

/// Public session handle for embedders of the Android player.
pub type AndroidSession = AndroidPlayerState;

impl Default for AndroidPlayerState {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidPlayerState {
    pub fn new() -> Self {
        Self {
            player: None,
            gestures: TouchGestureRecognizer::new(),
            gamepad: AndroidGamepadState::new(),
            surface_size: (1280, 720),
            top_inset_px: 0.0,
            paused: false,
            auto_quicksave_count: 0,
            last_error: None,
            save_dir: None,
            session_config: AndroidSessionConfig {
                schema_version: 1,
                ..Default::default()
            },
            library_picker_requested: false,
            attempted_movie_filename: None,
            movie_playing_externally: false,
            #[cfg(test)]
            gallery_gesture_trace: Vec::new(),
        }
    }

    /// Mounts 1 or 2 discs from [`AndroidLaunchConfig`], merges persisted override/font settings,
    /// and opens the shared [`VnPlayerCore`] with the mobile touch HUD bar enabled.
    pub fn open_config(&mut self, cfg: AndroidLaunchConfig) -> Result<(), String> {
        let mut persisted = AndroidSessionConfig::load_or_default(&cfg.save_dir);
        persisted.disc1_path = Some(cfg.disc1_path.clone());
        if cfg.disc2_path.is_some() {
            persisted.disc2_path = cfg.disc2_path.clone();
        }
        for dir in &cfg.override_dirs {
            if !persisted.override_dirs.iter().any(|p| p == dir) {
                persisted.override_dirs.push(dir.clone());
            }
        }
        if cfg.custom_font_path.is_some() {
            persisted.custom_font_path = cfg.custom_font_path.clone();
        }
        // Keep only existing override dirs when mounting
        let active_overrides: Vec<PathBuf> = persisted
            .override_dirs
            .iter()
            .filter(|p| p.is_dir())
            .cloned()
            .collect();

        let mut paths = vec![cfg.disc1_path];
        if let Some(ref d2) = cfg.disc2_path {
            paths.push(d2.clone());
        } else if let Some(ref d2) = persisted.disc2_path {
            if d2.exists() {
                paths.push(d2.clone());
            }
        }

        let mount = MultiDiscMount::open_discs(&paths, &active_overrides, false)
            .map_err(|e| e.to_string())?;
        let mut core = VnPlayerCore::open(
            mount,
            cfg.start_script.as_deref(),
            Some(&cfg.save_dir),
            true, // enable slim mobile touch HUD bar
        )
        .map_err(|e| e.to_string())?;

        #[cfg(target_os = "android")]
        {
            let diagnostics = core.runtime.diagnostics_mut();
            for event in diagnostics.warnings_and_errors() {
                log_diagnostic(event);
            }
            diagnostics.set_warning_callback(log_diagnostic);
        }

        if let Some(ref font_path) = persisted.custom_font_path {
            if font_path.is_file() {
                let _ = core.set_custom_font(Some(font_path.as_path()), false);
            }
        }

        core.touch_hud_top_inset_px = self.top_inset_px;
        core.last_viewport = ViewportRect::fit_aspect(self.surface_size.0, self.surface_size.1);
        let _ = persisted.save(&cfg.save_dir);
        self.save_dir = Some(cfg.save_dir);
        self.session_config = persisted;
        self.attempted_movie_filename = None;
        self.movie_playing_externally = false;
        if let Some(ref mut prev) = self.player {
            prev.flush_pending_settings_save();
        }
        self.player = Some(core);
        self.last_error = None;
        Ok(())
    }

    /// Writes a JSON snapshot under the launcher's private filesDir/saves/diagnostics.
    pub fn dump_diagnostic_snapshot(&self) -> Result<PathBuf, String> {
        let player = self.player.as_ref().ok_or("no active VN session")?;
        let dir = self.save_dir.as_ref().ok_or("no private save directory")?;
        player
            .runtime
            .dump_report_to_dir(dir.join("diagnostics"), None)
            .map_err(|err| err.to_string())
    }

    /// Dynamically attaches a Disc 2 image/folder selected while already running.
    pub fn attach_disc2(&mut self, path: PathBuf) -> Result<(), String> {
        self.session_config.disc2_path = Some(path.clone());
        if let Some(ref dir) = self.save_dir {
            let _ = self.session_config.save(dir);
        }
        let Some(ref mut player) = self.player else {
            return Err("no active VN session".into());
        };
        player
            .runtime
            .attach_disc(path)
            .map_err(|e| e.to_string())?;
        player.notify("Disc 2 attached — tap DISC to switch");
        Ok(())
    }

    /// Adds a loose-file mod / translation override folder (from Android SAF picker) and applies it immediately.
    pub fn set_override_dir(&mut self, dir: PathBuf) -> Result<(), String> {
        if dir.as_os_str().is_empty() {
            self.session_config.override_dirs.clear();
            if let Some(ref sdir) = self.save_dir {
                let _ = self.session_config.save(sdir);
            }
            if let Some(ref mut player) = self.player {
                player.notify("Cleared mod/translation overrides (relaunch to unload)");
            }
            return Ok(());
        }
        if !self.session_config.override_dirs.iter().any(|p| p == &dir) {
            self.session_config.override_dirs.push(dir.clone());
        }
        if let Some(ref sdir) = self.save_dir {
            let _ = self.session_config.save(sdir);
        }
        if let Some(ref mut player) = self.player {
            player.runtime.push_override_dir(dir.clone());
            player
                .runtime
                .host_mut()
                .set_allow_png_overrides(player.settings.allow_loose_hd_packs);
            player
                .runtime
                .host_mut()
                .assets_mut()
                .clear_texture_caches();
            player.reload_ui_skin();
            let name = dir
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| dir.display().to_string());
            player.notify(format!("Mod/translation folder active: {name}"));
        }
        Ok(())
    }

    /// Sets the Legacy UI texture upscaling method on the active session and reloads the UI skin.
    pub fn set_ui_upscale_method(&mut self, method: ogw_gfx::UiUpscaleMethod) {
        if let Some(ref mut player) = self.player {
            player.set_ui_upscale_method(method);
        }
    }

    /// Sets the Legacy UI texture upscaling factor (`1..=4`) on the active session and reloads the UI skin.
    pub fn set_ui_upscale_scale(&mut self, scale: u8) {
        if let Some(ref mut player) = self.player {
            player.set_ui_upscale_scale(scale);
        }
    }

    /// Enables or disables loading loose HD UI replacement packs (`ui_hd/`) from override dirs.
    pub fn set_allow_loose_hd_packs(&mut self, allow: bool) {
        if let Some(ref mut player) = self.player {
            player.set_allow_loose_hd_packs(allow);
        }
    }

    /// Sets the GPU scene sharpening / upscaling filter on the active session and persists settings.
    pub fn set_scene_upscale_filter(&mut self, filter: ogw_gfx::SceneUpscaleFilter) {
        if let Some(ref mut player) = self.player {
            player.set_scene_upscale_filter(filter);
        }
    }

    /// Sets the GPU scene sharpening strength (`0.0..=1.0`) on the active session and persists settings.
    pub fn set_scene_upscale_strength(&mut self, strength: f32) {
        if let Some(ref mut player) = self.player {
            player.set_scene_upscale_strength(strength);
        }
    }

    /// Installs a downloaded community language patch (`.zip`, `.xdelta`, `.patch`, `.ppf`,
    /// `.bps`, `.ups`, `.ips`, `.tar.gz`, `.json`, or folder) non-destructively into
    /// `<save_dir>/patches/` and activates its overlay on the active Android session.
    pub fn install_community_patch(
        &mut self,
        patch_path: PathBuf,
    ) -> Result<InstalledLanguagePatch, String> {
        let save_dir = self
            .save_dir
            .clone()
            .ok_or_else(|| "no active save directory — open a game first".to_string())?;
        let mut discs = Vec::new();
        if let Some(ref d1) = self.session_config.disc1_path {
            discs.push(d1.clone());
        }
        if let Some(ref d2) = self.session_config.disc2_path {
            if d2.exists() {
                discs.push(d2.clone());
            }
        }
        if discs.is_empty() {
            return Err("no mounted disc configured — select a game .iso or folder first".into());
        }
        let inspected = inspect_community_patch(&patch_path).map_err(|e| e.to_string())?;
        let patches_root = save_dir.join("patches");
        let outcome = install_community_patch_standalone(&inspected, &discs, &patches_root, |_| {})
            .map_err(|e| e.to_string())?;

        if !self
            .session_config
            .override_dirs
            .iter()
            .any(|p| p == &outcome.patch.overlay_dir)
        {
            self.session_config
                .override_dirs
                .push(outcome.patch.overlay_dir.clone());
        }
        let _ = self.session_config.save(&save_dir);

        // Reload the active session so UMD-level overlays (patched first.dat / RES.DAT) take effect immediately.
        let cfg = AndroidLaunchConfig {
            disc1_path: discs[0].clone(),
            disc2_path: discs.get(1).cloned(),
            save_dir,
            override_dirs: self.session_config.override_dirs.clone(),
            custom_font_path: self.session_config.custom_font_path.clone(),
            start_script: None,
        };
        self.open_config(cfg)?;
        if let Some(ref mut player) = self.player {
            player.notify(format!(
                "{} patch active: {}",
                outcome.patch.language, outcome.patch.display_name
            ));
        }
        Ok(outcome.patch)
    }

    /// Sets or resets a custom `.ttf` / `.otf` / `.ttc` font file selected via Android SAF.
    pub fn set_custom_font(&mut self, font_path: Option<PathBuf>) -> Result<(), String> {
        self.session_config.custom_font_path = font_path.clone();
        if let Some(ref sdir) = self.save_dir {
            let _ = self.session_config.save(sdir);
        }
        if let Some(ref mut player) = self.player {
            player.set_custom_font(font_path.as_deref(), true)?;
        }
        Ok(())
    }

    /// Signals Kotlin `MainActivity` to open the native SAF Game Library / Mod Picker dialog.
    pub fn request_library_picker(&mut self) {
        self.library_picker_requested = true;
    }

    /// Drains any pending library-picker request (from JNI or Title Screen's "Game Library" item).
    pub fn take_library_picker_request(&mut self) -> bool {
        let from_title = self
            .player
            .as_mut()
            .is_some_and(VnPlayerCore::take_return_to_library_request);
        let from_flag = std::mem::take(&mut self.library_picker_requested);
        from_title || from_flag
    }

    /// Checks whether `SceneRuntime` has entered `RuntimeBlock::Movie` and demuxes the `.pmf`
    /// stream into `<save_dir>/movie_cache/active_movie.ogwv` (+ `.oma`) ready for Kotlin's
    /// native `MediaCodec` + `AudioTrack` bridge (no `ffmpeg`).
    ///
    /// Returns `Some((PreparedAndroidMovie, volume))` once per cutscene, or `None` if no new
    /// cutscene needs starting (or if demuxing failed, falling back to the skippable card).
    pub fn poll_pending_android_movie(&mut self) -> Option<(PreparedAndroidMovie, f32)> {
        let player = self.player.as_mut()?;
        if player.overlay_mode != PlayerOverlayMode::InGame
            || *player.runtime.block() != RuntimeBlock::Movie
        {
            self.attempted_movie_filename = None;
            self.movie_playing_externally = false;
            return None;
        }
        let movie_file = player.runtime.state().movie.as_ref()?.filename.clone();
        if self
            .attempted_movie_filename
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(&movie_file))
        {
            return None;
        }
        self.attempted_movie_filename = Some(movie_file.clone());

        let cache_dir = self
            .save_dir
            .clone()
            .unwrap_or_else(std::env::temp_dir)
            .join("movie_cache");
        let volume = (player.settings.master_volume * player.settings.bgm_volume).clamp(0.0, 1.0);

        match prepare_android_movie_outcome(player.runtime.host().vfs(), &movie_file, &cache_dir) {
            Ok(AndroidMovieOutcome::Ready(prepared)) => {
                self.movie_playing_externally = true;
                Some((prepared, volume))
            }
            Ok(AndroidMovieOutcome::UsmFallback { message, .. }) => {
                player.notify(message);
                self.movie_playing_externally = false;
                None
            }
            Err(err) => {
                self.last_error = Some(err);
                self.movie_playing_externally = false;
                None
            }
        }
    }

    pub fn is_movie_playing_externally(&self) -> bool {
        self.movie_playing_externally
    }

    /// Returns `true` when the active screen has animations, fades, typewriter reveals,
    /// live rigs, or timers requiring continuous frame redraws without user input.
    pub fn needs_continuous_redraw(&self) -> bool {
        if self.paused || self.movie_playing_externally {
            return false;
        }
        self.player
            .as_ref()
            .is_some_and(VnPlayerCore::needs_continuous_redraw)
    }

    /// Returns `true` while a long-press touch or gamepad analog-stick repeat timer is active.
    pub fn has_active_input_timers(&self) -> bool {
        !self.paused && (self.gestures.has_active_timer() || self.gamepad.has_active_repeat())
    }

    /// Invoked when Kotlin `PmfMediaCodecPlayer` finishes, is tapped to skip (`completed == true`),
    /// or fails / is unsupported (`completed == false`, keeping the clean skippable fallback card).
    pub fn on_movie_finished(&mut self, completed: bool, audio: &mut AndroidAudioBridge) {
        self.movie_playing_externally = false;
        if let Some(ref mut player) = self.player {
            if completed && *player.runtime.block() == RuntimeBlock::Movie {
                let _ = player.runtime.skip_movie();
                player.dispatch_audio(audio);
            } else if !completed {
                player.notify("Hardware video codec unavailable — tap to skip cutscene");
            }
        }
    }

    /// Handles Android `MainEvent::Pause` / `LostFocus`: pauses audio, persists shared `system.json`,
    /// and writes an automatic quicksave (+ `160×90` PNG thumbnail) so progress is never lost.
    pub fn on_pause(&mut self, audio: &mut AndroidAudioBridge) {
        self.paused = true;
        audio.pause();
        self.gestures.reset();
        self.gamepad.reset();
        if let Some(ref mut player) = self.player {
            player.flush_pending_settings_save();
            player.quick_save();
            self.auto_quicksave_count += 1;
        }
    }

    /// Handles Android `MainEvent::Resume` / `GainedFocus`: resumes audio output cleanly.
    pub fn on_resume(&mut self, audio: &mut AndroidAudioBridge) {
        self.paused = false;
        audio.resume();
    }

    /// Handles Android `MainEvent::WindowResized` / `InitWindow` surface dimensions.
    pub fn on_resize(&mut self, width: u32, height: u32) {
        self.surface_size = (width.max(1), height.max(1));
        if let Some(ref mut player) = self.player {
            player.last_viewport =
                ViewportRect::fit_aspect(self.surface_size.0, self.surface_size.1);
        }
    }

    /// Sets the display-cutout / status-bar safe-area top inset (physical pixels) for the mobile touch HUD.
    pub fn set_top_inset_px(&mut self, inset_px: f32) {
        self.top_inset_px = inset_px.max(0.0);
        if let Some(ref mut player) = self.player {
            player.touch_hud_top_inset_px = self.top_inset_px;
        }
    }

    /// Returns the mobile touch HUD button hit at physical coordinates `(px, py)`, if visible.
    pub fn hit_test_touch_hud_button(&self, px: f32, py: f32) -> Option<TouchHudButton> {
        let player = self.player.as_ref()?;
        if !player.show_touch_hud
            || player.overlay_mode != PlayerOverlayMode::InGame
            || player.runtime.ui_hidden
        {
            return None;
        }
        let (vx, vy) = player.last_viewport.physical_to_virtual(px, py)?;
        player
            .hud_hit_rects
            .iter()
            .find(|r| r.contains(vx, vy))
            .map(|r| r.button)
    }

    /// Feeds a physical touch pointer event into the gesture recognizer and dispatches the
    /// resulting mobile gesture to [`VnPlayerCore`].
    pub fn on_touch(
        &mut self,
        pointer_id: i32,
        phase: TouchPhase,
        x: f32,
        y: f32,
        audio: &mut AndroidAudioBridge,
    ) {
        if let Some(gesture) = self.gestures.on_touch(pointer_id, phase, x, y) {
            self.dispatch_gesture(gesture, audio);
        }
    }

    /// Feeds a simultaneous batch of pointer move updates (from a single Android `MotionEvent`)
    /// so two-finger pinch and parallel pan compute deltas atomically.
    pub fn on_touch_move_batch(
        &mut self,
        updates: &[(i32, f32, f32)],
        audio: &mut AndroidAudioBridge,
    ) {
        if let Some(gesture) = self.gestures.on_pointers_move(updates) {
            self.dispatch_gesture(gesture, audio);
        }
    }

    /// Feeds hardware gamepad analog stick, D-pad hat, and L2/R2 trigger axes into
    /// [`AndroidGamepadState`] and dispatches any triggered actions immediately.
    #[allow(clippy::too_many_arguments)]
    pub fn on_gamepad_axes(
        &mut self,
        stick_x: f32,
        stick_y: f32,
        hat_x: f32,
        hat_y: f32,
        l2_value: f32,
        r2_value: f32,
        audio: &mut AndroidAudioBridge,
    ) {
        let actions = self
            .gamepad
            .update_axes(stick_x, stick_y, hat_x, hat_y, l2_value, r2_value);
        for act in actions {
            self.handle_action(act, audio);
        }
    }

    /// Dispatches a recognized [`TouchGesture`] to [`VnPlayerCore`].
    pub fn dispatch_gesture(&mut self, gesture: TouchGesture, audio: &mut AndroidAudioBridge) {
        let Some(ref mut player) = self.player else {
            return;
        };
        match gesture {
            TouchGesture::Hover { x, y } => {
                player.handle_pointer_moved(x, y);
            }
            TouchGesture::DragMove { dx, dy } => match player.overlay_mode {
                PlayerOverlayMode::Flowchart => {
                    let scale = player.last_viewport.scale.max(0.001);
                    player.pan_flowchart(-dx / scale, -dy / scale);
                }
                PlayerOverlayMode::Gallery => {
                    let consumed = player.handle_pointer_drag(dx, dy, false);
                    #[cfg(test)]
                    self.gallery_gesture_trace.push(GalleryGestureTrace::Drag {
                        dx,
                        dy,
                        is_pan: false,
                        consumed,
                    });
                    let _ = consumed;
                }
                _ => {}
            },
            TouchGesture::TwoFingerDrag { dx, dy } => {
                if player.overlay_mode == PlayerOverlayMode::Gallery {
                    let consumed = player.handle_pointer_drag(dx, dy, true);
                    #[cfg(test)]
                    self.gallery_gesture_trace.push(GalleryGestureTrace::Drag {
                        dx,
                        dy,
                        is_pan: true,
                        consumed,
                    });
                    let _ = consumed;
                }
            }
            TouchGesture::PinchZoom(delta) => {
                if player.overlay_mode == PlayerOverlayMode::Gallery {
                    let consumed = player.handle_pinch_zoom(delta);
                    #[cfg(test)]
                    self.gallery_gesture_trace
                        .push(GalleryGestureTrace::Pinch { delta, consumed });
                    let _ = consumed;
                }
            }
            TouchGesture::Tap { x, y } => {
                let _ = player.handle_pointer_tap(x, y, audio);
            }
            TouchGesture::TwoFingerTap | TouchGesture::LongPress => {
                player.handle_action(PlayerAction::ToggleUiHidden, audio);
            }
            TouchGesture::SwipeUp => {
                if matches!(
                    player.overlay_mode,
                    PlayerOverlayMode::Flowchart | PlayerOverlayMode::Gallery
                ) {
                    #[cfg(test)]
                    if player.overlay_mode == PlayerOverlayMode::Gallery {
                        self.gallery_gesture_trace
                            .push(GalleryGestureTrace::SuppressedSwipe);
                    }
                    return;
                }
                player.handle_action(PlayerAction::ScrollBacklog(1), audio);
            }
            TouchGesture::SwipeDown => {
                if matches!(
                    player.overlay_mode,
                    PlayerOverlayMode::Flowchart | PlayerOverlayMode::Gallery
                ) {
                    #[cfg(test)]
                    if player.overlay_mode == PlayerOverlayMode::Gallery {
                        self.gallery_gesture_trace
                            .push(GalleryGestureTrace::SuppressedSwipe);
                    }
                    return;
                }
                if player.runtime.backlog_open {
                    if player.runtime.backlog_scroll == 0 {
                        player.runtime.backlog_open = false;
                    } else {
                        player.handle_action(PlayerAction::ScrollBacklog(-1), audio);
                    }
                } else {
                    player.handle_action(PlayerAction::ToggleBacklog, audio);
                }
            }
            TouchGesture::SwipeLeft => match player.overlay_mode {
                PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                    let total_pages = SAVE_TOTAL_ROWS.div_ceil(6);
                    let page = player.load_slot_selected / 6;
                    player.load_slot_selected = ((page + 1) % total_pages) * 6;
                }
                PlayerOverlayMode::Gallery => {
                    if player.active_gallery_tab() == GalleryTab::FreePhoto {
                        // Single-finger horizontal drag already orbited the 3D camera.
                        #[cfg(test)]
                        self.gallery_gesture_trace
                            .push(GalleryGestureTrace::SuppressedSwipe);
                    } else {
                        #[cfg(test)]
                        if player.active_gallery_tab() == GalleryTab::Sns {
                            self.gallery_gesture_trace
                                .push(GalleryGestureTrace::SwipeRoute(1));
                        }
                        player.handle_action(PlayerAction::NavigateRight, audio);
                    }
                }
                _ => {}
            },
            TouchGesture::SwipeRight => match player.overlay_mode {
                PlayerOverlayMode::SaveSlot | PlayerOverlayMode::LoadSlot => {
                    let total_pages = SAVE_TOTAL_ROWS.div_ceil(6);
                    let page = player.load_slot_selected / 6;
                    player.load_slot_selected = ((page + total_pages - 1) % total_pages) * 6;
                }
                PlayerOverlayMode::Gallery => {
                    if player.active_gallery_tab() == GalleryTab::FreePhoto {
                        // Single-finger horizontal drag already orbited the 3D camera.
                        #[cfg(test)]
                        self.gallery_gesture_trace
                            .push(GalleryGestureTrace::SuppressedSwipe);
                    } else {
                        #[cfg(test)]
                        if player.active_gallery_tab() == GalleryTab::Sns {
                            self.gallery_gesture_trace
                                .push(GalleryGestureTrace::SwipeRoute(-1));
                        }
                        player.handle_action(PlayerAction::NavigateLeft, audio);
                    }
                }
                _ => {}
            },
        }
    }

    /// Dispatches a hardware key or Android gamepad action (including `Back` overlay navigation
    /// and analog stick Backlog scrolling).
    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut AndroidAudioBridge) {
        if let Some(ref mut player) = self.player {
            // When Backlog is open, analog stick / D-pad Up & Down scroll smoothly
            if player.overlay_mode == PlayerOverlayMode::InGame && player.runtime.backlog_open {
                match action {
                    PlayerAction::NavigateUp => {
                        player.scroll_backlog(1);
                        return;
                    }
                    PlayerAction::NavigateDown => {
                        player.scroll_backlog(-1);
                        return;
                    }
                    _ => {}
                }
            }
            player.handle_action(action, audio);
        }
    }

    /// Advances long-press timers, gamepad stick repeaters, and [`VnPlayerCore`] when active.
    /// Returns `true` when an input timer dispatches an action or visible overlay/audio state
    /// changes requiring a redraw.
    pub fn tick(&mut self, dt_seconds: f32, audio: &mut AndroidAudioBridge) -> bool {
        if self.paused {
            return false;
        }
        let mut changed = false;
        if let Some(gesture) = self.gestures.tick(dt_seconds) {
            self.dispatch_gesture(gesture, audio);
            changed = true;
        }
        if let Some(gp_act) = self.gamepad.tick(dt_seconds) {
            self.handle_action(gp_act, audio);
            changed = true;
        }
        if let Some(ref mut player) = self.player {
            let prev_block = player.runtime.block().clone();
            let prev_overlay = player.overlay_mode;
            let prev_backlog_voice = player.backlog_playing_entry.is_some();
            let prev_toast_some = player.toast_message.is_some();
            if let Err(err) = player.tick(dt_seconds, audio) {
                self.last_error = Some(err);
                changed = true;
            }
            if player.runtime.block() != &prev_block
                || player.overlay_mode != prev_overlay
                || player.backlog_playing_entry.is_some() != prev_backlog_voice
                || player.toast_message.is_some() != prev_toast_some
            {
                changed = true;
            }
        }
        changed
    }

    /// Refreshes the cached `160×90` GPU scene thumbnail before opening Save Slots or pausing.
    pub fn refresh_gpu_thumbnail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &SceneCompositor,
    ) {
        if let Some(ref mut player) = self.player {
            if player.overlay_mode == PlayerOverlayMode::InGame {
                player.refresh_gpu_thumbnail(device, queue, compositor);
            }
        }
    }

    /// Renders the active VN scene (or native Title / Save / Load / Flowchart / Gallery / Settings overlay)
    /// via the shared `SceneCompositor` pipeline.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target_view: &wgpu::TextureView,
        compositor: &mut SceneCompositor,
        audio: &AndroidAudioBridge,
    ) {
        let (w, h) = self.surface_size;
        if let Some(ref mut player) = self.player {
            player.render_scene_with_audio(
                device,
                queue,
                encoder,
                target_view,
                compositor,
                w,
                h,
                0.0,
                Some(audio),
            );
        } else {
            let vp = ViewportRect::fit_aspect(w, h);
            compositor.render(
                device,
                queue,
                encoder,
                target_view,
                vp,
                Default::default(),
                &[],
                wgpu::Color {
                    r: 0.04,
                    g: 0.05,
                    b: 0.08,
                    a: 1.0,
                },
            );
        }
    }

    /// Transitions the active Android player onto the shared native Title Screen & Main Menu.
    pub fn enter_title_screen(&mut self, audio: &mut AndroidAudioBridge) {
        if let Some(ref mut player) = self.player {
            player.enter_title_screen(audio);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_engine::RuntimeBlock;
    use ogw_gfx::{push_mobile_touch_hud_ui, MobileTouchHudView, TouchHudButton};
    use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    fn build_synthetic_disc(root: &std::path::Path, disc_num: u8, text: &str) {
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        let (disc_id, flags) = if disc_num == 1 {
            ("NPJH-50568", [1u8, 0u8])
        } else {
            ("NPJH-50569", [0u8, 1u8])
        };
        let no_dash = disc_id.replace('-', "");
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            format!("{disc_id}|0000000000000000|0001|G             |"),
        )
        .unwrap();
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        let mut env = Vec::new();
        env.extend_from_slice(&1u16.to_le_bytes());
        env.extend_from_slice(&flags);
        for s in ["ULJS00358", "Prequel", "Save", "Detail"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "NPJH50568",
            "NPJH50569",
            &no_dash,
            &format!("Test Disc {disc_num}"),
            "Save",
            "Detail",
        ] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&7u32.to_le_bytes());
        std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

        // Build synthetic .obj: OP 100 MSG + OP 705 RETURN
        let mut msg = vec![0u8];
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed(text));

        let mut obj = Vec::new();
        obj.extend_from_slice(&2u32.to_le_bytes());
        obj.extend_from_slice(&48u32.to_le_bytes());
        obj.resize(48, 0);
        for (op, pay) in [(100u16, msg.as_slice()), (705u16, &[0u8; 4][..])] {
            let raw_len = 6 + pay.len();
            let aligned = raw_len.div_ceil(16) * 16;
            obj.extend_from_slice(&(aligned as u32).to_le_bytes());
            obj.extend_from_slice(&op.to_le_bytes());
            obj.extend_from_slice(pay);
            obj.resize(obj.len() + (aligned - raw_len), 0);
        }
        let vp = build_synthetic_gpda(&[]);

        let mut archive = vec![0u8; 16384];
        archive[2048..2048 + obj.len()].copy_from_slice(&obj);
        archive[8192..8192 + vp.len()].copy_from_slice(&vp);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm = format!(
            "res.dat 0 16384 0 0 1 \r\n\
             \tscript 2048 12288 0 0 1 \r\n\
             \t\tAASTARTPOINT 2048 12288 0 0 1 \r\n\
             \t\t\t000 2048 12288 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
             \t\t\t\t001voicepack.gz 8192 {} {} \r\n",
            obj.len(),
            crc32_mpeg2(&obj),
            vp.len(),
            crc32_mpeg2(&vp),
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm.as_bytes())]);
        let text_gpda = build_synthetic_gpda(&[("scriptname.txt", b"AASTARTPOINT.txt\r\n")]);
        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&2u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);
        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();
    }

    #[test]
    fn handles_android_lifecycle_pause_auto_quicksave_gestures_and_touch_hud() {
        let base = std::env::temp_dir().join(format!(
            "ogw_android_state_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let d1 = base.join("disc1");
        let d2 = base.join("disc2");
        let save_dir = base.join("saves");
        let override_dir = base.join("my_translation");
        std::fs::create_dir_all(&override_dir).unwrap();
        build_synthetic_disc(&d1, 1, "Androidテスト１");
        build_synthetic_disc(&d2, 2, "Androidテスト２");

        let mut audio = AndroidAudioBridge::new();
        let mut state = AndroidSession::new();
        assert!(state.dump_diagnostic_snapshot().is_err());
        state.on_resize(960, 544); // exact 2x PSP virtual scale
        state
            .open_config(AndroidLaunchConfig {
                disc1_path: d1.clone(),
                disc2_path: Some(d2.clone()),
                save_dir: save_dir.clone(),
                override_dirs: Vec::new(),
                custom_font_path: None,
                start_script: None,
            })
            .unwrap();

        state.tick(0.05, &mut audio);
        assert_eq!(
            *state.player.as_ref().unwrap().runtime.block(),
            RuntimeBlock::Dialogue
        );

        let path = state.dump_diagnostic_snapshot().unwrap();
        assert!(path.starts_with(save_dir.join("diagnostics")));
        let report: ogw_engine::DiagnosticReport =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(report.block, "Dialogue");
        assert!(!report.trace.is_empty());

        // Two-finger tap toggles Hide UI on and off
        state.on_touch(0, TouchPhase::Down, 100.0, 200.0, &mut audio);
        state.on_touch(1, TouchPhase::Down, 300.0, 200.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 100.0, 200.0, &mut audio);
        state.on_touch(1, TouchPhase::Up, 300.0, 200.0, &mut audio);
        assert!(state.player.as_ref().unwrap().runtime.ui_hidden);

        // Single tap unhides UI
        state.on_touch(0, TouchPhase::Down, 400.0, 400.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 400.0, 400.0, &mut audio);
        assert!(!state.player.as_ref().unwrap().runtime.ui_hidden);

        // Swipe up opens Backlog; swipe down closes Backlog
        state.on_touch(0, TouchPhase::Down, 480.0, 400.0, &mut audio);
        state.on_touch(0, TouchPhase::Move, 480.0, 280.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 480.0, 240.0, &mut audio);
        assert!(state.player.as_ref().unwrap().runtime.backlog_open);
        state.on_touch(0, TouchPhase::Down, 480.0, 140.0, &mut audio);
        state.on_touch(0, TouchPhase::Move, 480.0, 280.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 480.0, 320.0, &mut audio);
        assert!(!state.player.as_ref().unwrap().runtime.backlog_open);

        // Populate slim mobile touch HUD hit rects and verify tapping AUTO and DISC buttons
        {
            let p = state.player.as_mut().unwrap();
            let mut quads = Vec::new();
            p.hud_hit_rects = push_mobile_touch_hud_ui(
                &mut quads,
                &mut p.glyph_atlas,
                &MobileTouchHudView {
                    auto_mode: false,
                    skip_read_mode: false,
                    backlog_open: false,
                    disc_label: Some("D1"),
                    can_switch_disc: true,
                },
                p.last_viewport.scale,
            );
        }
        let auto_rect = state
            .player
            .as_ref()
            .unwrap()
            .hud_hit_rects
            .iter()
            .find(|h| h.button == TouchHudButton::Auto)
            .unwrap()
            .rect;
        let auto_px = (auto_rect[0] + auto_rect[2] * 0.5) * 2.0;
        let auto_py = (auto_rect[1] + auto_rect[3] * 0.5) * 2.0;
        state.on_touch(0, TouchPhase::Down, auto_px, auto_py, &mut audio);
        state.on_touch(0, TouchPhase::Up, auto_px, auto_py, &mut audio);
        assert!(state.player.as_ref().unwrap().runtime.auto_mode);

        // Tap Disc Switch HUD button -> hot-swaps to Disc 2 (`NPJH-50569`)
        let disc_rect = state
            .player
            .as_ref()
            .unwrap()
            .hud_hit_rects
            .iter()
            .find(|h| h.button == TouchHudButton::SwitchDisc)
            .unwrap()
            .rect;
        let disc_px = (disc_rect[0] + disc_rect[2] * 0.5) * 2.0;
        let disc_py = (disc_rect[1] + disc_rect[3] * 0.5) * 2.0;
        state.on_touch(0, TouchPhase::Down, disc_px, disc_py, &mut audio);
        state.on_touch(0, TouchPhase::Up, disc_px, disc_py, &mut audio);
        assert_eq!(
            state.player.as_ref().unwrap().runtime.host().disc_id(),
            "NPJH-50569"
        );

        // Analog R2 trigger hot-swaps back to Disc 1 (`NPJH-50568`)
        state.on_gamepad_axes(0.0, 0.0, 0.0, 0.0, 0.0, 0.9, &mut audio);
        assert_eq!(
            state.player.as_ref().unwrap().runtime.host().disc_id(),
            "NPJH-50568"
        );

        // Override dir & custom font reset persist into android_session.json
        state.set_override_dir(override_dir.clone()).unwrap();
        state.set_custom_font(None).unwrap();
        let reloaded_cfg = AndroidSessionConfig::load_or_default(&save_dir);
        assert_eq!(reloaded_cfg.disc1_path, Some(d1));
        assert_eq!(reloaded_cfg.disc2_path, Some(d2));
        assert_eq!(reloaded_cfg.override_dirs, vec![override_dir]);
        assert_eq!(reloaded_cfg.custom_font_path, None);

        // UI upscale pass-through helpers update the active player config
        state.set_ui_upscale_method(ogw_gfx::UiUpscaleMethod::CrispAnime);
        state.set_ui_upscale_scale(3);
        state.set_allow_loose_hd_packs(true);
        let cfg = state.player.as_ref().unwrap().ui_upscale_config();
        assert!(cfg.enabled);
        assert_eq!(cfg.method, ogw_gfx::UiUpscaleMethod::CrispAnime);
        assert_eq!(cfg.target_scale, 3);
        assert!(cfg.allow_loose_hd_packs);

        // GPU scene sharpening pass-through helpers update and clamp on the active player
        state.set_scene_upscale_filter(ogw_gfx::SceneUpscaleFilter::Cas);
        state.set_scene_upscale_strength(0.75);
        assert_eq!(
            state.player.as_ref().unwrap().scene_upscale_filter(),
            ogw_gfx::SceneUpscaleFilter::Cas
        );
        assert!((state.player.as_ref().unwrap().scene_upscale_strength() - 0.75).abs() < 1e-5);
        state.set_scene_upscale_filter(ogw_gfx::SceneUpscaleFilter::AnimeCrisp);
        state.set_scene_upscale_strength(1.5);
        assert_eq!(
            state.player.as_ref().unwrap().scene_upscale_filter(),
            ogw_gfx::SceneUpscaleFilter::AnimeCrisp
        );
        assert_eq!(state.player.as_ref().unwrap().scene_upscale_strength(), 1.0);

        // Library picker request works via JNI request AND Title Screen Game Library button
        state.request_library_picker();
        assert!(state.take_library_picker_request());
        assert!(!state.take_library_picker_request());

        // Repopulate touch HUD hit rects as the next rendered frame does after a disc switch,
        // then tap MENU -> opens native Title Screen & Main Menu
        {
            let p = state.player.as_mut().unwrap();
            let mut quads = Vec::new();
            p.hud_hit_rects = push_mobile_touch_hud_ui(
                &mut quads,
                &mut p.glyph_atlas,
                &MobileTouchHudView {
                    auto_mode: false,
                    skip_read_mode: false,
                    backlog_open: false,
                    disc_label: Some("D1"),
                    can_switch_disc: true,
                },
                p.last_viewport.scale,
            );
        }
        let menu_rect = state
            .player
            .as_ref()
            .unwrap()
            .hud_hit_rects
            .iter()
            .find(|h| h.button == TouchHudButton::Menu)
            .unwrap()
            .rect;
        let menu_px = (menu_rect[0] + menu_rect[2] * 0.5) * 2.0;
        let menu_py = (menu_rect[1] + menu_rect[3] * 0.5) * 2.0;
        state.on_touch(0, TouchPhase::Down, menu_px, menu_py, &mut audio);
        state.on_touch(0, TouchPhase::Up, menu_px, menu_py, &mut audio);
        assert_eq!(
            state.player.as_ref().unwrap().overlay_mode,
            ogw_engine::PlayerOverlayMode::TitleMenu
        );

        // Android Pause pauses audio AND writes auto-quicksave + quicksave.png thumbnail + system.json
        state.on_pause(&mut audio);
        assert!(state.paused);
        assert!(audio.is_paused());
        assert_eq!(state.auto_quicksave_count, 1);
        assert!(save_dir.join("quicksave.json").is_file());
        assert!(save_dir.join("quicksave.png").is_file());
        assert!(save_dir.join("system.json").is_file());

        // Android Resume restores audio playback
        state.on_resume(&mut audio);
        assert!(!state.paused);
        assert!(!audio.is_paused());

        // Safe-area top inset propagates immediately to VnPlayerCore
        state.set_top_inset_px(42.0);
        assert_eq!(state.top_inset_px, 42.0);
        assert_eq!(state.player.as_ref().unwrap().touch_hud_top_inset_px, 42.0);
        state.set_top_inset_px(-10.0);
        assert_eq!(state.top_inset_px, 0.0);

        // Save/Load horizontal swipe pagination
        {
            let p = state.player.as_mut().unwrap();
            p.open_save_slot_overlay(PlayerOverlayMode::InGame);
            p.load_slot_selected = 0;
        }
        state.dispatch_gesture(TouchGesture::SwipeLeft, &mut audio);
        assert_eq!(state.player.as_ref().unwrap().load_slot_selected, 6);
        state.dispatch_gesture(TouchGesture::SwipeRight, &mut audio);
        assert_eq!(state.player.as_ref().unwrap().load_slot_selected, 0);

        // Flowchart drag-panning via DragMove
        {
            let p = state.player.as_mut().unwrap();
            p.open_flowchart(PlayerOverlayMode::InGame);
            p.flowchart_scroll = (100.0, 50.0);
        }
        state.dispatch_gesture(
            TouchGesture::DragMove {
                dx: -40.0,
                dy: -20.0,
            },
            &mut audio,
        );
        let (sx, sy) = state.player.as_ref().unwrap().flowchart_scroll;
        assert!(sx > 100.0 && sy > 50.0, "expected pan: ({sx}, {sy})");

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dispatches_gallery_free_photo_orbit_pan_pinch_and_sns_drag_swipes() {
        let base = std::env::temp_dir().join(format!(
            "ogw_android_gallery_touch_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let d1 = base.join("disc1");
        let save_dir = base.join("saves");
        build_synthetic_disc(&d1, 1, "GalleryTouchTest");

        let mut audio = AndroidAudioBridge::new();
        let mut state = AndroidSession::new();
        state.on_resize(960, 544);
        state
            .open_config(AndroidLaunchConfig {
                disc1_path: d1,
                disc2_path: None,
                save_dir,
                override_dirs: Vec::new(),
                custom_font_path: None,
                start_script: None,
            })
            .unwrap();

        // --- Free Photo 3D Studio: DragMove orbit, TwoFingerDrag pan, PinchZoom zoom ---
        state
            .player
            .as_mut()
            .unwrap()
            .open_gallery_tab(GalleryTab::FreePhoto, PlayerOverlayMode::TitleMenu);
        state.gallery_gesture_trace.clear();

        // Single-finger drag -> 3D orbit (is_pan = false)
        state.on_touch(0, TouchPhase::Down, 400.0, 250.0, &mut audio);
        state.on_touch(0, TouchPhase::Move, 450.0, 270.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 450.0, 270.0, &mut audio);

        // Two-finger parallel pan -> 3D camera pan (is_pan = true)
        state.on_touch(0, TouchPhase::Down, 200.0, 250.0, &mut audio);
        state.on_touch(1, TouchPhase::Down, 400.0, 250.0, &mut audio);
        state.on_touch_move_batch(&[(0, 240.0, 260.0), (1, 440.0, 260.0)], &mut audio);
        state.on_touch(0, TouchPhase::Up, 240.0, 260.0, &mut audio);
        state.on_touch(1, TouchPhase::Up, 440.0, 260.0, &mut audio);

        // Two-finger spread -> PinchZoom(+)
        state.on_touch(0, TouchPhase::Down, 200.0, 250.0, &mut audio);
        state.on_touch(1, TouchPhase::Down, 400.0, 250.0, &mut audio);
        state.on_touch_move_batch(&[(0, 180.0, 250.0), (1, 420.0, 250.0)], &mut audio);
        state.on_touch(0, TouchPhase::Up, 180.0, 250.0, &mut audio);
        state.on_touch(1, TouchPhase::Up, 420.0, 250.0, &mut audio);

        // Vertical swipes in Free Photo must not open backlog; horizontal swipes are suppressed
        state.dispatch_gesture(TouchGesture::SwipeUp, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeDown, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeLeft, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeRight, &mut audio);
        assert!(!state.player.as_ref().unwrap().runtime.backlog_open);

        assert_eq!(
            state.gallery_gesture_trace,
            vec![
                GalleryGestureTrace::Drag {
                    dx: 50.0,
                    dy: 20.0,
                    is_pan: false,
                    consumed: true,
                },
                GalleryGestureTrace::Drag {
                    dx: 40.0,
                    dy: 10.0,
                    is_pan: true,
                    consumed: true,
                },
                GalleryGestureTrace::Pinch {
                    delta: 0.2,
                    consumed: true,
                },
                GalleryGestureTrace::SuppressedSwipe,
                GalleryGestureTrace::SuppressedSwipe,
                GalleryGestureTrace::SuppressedSwipe,
                GalleryGestureTrace::SuppressedSwipe,
            ]
        );

        // --- SNS Timeline: continuous drag scrolling + route switching on horizontal swipe ---
        state
            .player
            .as_mut()
            .unwrap()
            .open_gallery_tab(GalleryTab::Sns, PlayerOverlayMode::TitleMenu);
        state.gallery_gesture_trace.clear();

        state.on_touch(0, TouchPhase::Down, 480.0, 350.0, &mut audio);
        state.on_touch(0, TouchPhase::Move, 480.0, 230.0, &mut audio);
        state.on_touch(0, TouchPhase::Up, 480.0, 230.0, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeDown, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeLeft, &mut audio);
        state.dispatch_gesture(TouchGesture::SwipeRight, &mut audio);
        assert!(!state.player.as_ref().unwrap().runtime.backlog_open);

        assert_eq!(
            state.gallery_gesture_trace,
            vec![
                GalleryGestureTrace::Drag {
                    dx: 0.0,
                    dy: -120.0,
                    is_pan: false,
                    consumed: true,
                },
                GalleryGestureTrace::SuppressedSwipe,
                GalleryGestureTrace::SuppressedSwipe,
                GalleryGestureTrace::SwipeRoute(1),
                GalleryGestureTrace::SwipeRoute(-1),
            ]
        );

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn tick_reports_dirty_on_long_press_and_gamepad_repeat() {
        let mut audio = AndroidAudioBridge::new();
        let mut state = AndroidSession::new();
        assert!(!state.tick(0.05, &mut audio));

        // Long-press timer firing returns true once, then false while idle.
        state.on_touch(0, TouchPhase::Down, 200.0, 200.0, &mut audio);
        assert!(!state.tick(0.2, &mut audio));
        assert!(state.tick(0.5, &mut audio));
        assert!(!state.tick(0.05, &mut audio));
        state.on_touch(0, TouchPhase::Up, 200.0, 200.0, &mut audio);

        // Gamepad analog-stick repeat firing returns true.
        let _ = state.gamepad.update_axes(0.0, -1.0, 0.0, 0.0, 0.0, 0.0);
        assert!(!state.tick(0.05, &mut audio));
        assert!(state.tick(0.3, &mut audio));

        // Paused session never reports dirty from tick.
        state.paused = true;
        assert!(!state.tick(0.5, &mut audio));
    }
}
