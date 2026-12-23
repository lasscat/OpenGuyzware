use std::path::PathBuf;

use ogw_engine::{PlayerAction, VnPlayerCore};
use ogw_gfx::{SceneCompositor, ViewportRect};
use ogw_vfs::MultiDiscMount;

use crate::audio::AndroidAudioBridge;
use crate::gesture::{TouchGesture, TouchGestureRecognizer, TouchPhase};

/// Launch configuration handed from Kotlin `MainActivity` (Storage Access Framework `.iso`/folder
/// picker + app-local save directory) into the native `ogw-android` shell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AndroidLaunchConfig {
    pub disc1_path: PathBuf,
    pub disc2_path: Option<PathBuf>,
    pub save_dir: PathBuf,
    pub start_script: Option<String>,
}

/// Platform-independent Android player session state integrating:
/// - Shared [`VnPlayerCore`] (rendering, virtual `480×272` hit-testing, glyph atlas, audio cues)
/// - Mobile [`TouchGestureRecognizer`] (tap, two-finger tap, long-press, swipe backlog)
/// - Android lifecycle handling (`on_pause` with audio pause + auto-quicksave, `on_resume`, `on_resize`)
pub struct AndroidPlayerState {
    pub player: Option<VnPlayerCore>,
    pub gestures: TouchGestureRecognizer,
    pub surface_size: (u32, u32),
    pub paused: bool,
    pub auto_quicksave_count: usize,
    pub last_error: Option<String>,
}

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
            surface_size: (1280, 720),
            paused: false,
            auto_quicksave_count: 0,
            last_error: None,
        }
    }

    /// Mounts 1 or 2 discs from [`AndroidLaunchConfig`] and opens the shared [`VnPlayerCore`]
    /// with the mobile touch HUD bar enabled.
    pub fn open_config(&mut self, cfg: AndroidLaunchConfig) -> Result<(), String> {
        let mut paths = vec![cfg.disc1_path];
        if let Some(d2) = cfg.disc2_path {
            paths.push(d2);
        }
        let mount = MultiDiscMount::open_discs(&paths, &[], false).map_err(|e| e.to_string())?;
        let mut core = VnPlayerCore::open(
            mount,
            cfg.start_script.as_deref(),
            Some(&cfg.save_dir),
            true, // enable slim mobile touch HUD bar
        )
        .map_err(|e| e.to_string())?;
        core.last_viewport = ViewportRect::fit_aspect(self.surface_size.0, self.surface_size.1);
        self.player = Some(core);
        self.last_error = None;
        Ok(())
    }

    /// Dynamically attaches a Disc 2 image/folder selected while already running.
    pub fn attach_disc2(&mut self, path: PathBuf) -> Result<(), String> {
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

    /// Handles Android `MainEvent::Pause` / `LostFocus`: pauses audio, persists shared `system.json`,
    /// and writes an automatic quicksave so progress is never lost if Android kills the background app.
    pub fn on_pause(&mut self, audio: &mut AndroidAudioBridge) {
        self.paused = true;
        audio.pause();
        self.gestures.reset();
        if let Some(ref mut player) = self.player {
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

    /// Dispatches a recognized [`TouchGesture`] to [`VnPlayerCore`].
    pub fn dispatch_gesture(&mut self, gesture: TouchGesture, audio: &mut AndroidAudioBridge) {
        let Some(ref mut player) = self.player else {
            return;
        };
        match gesture {
            TouchGesture::Hover { x, y } => {
                player.handle_pointer_moved(x, y);
            }
            TouchGesture::Tap { x, y } => {
                let _ = player.handle_pointer_tap(x, y, audio);
            }
            TouchGesture::TwoFingerTap | TouchGesture::LongPress => {
                player.handle_action(PlayerAction::ToggleUiHidden, audio);
            }
            TouchGesture::SwipeUp => {
                player.handle_action(PlayerAction::ScrollBacklog(1), audio);
            }
            TouchGesture::SwipeDown => {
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
        }
    }

    /// Dispatches a hardware key or Android gamepad action.
    pub fn handle_action(&mut self, action: PlayerAction, audio: &mut AndroidAudioBridge) {
        if let Some(ref mut player) = self.player {
            player.handle_action(action, audio);
        }
    }

    /// Advances long-press timers and ticks [`VnPlayerCore`] when active and unpaused.
    pub fn tick(&mut self, dt_seconds: f32, audio: &mut AndroidAudioBridge) {
        if self.paused {
            return;
        }
        if let Some(gesture) = self.gestures.tick(dt_seconds) {
            self.dispatch_gesture(gesture, audio);
        }
        if let Some(ref mut player) = self.player {
            if let Err(err) = player.tick(dt_seconds, audio) {
                self.last_error = Some(err);
            }
        }
    }

    /// Renders the active VN scene (or native Title / Flowchart / Gallery / Settings overlay) via
    /// the shared `SceneCompositor` pipeline.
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
        build_synthetic_disc(&d1, 1, "Androidテスト１");
        build_synthetic_disc(&d2, 2, "Androidテスト２");

        let mut audio = AndroidAudioBridge::new();
        let mut state = AndroidPlayerState::new();
        state.on_resize(960, 544); // exact 2x PSP virtual scale
        state
            .open_config(AndroidLaunchConfig {
                disc1_path: d1,
                disc2_path: Some(d2),
                save_dir: save_dir.clone(),
                start_script: None,
            })
            .unwrap();

        state.tick(0.05, &mut audio);
        assert_eq!(
            *state.player.as_ref().unwrap().runtime.block(),
            RuntimeBlock::Dialogue
        );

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

        // Tap MENU touch HUD button -> opens native Title Screen & Main Menu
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

        // Android Pause pauses audio AND writes auto-quicksave + system.json
        state.on_pause(&mut audio);
        assert!(state.paused);
        assert!(audio.is_paused());
        assert_eq!(state.auto_quicksave_count, 1);
        assert!(save_dir.join("quicksave.json").is_file());
        assert!(save_dir.join("system.json").is_file());

        // Android Resume restores audio playback
        state.on_resume(&mut audio);
        assert!(!state.paused);
        assert!(!audio.is_paused());

        let _ = std::fs::remove_dir_all(&base);
    }
}
