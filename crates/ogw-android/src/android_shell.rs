use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use android_activity::input::{InputEvent, KeyAction, Keycode, MotionAction};
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent, WindowManagerFlags};
use jni::objects::{JClass, JString};
use jni::EnvUnowned;
use ogw_engine::PlayerAction;
use ogw_gfx::SceneCompositor;
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

use crate::audio::AndroidAudioBridge;
use crate::gesture::TouchPhase;
use crate::session::{AndroidLaunchConfig, AndroidPlayerState};

#[derive(Default)]
struct PendingJniCommands {
    launch_config: Option<AndroidLaunchConfig>,
    disc2_path: Option<PathBuf>,
    request_disc_switch: bool,
}

fn jni_queue() -> &'static Mutex<PendingJniCommands> {
    static QUEUE: OnceLock<Mutex<PendingJniCommands>> = OnceLock::new();
    QUEUE.get_or_init(|| Mutex::new(PendingJniCommands::default()))
}

fn read_jstring<'local>(env: &mut jni::Env<'local>, s: &JString<'local>) -> Option<String> {
    if s.is_null() {
        return None;
    }
    s.try_to_string(env).ok()
}

/// JNI entrypoint invoked by Kotlin `MainActivity` once the user selects a `.iso` or UMD folder
/// via Android Storage Access Framework (SAF).
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeSetLaunchPaths<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    disc1_path: JString<'local>,
    disc2_path: JString<'local>,
    save_dir: JString<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let Some(d1) = read_jstring(env, &disc1_path).filter(|s| !s.is_empty()) else {
            return Ok(());
        };
        let d2 = read_jstring(env, &disc2_path)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        let save = read_jstring(env, &save_dir)
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/data/local/tmp/ogw_saves"));

        if let Ok(mut q) = jni_queue().lock() {
            q.launch_config = Some(AndroidLaunchConfig {
                disc1_path: PathBuf::from(d1),
                disc2_path: d2,
                save_dir: save,
                start_script: None,
            });
        }
        Ok(())
    });
}

/// JNI entrypoint invoked by Kotlin `MainActivity` to attach a second disc at runtime.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeSetDisc2Path<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    disc2_path: JString<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        if let Some(d2) = read_jstring(env, &disc2_path).filter(|s| !s.is_empty()) {
            if let Ok(mut q) = jni_queue().lock() {
                q.disc2_path = Some(PathBuf::from(d2));
            }
        }
        Ok(())
    });
}

/// JNI entrypoint invoked by Kotlin `MainActivity` to trigger a Disc 1 ↔ Disc 2 hot-swap.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeTriggerDiscSwitch(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    if let Ok(mut q) = jni_queue().lock() {
        q.request_disc_switch = true;
    }
}

struct AndroidGpuContext {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    compositor: SceneCompositor,
}

impl AndroidGpuContext {
    fn from_native_window(window: &ndk::native_window::NativeWindow) -> Result<Self, String> {
        let width = window.width().max(1) as u32;
        let height = window.height().max(1) as u32;

        // Try Vulkan first, falling back cleanly to OpenGL ES on older mobile GPUs.
        let mut last_err = String::new();
        for backends in [wgpu::Backends::VULKAN, wgpu::Backends::GL] {
            match Self::try_init(window, width, height, backends) {
                Ok(ctx) => return Ok(ctx),
                Err(err) => {
                    log::warn!("wgpu init failed for backend {backends:?}: {err}");
                    last_err = err;
                }
            }
        }
        Err(format!(
            "failed to initialize Vulkan or GLES wgpu surface: {last_err}"
        ))
    }

    fn try_init(
        window: &ndk::native_window::NativeWindow,
        width: u32,
        height: u32,
        backends: wgpu::Backends,
    ) -> Result<Self, String> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends,
            ..Default::default()
        });
        let raw_window_handle =
            RawWindowHandle::AndroidNdk(AndroidNdkWindowHandle::new(window.ptr().cast()));
        let raw_display_handle = RawDisplayHandle::Android(AndroidDisplayHandle::new());
        let surface = unsafe {
            instance
                .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                    raw_display_handle,
                    raw_window_handle,
                })
                .map_err(|e| e.to_string())?
        };
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .ok_or_else(|| format!("no compatible adapter for {backends:?}"))?;

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("ogw-android-device"),
                required_features: wgpu::Features::empty(),
                required_limits:
                    wgpu::Limits::downlevel_webgl2_defaults().using_resolution(adapter.limits()),
                memory_hints: Default::default(),
            },
            None,
        ))
        .map_err(|e| e.to_string())?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| f.is_srgb())
            .or_else(|| caps.formats.first().copied())
            .ok_or_else(|| "surface reported 0 formats".to_string())?;

        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width,
            height,
            present_mode: wgpu::PresentMode::Fifo,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let compositor = SceneCompositor::new(&device, &queue, format);
        Ok(Self {
            surface,
            device,
            queue,
            config,
            compositor,
        })
    }

    fn resize(&mut self, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.config.width != w || self.config.height != h {
            self.config.width = w;
            self.config.height = h;
            self.surface.configure(&self.device, &self.config);
        }
    }
}

/// Native Android `android_main` entrypoint driven by `android-activity` (`GameActivity` / `NativeActivity`).
#[no_mangle]
pub fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("OpenGuyzware"),
    );
    app.set_window_flags(
        WindowManagerFlags::KEEP_SCREEN_ON | WindowManagerFlags::FULLSCREEN,
        WindowManagerFlags::empty(),
    );

    let mut state = AndroidPlayerState::new();
    let mut audio = AndroidAudioBridge::new();
    let mut gpu: Option<AndroidGpuContext> = None;
    let mut should_exit = false;
    let mut last_frame = Instant::now();

    while !should_exit {
        // 1. Drain any JNI commands queued by Kotlin MainActivity (SAF disc picker / Disc 2 / switch)
        if let Ok(mut q) = jni_queue().lock() {
            if let Some(cfg) = q.launch_config.take() {
                let show_title = cfg.start_script.is_none();
                match state.open_config(cfg) {
                    Ok(()) => {
                        if show_title {
                            state.enter_title_screen(&mut audio);
                        }
                    }
                    Err(err) => {
                        log::error!("Failed to open UMD config: {err}");
                        state.last_error = Some(err);
                    }
                }
            }
            if let Some(d2) = q.disc2_path.take() {
                if let Err(err) = state.attach_disc2(d2) {
                    log::error!("Failed to attach Disc 2: {err}");
                }
            }
            if q.request_disc_switch {
                q.request_disc_switch = false;
                state.handle_action(PlayerAction::SwitchDisc, &mut audio);
            }
        }

        // 2. Poll Android lifecycle & input events
        let timeout = if state.paused || gpu.is_none() {
            Some(Duration::from_millis(50))
        } else {
            Some(Duration::from_millis(8))
        };

        app.poll_events(timeout, |event| {
            if let PollEvent::Main(main_event) = event {
                match main_event {
                    MainEvent::InitWindow { .. } => {
                        if let Some(win) = app.native_window() {
                            let w = win.width().max(1) as u32;
                            let h = win.height().max(1) as u32;
                            state.on_resize(w, h);
                            match AndroidGpuContext::from_native_window(&win) {
                                Ok(ctx) => gpu = Some(ctx),
                                Err(err) => {
                                    log::error!("Android wgpu init failed: {err}");
                                    state.last_error = Some(err);
                                }
                            }
                        }
                    }
                    MainEvent::TerminateWindow { .. } => {
                        gpu = None;
                    }
                    MainEvent::WindowResized { .. } | MainEvent::ContentRectChanged { .. } => {
                        if let Some(win) = app.native_window() {
                            let w = win.width().max(1) as u32;
                            let h = win.height().max(1) as u32;
                            state.on_resize(w, h);
                            if let Some(ref mut g) = gpu {
                                g.resize(w, h);
                            }
                        }
                    }
                    MainEvent::Pause | MainEvent::LostFocus => {
                        state.on_pause(&mut audio);
                    }
                    MainEvent::Resume { .. } | MainEvent::GainedFocus => {
                        state.on_resume(&mut audio);
                    }
                    MainEvent::Destroy => {
                        state.on_pause(&mut audio);
                        should_exit = true;
                    }
                    MainEvent::InputAvailable => {
                        drain_android_input(&app, &mut state, &mut audio);
                    }
                    _ => {}
                }
            }
        });

        drain_android_input(&app, &mut state, &mut audio);

        if should_exit {
            break;
        }

        // 3. Tick simulation and render frame via shared SceneCompositor
        let now = Instant::now();
        let dt = now.duration_since(last_frame).as_secs_f32().min(0.1);
        last_frame = now;

        state.tick(dt, &mut audio);

        if !state.paused {
            if let Some(ref mut g) = gpu {
                match g.surface.get_current_texture() {
                    Ok(frame) => {
                        let view = frame
                            .texture
                            .create_view(&wgpu::TextureViewDescriptor::default());
                        let mut encoder =
                            g.device
                                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                                    label: Some("ogw-android-encoder"),
                                });
                        state.render_frame(
                            &g.device,
                            &g.queue,
                            &mut encoder,
                            &view,
                            &mut g.compositor,
                            &audio,
                        );
                        g.queue.submit(Some(encoder.finish()));
                        frame.present();
                    }
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        g.surface.configure(&g.device, &g.config);
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        log::error!("wgpu surface out of memory; shutting down");
                        should_exit = true;
                    }
                    Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => {}
                }
            }
        }
    }
}

fn drain_android_input(
    app: &AndroidApp,
    state: &mut AndroidPlayerState,
    audio: &mut AndroidAudioBridge,
) {
    let Ok(mut iter) = app.input_events_iter() else {
        return;
    };
    loop {
        if !iter.next(|event| match event {
            InputEvent::MotionEvent(me) => {
                let action = me.action();
                let ptr_idx = me.pointer_index();
                match action {
                    MotionAction::Down | MotionAction::PointerDown => {
                        let p = me.pointer_at_index(ptr_idx);
                        state.on_touch(p.pointer_id(), TouchPhase::Down, p.x(), p.y(), audio);
                    }
                    MotionAction::Up | MotionAction::PointerUp => {
                        let p = me.pointer_at_index(ptr_idx);
                        state.on_touch(p.pointer_id(), TouchPhase::Up, p.x(), p.y(), audio);
                    }
                    MotionAction::Move => {
                        for p in me.pointers() {
                            state.on_touch(p.pointer_id(), TouchPhase::Move, p.x(), p.y(), audio);
                        }
                    }
                    MotionAction::Cancel => {
                        state.on_touch(0, TouchPhase::Cancel, 0.0, 0.0, audio);
                    }
                    _ => {}
                }
                InputStatus::Handled
            }
            InputEvent::KeyEvent(ke) => {
                if ke.action() == KeyAction::Down {
                    if let Some(act) = map_android_keycode(ke.key_code()) {
                        state.handle_action(act, audio);
                        return InputStatus::Handled;
                    }
                }
                InputStatus::Unhandled
            }
            _ => InputStatus::Unhandled,
        }) {
            break;
        }
    }
}

fn map_android_keycode(code: Keycode) -> Option<PlayerAction> {
    match code {
        Keycode::ButtonA | Keycode::DpadCenter | Keycode::Enter | Keycode::Space => {
            Some(PlayerAction::Advance)
        }
        Keycode::ButtonB | Keycode::Back | Keycode::Escape => Some(PlayerAction::CancelOrHideUi),
        Keycode::ButtonY => Some(PlayerAction::ToggleAuto),
        Keycode::ButtonX => Some(PlayerAction::ToggleInventory),
        Keycode::DpadUp => Some(PlayerAction::NavigateUp),
        Keycode::DpadDown => Some(PlayerAction::NavigateDown),
        Keycode::DpadLeft => Some(PlayerAction::NavigateLeft),
        Keycode::DpadRight => Some(PlayerAction::NavigateRight),
        Keycode::ButtonL1 => Some(PlayerAction::ToggleBacklog),
        Keycode::ButtonR1 => Some(PlayerAction::ToggleSkipRead),
        Keycode::ButtonStart => Some(PlayerAction::QuickSave),
        Keycode::ButtonSelect => Some(PlayerAction::QuickLoad),
        _ => None,
    }
}
