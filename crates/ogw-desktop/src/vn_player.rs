use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use ogw_engine::{
    HumanFlagCategory, HumanFlagSeverity, PlayerAction, PlayerOverlayMode, RuntimeBlock,
    VnPlayerCore,
};
use ogw_gfx::SceneCompositor;
use ogw_vfs::MultiDiscMount;

use crate::audio_player::AudioPlayer;
use crate::diagnostics::DiagnosticArgs;
use crate::pmf_player::{PmfPollState, PmfVideoPlayer, PMF_VIDEO_TEXTURE_KEY};
use crate::UiLaunchOverrides;

/// Non-blocking state for the in-play Human Bug Flagger modal (`Shift+F11`).
pub struct HumanFlagModalState {
    pub open: bool,
    pub title: String,
    pub category: HumanFlagCategory,
    pub severity: HumanFlagSeverity,
    pub note: String,
    pub attach_ppsspp: bool,
    pub open_reports_after_submit: bool,
    pub submit_requested: bool,
    pub focus_note: bool,
}

impl Default for HumanFlagModalState {
    fn default() -> Self {
        Self {
            open: false,
            title: String::new(),
            category: HumanFlagCategory::PortraitAlignment,
            severity: HumanFlagSeverity::Medium,
            note: String::new(),
            attach_ppsspp: true,
            open_reports_after_submit: false,
            submit_requested: false,
            focus_note: false,
        }
    }
}

/// Desktop playable Visual Novel session wrapping the shared [`VnPlayerCore`]
/// (zero duplication with `ogw-android`) plus the optional desktop [`PmfVideoPlayer`]
/// cutscene bridge and desktop modal state.
pub struct VnSession {
    pub core: VnPlayerCore,
    pub pmf_player: PmfVideoPlayer,
    pub last_tick: Instant,
    pub chapter_picker_open: bool,
    pub chapter_filter: String,
    pub human_flag_modal: HumanFlagModalState,
    diagnostic_toast: Option<(Instant, String)>,
}

impl VnSession {
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        umd_path: &Path,
        disc2_path: Option<&PathBuf>,
        override_dirs: &[PathBuf],
        verify_crc: bool,
        start_script: Option<&str>,
        save_dir: Option<&PathBuf>,
        custom_font: Option<&Path>,
        ui_overrides: UiLaunchOverrides,
        diagnostics: &DiagnosticArgs,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut paths = vec![umd_path.to_path_buf()];
        if let Some(d2) = disc2_path {
            paths.push(d2.clone());
        }
        let config = diagnostics.config();
        config.validate_paths(&paths, None)?;
        let mount = MultiDiscMount::open_discs(&paths, override_dirs, verify_crc)?;
        let mut core =
            VnPlayerCore::open_with_diagnostics(mount, start_script, save_dir, false, config)?;
        core.debug_overlay_visible = diagnostics.debug_hud;
        if let Some(err) = core.runtime.diagnostics().stream_error() {
            return Err(err.into());
        }
        if let Some(font_path) = custom_font {
            if let Err(err) = core.set_custom_font(Some(font_path), false) {
                core.notify(format!("Custom font error: {err}"));
            }
        }
        ui_overrides.apply_to(&mut core);
        // When launching `--play` without an explicit `--script`, greet the user with the native Title Screen.
        if start_script.is_none() {
            core.overlay_mode = PlayerOverlayMode::TitleMenu;
        }

        Ok(Self {
            core,
            pmf_player: PmfVideoPlayer::new(),
            last_tick: Instant::now(),
            chapter_picker_open: false,
            chapter_filter: String::new(),
            human_flag_modal: HumanFlagModalState::default(),
            diagnostic_toast: None,
        })
    }

    pub fn dump_diagnostics(
        &mut self,
        dir: &Path,
        png: Result<Vec<u8>, Box<dyn std::error::Error>>,
    ) {
        // Preserve the JSON even if the GPU has been lost during readback.
        let message = match self
            .core
            .runtime
            .dump_report_to_dir(dir, png.as_deref().ok())
        {
            Ok(path) => match png {
                Ok(_) => format!("Saved snapshot and PNG to {}", path.display()),
                Err(err) => format!(
                    "Screenshot failed ({err}). Saved report to {}",
                    path.display()
                ),
            },
            Err(err) => format!(
                "Diagnostic snapshot failed to save in {} ({err})",
                dir.display()
            ),
        };
        eprintln!("{message}");
        self.diagnostic_toast = Some((Instant::now(), message));
    }

    /// Use a wrapping desktop toast so long absolute paths fit even on small windows.
    pub fn show_diagnostic_toast(&self, ctx: &egui::Context) {
        if let Some((start, message)) = &self.diagnostic_toast {
            if start.elapsed().as_secs_f32() < 6.0 {
                egui::Area::new("diagnostic_toast".into())
                    .anchor(egui::Align2::CENTER_TOP, [0., 40.])
                    .order(egui::Order::Foreground)
                    .interactable(false)
                    .show(ctx, |ui| {
                        egui::Frame::popup(ui.style()).show(ui, |ui| {
                            ui.set_max_width((ctx.screen_rect().width() - 40.).clamp(100., 640.));
                            ui.add(egui::Label::new(message).wrap());
                        });
                    });
            }
        }
    }

    pub fn open_human_flag_modal(&mut self) {
        if !self.human_flag_modal.open {
            self.human_flag_modal.title.clear();
            self.human_flag_modal.note.clear();
            self.human_flag_modal.submit_requested = false;
            self.human_flag_modal.open_reports_after_submit = false;
        }
        self.human_flag_modal.open = true;
        self.human_flag_modal.focus_note = true;
    }

    pub fn set_diagnostic_toast(&mut self, message: String) {
        self.diagnostic_toast = Some((Instant::now(), message));
    }

    /// Returns remaining display duration for the desktop diagnostic toast, if active.
    pub fn diagnostic_toast_remaining(&self) -> Option<Duration> {
        let (start, _) = self.diagnostic_toast.as_ref()?;
        let elapsed = start.elapsed().as_secs_f32();
        (elapsed < 6.0).then(|| Duration::from_secs_f32((6.0 - elapsed).max(0.0)))
    }

    /// Resets the frame delta clock when waking from idle sleep so a newly started fade,
    /// transition, or typewriter reveal does not jump ahead on its first frame.
    pub fn reset_idle_clock(&mut self) {
        self.last_tick = Instant::now();
    }

    pub fn notify(&mut self, msg: impl Into<String>) {
        self.core.notify(msg);
    }

    /// Steps the shared VN player core with real frame delta time, routes audio cues to `rodio`,
    /// and drives the optional live `.pmf` video/audio decoder bridge during `RuntimeBlock::Movie`.
    pub fn tick(
        &mut self,
        audio: &mut AudioPlayer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &mut SceneCompositor,
    ) -> Result<(), String> {
        let now = Instant::now();
        let dt = now.duration_since(self.last_tick).as_secs_f32().min(0.1);
        self.last_tick = now;

        self.core.tick(dt, audio)?;

        if self.core.overlay_mode == PlayerOverlayMode::InGame
            && *self.core.runtime.block() == RuntimeBlock::Movie
        {
            if let Some(movie_file) = self
                .core
                .runtime
                .state()
                .movie
                .as_ref()
                .map(|m| m.filename.clone())
            {
                let _ = self.pmf_player.ensure_ending_overlay_loaded(
                    self.core.runtime.host_mut().vfs_mut(),
                    &movie_file,
                );
                let live = self
                    .pmf_player
                    .ensure_started(self.core.runtime.host().vfs(), &movie_file);
                if live {
                    match self.pmf_player.poll(dt, audio) {
                        PmfPollState::Loading => {
                            self.core.active_video_frame_key = None;
                            self.core.movie_loading = true;
                        }
                        PmfPollState::NewFrame(frame) => {
                            self.core.movie_loading = false;
                            compositor.upsert_texture(
                                device,
                                queue,
                                PMF_VIDEO_TEXTURE_KEY,
                                frame.width,
                                frame.height,
                                &frame.rgba,
                            );
                            self.core.active_video_frame_key =
                                Some(PMF_VIDEO_TEXTURE_KEY.to_string());
                        }
                        PmfPollState::KeepCurrentFrame => {
                            self.core.movie_loading = false;
                        }
                        PmfPollState::Finished => {
                            self.core.active_video_frame_key = None;
                            self.core.movie_loading = false;
                            let _ = self.core.runtime.skip_movie();
                            self.core.dispatch_audio(audio);
                        }
                        PmfPollState::FallbackCard => {
                            self.core.active_video_frame_key = None;
                            self.core.movie_loading = false;
                        }
                    }
                } else {
                    self.core.active_video_frame_key = None;
                    self.core.movie_loading = false;
                }
            }
        } else if self.pmf_player.is_decoding_live()
            || self.pmf_player.has_ending_overlay()
            || self.core.active_video_frame_key.is_some()
            || self.core.movie_loading
        {
            self.pmf_player.stop(audio);
            self.core.active_video_frame_key = None;
            self.core.movie_loading = false;
        }

        Ok(())
    }

    pub fn stop_movie(&mut self, audio: &mut AudioPlayer) {
        self.pmf_player.stop(audio);
        self.core.active_video_frame_key = None;
        self.core.movie_loading = false;
    }

    pub fn toggle_movie_pause(&mut self, audio: &AudioPlayer) {
        if self.pmf_player.is_decoding_live() {
            let paused = self.pmf_player.toggle_pause(audio);
            self.notify(if paused {
                "Cutscene Paused (P to resume)"
            } else {
                "Cutscene Resumed"
            });
        }
    }

    pub fn refresh_gpu_thumbnail(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        compositor: &SceneCompositor,
    ) {
        self.core.refresh_gpu_thumbnail(device, queue, compositor);
    }

    pub fn quick_save(&mut self) {
        self.core.quick_save();
    }

    pub fn quick_load(&mut self, audio: &mut AudioPlayer) {
        self.stop_movie(audio);
        self.core.quick_load(audio);
    }

    pub fn switch_next_disc(&mut self, audio: &mut AudioPlayer) {
        self.stop_movie(audio);
        self.core.switch_next_disc(audio);
    }

    fn active_movie_key(&self) -> Option<(String, usize, usize)> {
        if self.core.overlay_mode == PlayerOverlayMode::InGame
            && *self.core.runtime.block() == RuntimeBlock::Movie
        {
            let filename = self.core.runtime.state().movie.as_ref()?.filename.clone();
            let vm = self.core.runtime.vm().state();
            Some((filename, vm.script_id, vm.pc))
        } else {
            None
        }
    }

    fn stop_movie_if_changed(
        &mut self,
        prev_movie: Option<(String, usize, usize)>,
        audio: &mut AudioPlayer,
    ) {
        if let Some(prev) = prev_movie {
            if self.active_movie_key().as_ref() != Some(&prev) {
                self.stop_movie(audio);
            }
        }
    }

    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut AudioPlayer) {
        let prev_movie = self.active_movie_key();
        match action {
            PlayerAction::ToggleSaveModal => {
                if self.core.overlay_mode == PlayerOverlayMode::SaveSlot
                    || self.core.overlay_mode == PlayerOverlayMode::LoadSlot
                {
                    self.core
                        .handle_action(PlayerAction::ToggleSaveModal, audio);
                } else {
                    let ret = if self.core.overlay_mode == PlayerOverlayMode::Gen3Hub {
                        PlayerOverlayMode::Gen3Hub
                    } else {
                        PlayerOverlayMode::InGame
                    };
                    self.core.open_save_slot_overlay(ret);
                }
            }
            PlayerAction::SwitchDisc => {
                self.switch_next_disc(audio);
            }
            other => {
                self.core.handle_action(other, audio);
            }
        }
        self.stop_movie_if_changed(prev_movie, audio);
    }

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
        audio: &AudioPlayer,
    ) {
        self.core.render_scene_with_audio(
            device,
            queue,
            encoder,
            target_view,
            compositor,
            surface_w,
            surface_h,
            top_inset_px,
            Some(audio),
        );
    }

    pub fn handle_cursor_moved(&mut self, px: f32, py: f32) {
        self.core.handle_pointer_moved(px, py);
    }

    pub fn handle_left_click(&mut self, px: f32, py: f32, audio: &mut AudioPlayer) {
        let prev_movie = self.active_movie_key();
        let _ = self.core.handle_pointer_tap(px, py, audio);
        self.stop_movie_if_changed(prev_movie, audio);
    }

    pub fn handle_mouse_wheel(&mut self, delta_lines: i32, audio: &mut AudioPlayer) {
        self.core.handle_mouse_wheel(delta_lines, audio);
    }

    pub fn handle_pointer_drag(&mut self, dx_px: f32, dy_px: f32, is_pan: bool) -> bool {
        self.core.handle_pointer_drag(dx_px, dy_px, is_pan)
    }

    pub fn pan_flowchart(&mut self, dx_virtual: f32, dy_virtual: f32) {
        self.core.pan_flowchart(dx_virtual, dy_virtual);
    }

    #[allow(dead_code)]
    pub fn scroll_backlog(&mut self, delta_lines: isize) {
        self.core.scroll_backlog(delta_lines);
    }
}
