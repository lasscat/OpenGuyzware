use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use android_activity::input::{Axis, InputEvent, KeyAction, MotionAction};
use android_activity::{AndroidApp, InputStatus, MainEvent, PollEvent, WindowManagerFlags};
use jni::objects::{JClass, JObject, JString, JValue};
use jni::sys::jboolean;
use jni::{EnvUnowned, JavaVM};
use ogw_engine::PlayerAction;
use ogw_gfx::{SceneCompositor, TouchHudButton};
use raw_window_handle::{
    AndroidDisplayHandle, AndroidNdkWindowHandle, RawDisplayHandle, RawWindowHandle,
};

use crate::audio::AndroidAudioBridge;
use crate::gamepad::map_android_raw_keycode;
use crate::gesture::TouchPhase;
use crate::movie::PreparedAndroidMovie;
use crate::session::{AndroidLaunchConfig, AndroidPlayerState};

#[derive(Default)]
struct PendingJniCommands {
    launch_config: Option<AndroidLaunchConfig>,
    disc2_path: Option<PathBuf>,
    override_dir: Option<PathBuf>,
    community_patch: Option<PathBuf>,
    custom_font: Option<Option<PathBuf>>,
    request_disc_switch: bool,
    request_library_picker: bool,
    movie_finished: Option<bool>,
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
                override_dirs: Vec::new(),
                custom_font_path: None,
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

/// JNI entrypoint invoked by Kotlin `MainActivity` to attach or clear a loose-file mod /
/// fan-translation override directory staged via Android SAF.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeSetOverrideDir<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    override_dir: JString<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let dir = read_jstring(env, &override_dir)
            .map(|s| PathBuf::from(s.trim()))
            .unwrap_or_default();
        if let Ok(mut q) = jni_queue().lock() {
            q.override_dir = Some(dir);
        }
        Ok(())
    });
}

/// JNI entrypoint invoked by Kotlin `MainActivity` to non-destructively install a downloaded
/// community language patch (`.zip`, `.xdelta`, `.patch`, `.ppf`, `.bps`, `.ups`, `.ips`, `.json`)
/// staged via Android SAF.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeInstallCommunityPatch<
    'local,
>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    patch_path: JString<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        if let Some(path) = read_jstring(env, &patch_path)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
        {
            if let Ok(mut q) = jni_queue().lock() {
                q.community_patch = Some(PathBuf::from(path));
            }
        }
        Ok(())
    });
}

/// JNI entrypoint invoked by Kotlin `MainActivity` to apply or reset a custom `.ttf`/`.otf` font
/// staged via Android SAF.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeSetCustomFont<'local>(
    mut unowned_env: EnvUnowned<'local>,
    _class: JClass<'local>,
    font_path: JString<'local>,
) {
    let _ = unowned_env.with_env(|env| -> jni::errors::Result<()> {
        let font = read_jstring(env, &font_path)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from);
        if let Ok(mut q) = jni_queue().lock() {
            q.custom_font = Some(font);
        }
        Ok(())
    });
}

/// JNI entrypoint invoked by Kotlin `MainActivity` (or native UI) to open the SAF Library/Mod picker.
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeOpenLibraryPicker(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
) {
    if let Ok(mut q) = jni_queue().lock() {
        q.request_library_picker = true;
    }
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

/// JNI entrypoint invoked by Kotlin `PmfMediaCodecPlayer` when native cutscene playback ends,
/// is skipped by tap (`completed = true`), or fails to initialize (`completed = false` -> fallback card).
#[no_mangle]
pub extern "system" fn Java_dev_openguyzware_android_MainActivity_nativeOnMovieFinished(
    _env: EnvUnowned<'_>,
    _class: JClass<'_>,
    completed: jboolean,
) {
    if let Ok(mut q) = jni_queue().lock() {
        q.movie_finished = Some(completed);
    }
}

/// Invokes Kotlin `MainActivity.openLibraryPickerFromNative()` via JNI.
fn call_kotlin_open_library_picker(app: &AndroidApp) {
    let vm_ptr = app.vm_as_ptr();
    let act_ptr = app.activity_as_ptr();
    if vm_ptr.is_null() || act_ptr.is_null() {
        return;
    }
    let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, act_ptr.cast()) };
        let _ = env.call_method(
            &activity,
            jni::jni_str!("openLibraryPickerFromNative"),
            jni::jni_sig!("()V"),
            &[],
        );
        Ok(())
    });
}

/// Invokes Kotlin `MainActivity.startPmfMovieFromNative(videoPath, audioPath, width, height, volume)` via JNI.
fn call_kotlin_start_pmf_movie(app: &AndroidApp, movie: &PreparedAndroidMovie, volume: f32) {
    let vm_ptr = app.vm_as_ptr();
    let act_ptr = app.activity_as_ptr();
    if vm_ptr.is_null() || act_ptr.is_null() {
        return;
    }
    let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) };
    let video_str = movie.video_packets_path.to_string_lossy().into_owned();
    let audio_str = movie
        .effective_audio_path()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let w = i32::from(movie.width);
    let h = i32::from(movie.height);

    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, act_ptr.cast()) };
        let j_video = env.new_string(&video_str)?;
        let j_audio = env.new_string(&audio_str)?;
        let _ = env.call_method(
            &activity,
            jni::jni_str!("startPmfMovieFromNative"),
            jni::jni_sig!("(Ljava/lang/String;Ljava/lang/String;IIF)V"),
            &[
                JValue::Object(&j_video),
                JValue::Object(&j_audio),
                JValue::Int(w),
                JValue::Int(h),
                JValue::Float(volume),
            ],
        );
        Ok(())
    });
}

/// Invokes Kotlin `MainActivity.stopPmfMovieFromNative()` via JNI.
fn call_kotlin_stop_pmf_movie(app: &AndroidApp) {
    let vm_ptr = app.vm_as_ptr();
    let act_ptr = app.activity_as_ptr();
    if vm_ptr.is_null() || act_ptr.is_null() {
        return;
    }
    let vm = unsafe { JavaVM::from_raw(vm_ptr.cast()) };
    let _ = vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        let activity = unsafe { JObject::from_raw(env, act_ptr.cast()) };
        let _ = env.call_method(
            &activity,
            jni::jni_str!("stopPmfMovieFromNative"),
            jni::jni_sig!("()V"),
            &[],
        );
        Ok(())
    });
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
    let mut dirty = true;
    let mut last_frame = Instant::now();

    while !should_exit {
        // 1. Drain any JNI commands queued by Kotlin MainActivity (SAF disc/mod/font pickers, movie finish)
        if let Ok(mut q) = jni_queue().lock() {
            if let Some(cfg) = q.launch_config.take() {
                dirty = true;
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
                dirty = true;
                if let Err(err) = state.attach_disc2(d2) {
                    log::error!("Failed to attach Disc 2: {err}");
                }
            }
            if let Some(ov_dir) = q.override_dir.take() {
                dirty = true;
                if let Err(err) = state.set_override_dir(ov_dir) {
                    log::error!("Failed to set override dir: {err}");
                }
            }
            if let Some(patch_path) = q.community_patch.take() {
                dirty = true;
                if let Err(err) = state.install_community_patch(patch_path) {
                    log::error!("Failed to install community patch: {err}");
                    state.last_error = Some(err);
                }
            }
            if let Some(font_opt) = q.custom_font.take() {
                dirty = true;
                if let Err(err) = state.set_custom_font(font_opt) {
                    log::error!("Failed to set custom font: {err}");
                }
            }
            if q.request_disc_switch {
                q.request_disc_switch = false;
                dirty = true;
                state.handle_action(PlayerAction::SwitchDisc, &mut audio);
            }
            if q.request_library_picker {
                q.request_library_picker = false;
                dirty = true;
                state.request_library_picker();
            }
            if let Some(completed) = q.movie_finished.take() {
                dirty = true;
                state.on_movie_finished(completed, &mut audio);
            }
        }

        // Open Kotlin SAF Library / Mod Picker when requested from Title Screen or JNI
        if state.take_library_picker_request() {
            dirty = true;
            if state.is_movie_playing_externally() {
                call_kotlin_stop_pmf_movie(&app);
            }
            call_kotlin_open_library_picker(&app);
        }

        // 2. Poll Android lifecycle & input events (sleep ~75ms when static/idle, waking immediately on events)
        let active_redraw = dirty || state.needs_continuous_redraw();
        let (timeout, slept_idle) = if state.paused || gpu.is_none() {
            (Some(Duration::from_millis(50)), true)
        } else if active_redraw || state.has_active_input_timers() {
            (Some(Duration::from_millis(8)), false)
        } else {
            (Some(Duration::from_millis(75)), true)
        };

        app.poll_events(timeout, |event| {
            if let PollEvent::Main(main_event) = event {
                match main_event {
                    MainEvent::InitWindow { .. } => {
                        dirty = true;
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
                        dirty = true;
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
                        if let Some(ref g) = gpu {
                            state.refresh_gpu_thumbnail(&g.device, &g.queue, &g.compositor);
                        }
                        state.on_pause(&mut audio);
                    }
                    MainEvent::Resume { .. } | MainEvent::GainedFocus => {
                        dirty = true;
                        last_frame = Instant::now();
                        state.on_resume(&mut audio);
                    }
                    MainEvent::Destroy => {
                        if state.is_movie_playing_externally() {
                            call_kotlin_stop_pmf_movie(&app);
                        }
                        state.on_pause(&mut audio);
                        should_exit = true;
                    }
                    MainEvent::InputAvailable => {
                        if drain_android_input(&app, &mut state, &mut audio, gpu.as_ref()) {
                            dirty = true;
                        }
                    }
                    _ => {}
                }
            }
        });

        if drain_android_input(&app, &mut state, &mut audio, gpu.as_ref()) {
            dirty = true;
        }

        if should_exit {
            break;
        }

        // 3. Tick simulation and hand off any newly triggered `.pmf` cutscene to Kotlin MediaCodec
        let now = Instant::now();
        let max_dt = if slept_idle { 1.0 / 60.0 } else { 0.1 };
        let dt = now.duration_since(last_frame).as_secs_f32().min(max_dt);
        last_frame = now;

        let was_animating = state.needs_continuous_redraw();
        if state.tick(dt, &mut audio) {
            dirty = true;
        }

        if !state.paused {
            if let Some((prepared, volume)) = state.poll_pending_android_movie() {
                dirty = true;
                call_kotlin_start_pmf_movie(&app, &prepared, volume);
            }
        }

        // 4. Render frame via shared SceneCompositor only when dirty or animating
        let should_render = dirty || was_animating || state.needs_continuous_redraw();
        if should_render && !state.paused && !state.is_movie_playing_externally() {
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
                        dirty = false;
                    }
                    Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                        g.surface.configure(&g.device, &g.config);
                        dirty = true;
                    }
                    Err(wgpu::SurfaceError::OutOfMemory) => {
                        log::error!("wgpu surface out of memory; shutting down");
                        should_exit = true;
                    }
                    Err(wgpu::SurfaceError::Timeout | wgpu::SurfaceError::Other) => {
                        dirty = true;
                    }
                }
            }
        }
    }
}

fn drain_android_input(
    app: &AndroidApp,
    state: &mut AndroidPlayerState,
    audio: &mut AndroidAudioBridge,
    gpu: Option<&AndroidGpuContext>,
) -> bool {
    let Ok(mut iter) = app.input_events_iter() else {
        return false;
    };
    let mut handled_any = false;
    loop {
        if !iter.next(|event| match event {
            InputEvent::MotionEvent(me) => {
                handled_any = true;
                // Detect hardware joystick / gamepad analog stick + L2/R2 trigger motion events
                let src = u32::from(me.source());
                let is_joystick =
                    (src & 0x0100_0010) == 0x0100_0010 || (src & 0x0000_0401) == 0x0000_0401;
                if is_joystick && me.action() == MotionAction::Move {
                    if let Some(p) = me.pointers().next() {
                        let sx = p.axis_value(Axis::X);
                        let sy = p.axis_value(Axis::Y);
                        let hx = p.axis_value(Axis::HatX);
                        let hy = p.axis_value(Axis::HatY);
                        let l2 = p.axis_value(Axis::Ltrigger).max(p.axis_value(Axis::Brake));
                        let r2 = p.axis_value(Axis::Rtrigger).max(p.axis_value(Axis::Gas));
                        state.on_gamepad_axes(sx, sy, hx, hy, l2, r2, audio);
                        return InputStatus::Handled;
                    }
                }

                let action = me.action();
                let ptr_idx = me.pointer_index();
                match action {
                    MotionAction::Down | MotionAction::PointerDown => {
                        let p = me.pointer_at_index(ptr_idx);
                        state.on_touch(p.pointer_id(), TouchPhase::Down, p.x(), p.y(), audio);
                    }
                    MotionAction::Up | MotionAction::PointerUp => {
                        let p = me.pointer_at_index(ptr_idx);
                        // Refresh GPU thumbnail only when tapping Menu or QuickSave HUD pills
                        // instead of stalling the GPU on every top-bar touch.
                        if matches!(
                            state.hit_test_touch_hud_button(p.x(), p.y()),
                            Some(TouchHudButton::Menu | TouchHudButton::QuickSave)
                        ) {
                            if let Some(g) = gpu {
                                state.refresh_gpu_thumbnail(&g.device, &g.queue, &g.compositor);
                            }
                        }
                        state.on_touch(p.pointer_id(), TouchPhase::Up, p.x(), p.y(), audio);
                    }
                    MotionAction::Move => {
                        let mut updates = [(0i32, 0.0f32, 0.0f32); 8];
                        let mut count = 0;
                        for p in me.pointers() {
                            if count < updates.len() {
                                updates[count] = (p.pointer_id(), p.x(), p.y());
                                count += 1;
                            }
                        }
                        if count > 0 {
                            state.on_touch_move_batch(&updates[..count], audio);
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
                    let raw: i32 = u32::from(ke.key_code()) as i32;
                    if let Some(act) = map_android_raw_keycode(raw) {
                        handled_any = true;
                        if matches!(act, PlayerAction::QuickSave | PlayerAction::ToggleSaveModal) {
                            if let Some(g) = gpu {
                                state.refresh_gpu_thumbnail(&g.device, &g.queue, &g.compositor);
                            }
                        }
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
    handled_any
}
