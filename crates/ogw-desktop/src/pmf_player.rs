use std::io::{Read, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};

use ogw_vfs::MountedVfs;
use ogw_video::{
    apply_luma_alpha_to_rgba, is_usm, wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind,
    UsmAlphaInfo, UsmAudioCodec, UsmDemuxer, UsmVideoCodec, PTS_CLOCK_HZ, USM_CHUNK_HEADER_SIZE,
};

use crate::audio_player::AudioPlayer;

/// Stable GPU texture key used in `SceneCompositor::upsert_texture` for live PMF video frames.
pub const PMF_VIDEO_TEXTURE_KEY: &str = "__ogw_pmf_video_frame__";

/// Standard Sony PSP PMF frame interval (`1001 / 30000` = NTSC 29.97 fps).
const PSP_FRAME_INTERVAL_SECS: f64 = 1001.0 / 30_000.0;

/// Decoded `RGBA8888` video frame streamed from the optional FFmpeg CLI pipe.
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decoded stereo PCM16 cutscene audio ready for `rodio` playback, paired with its 90 kHz A/V PTS offset.
struct DecodedMovieAudio {
    samples: Vec<i16>,
    channels: u16,
    sample_rate: u32,
    /// `(first_video_pts - first_audio_pts)` in seconds for lip-accurate A/V sync.
    av_pts_offset_secs: f64,
}

/// Frame poll result returned by [`PmfVideoPlayer::poll`].
pub enum PmfPollState {
    /// No external codec active; caller should render the graceful PMF handoff card.
    FallbackCard,
    /// Active decoder emitted a new `RGBA8888` video frame to upload into `SceneCompositor`.
    NewFrame(DecodedVideoFrame),
    /// Active decoder is still playing or paused; keep displaying the previous uploaded frame.
    KeepCurrentFrame,
    /// Active `.pmf` cutscene finished naturally (EOF); caller should resume the script.
    Finished,
}

/// Runtime-detects an available `ffmpeg` executable on `PATH` or standard system paths.
pub fn detect_ffmpeg_binary() -> Option<PathBuf> {
    static DETECTED: OnceLock<Option<PathBuf>> = OnceLock::new();
    DETECTED
        .get_or_init(|| {
            let candidates = [
                PathBuf::from("ffmpeg"),
                PathBuf::from("/opt/homebrew/bin/ffmpeg"),
                PathBuf::from("/usr/local/bin/ffmpeg"),
                PathBuf::from("/usr/bin/ffmpeg"),
            ];
            for cand in candidates {
                let ok = Command::new(&cand)
                    .arg("-version")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|s| s.success());
                if ok {
                    return Some(cand);
                }
            }
            None
        })
        .clone()
}

struct CancelInner {
    cancelled: bool,
    children: Vec<Arc<Mutex<Option<Child>>>>,
}

/// Shared cancellation token that also tracks live `ffmpeg` child processes so `stop()` can
/// terminate them immediately (unblocking any pipe reads/writes) without holding locks across waits.
struct PmfCancelState {
    cancelled: AtomicBool,
    inner: Mutex<CancelInner>,
}

impl PmfCancelState {
    fn new() -> Self {
        Self {
            cancelled: AtomicBool::new(false),
            inner: Mutex::new(CancelInner {
                cancelled: false,
                children: Vec::new(),
            }),
        }
    }

    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Registers a spawned child process for immediate cancellation.
    /// Returns `None` (having already killed and reaped `child`) if cancellation already fired.
    fn register_child(&self, mut child: Child) -> Option<Arc<Mutex<Option<Child>>>> {
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        if guard.cancelled {
            drop(guard);
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }
        let slot = Arc::new(Mutex::new(Some(child)));
        guard.children.push(Arc::clone(&slot));
        Some(slot)
    }

    /// Signals cancellation and terminates all active child processes immediately.
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let slots = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.cancelled = true;
            std::mem::take(&mut guard.children)
        };
        for slot in slots {
            if let Some(ref mut child) = *slot.lock().unwrap_or_else(|e| e.into_inner()) {
                let _ = child.kill();
            }
        }
    }
}

fn finish_child(slot: &Mutex<Option<Child>>, kill: bool) {
    let child = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(mut c) = child {
        if kill {
            let _ = c.kill();
        }
        let _ = c.wait();
    }
}

struct ActivePmfStream {
    filename: String,
    frame_rx: Option<Receiver<DecodedVideoFrame>>,
    audio_rx: Option<Receiver<DecodedMovieAudio>>,
    audio_started: bool,
    paused: bool,
    cancel: Arc<PmfCancelState>,
    worker: Option<JoinHandle<()>>,
    frame_interval_secs: f64,
    duration_secs: f64,
    av_pts_offset_secs: f64,
    clock_secs: f64,
    presented_frames: u64,
    has_presented_first_frame: bool,
}

impl ActivePmfStream {
    fn stop(&mut self) {
        // Signal cancellation and kill any active ffmpeg subprocesses immediately so blocked
        // stdout reads / stdin writes unblock right away.
        self.cancel.cancel();
        // Drop both bounded channel receivers BEFORE joining the worker thread! Otherwise a
        // worker blocked on `frame_tx.send(...)` (when the 8-frame sync_channel is full) or
        // `audio_tx.send(...)` would deadlock forever against `handle.join()`.
        self.frame_rx = None;
        self.audio_rx = None;
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ActivePmfStream {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Optional desktop `.pmf` cutscene video & audio playback bridge.
///
/// Feeds `ogw-video::PsmfDemuxer`'s extracted H.264 video and Sony ATRAC3plus audio (wrapped in
/// Sony OpenMG `EA3` OMA) into a runtime-detected `ffmpeg` CLI pipe, producing live `RGBA8888`
/// frames for `SceneCompositor` and sample-synced PCM16 audio for `rodio` scaled by `UserSettings`
/// (`master_volume * bgm_volume`), with full pause/resume support and graceful fallback when no
/// system `ffmpeg` codec is present.
#[derive(Default)]
pub struct PmfVideoPlayer {
    active: Option<ActivePmfStream>,
    attempted_filename: Option<String>,
}

impl PmfVideoPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn is_decoding_live(&self) -> bool {
        self.active.is_some()
    }

    pub fn is_paused(&self) -> bool {
        self.active.as_ref().is_some_and(|a| a.paused)
    }

    /// Pauses or resumes active `.pmf` video and audio playback in lockstep.
    pub fn set_paused(&mut self, paused: bool, audio: &AudioPlayer) {
        if let Some(ref mut stream) = self.active {
            stream.paused = paused;
            audio.set_movie_paused(paused);
        }
    }

    /// Toggles pause/resume on an active `.pmf` cutscene and returns the new paused state.
    pub fn toggle_pause(&mut self, audio: &AudioPlayer) -> bool {
        let next = !self.is_paused();
        self.set_paused(next, audio);
        next
    }

    /// Returns `(elapsed_secs, total_duration_secs)` for an active cutscene if playing.
    pub fn playback_progress(&self, audio: &AudioPlayer) -> Option<(f64, f64)> {
        let stream = self.active.as_ref()?;
        let elapsed = audio.movie_playback_seconds().unwrap_or(stream.clock_secs);
        Some((elapsed, stream.duration_secs))
    }

    /// Stops any active `.pmf` decoder threads/processes and cutscene audio cleanly.
    pub fn stop(&mut self, audio: &mut AudioPlayer) {
        if let Some(mut stream) = self.active.take() {
            stream.stop();
        }
        self.attempted_filename = None;
        audio.stop_movie_audio();
    }

    /// Starts live playback for `movie_filename` from `vfs` if not already attempted,
    /// returning `true` when live video/audio decoding started or `false` to fall back to the
    /// skippable PMF handoff card.
    pub fn ensure_started(&mut self, vfs: &MountedVfs, movie_filename: &str) -> bool {
        if self
            .active
            .as_ref()
            .is_some_and(|a| a.filename.eq_ignore_ascii_case(movie_filename))
        {
            return true;
        }
        if let Some(mut stale) = self.active.take() {
            stale.stop();
        }
        if self
            .attempted_filename
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(movie_filename))
        {
            return false;
        }
        self.attempted_filename = Some(movie_filename.to_string());

        let Some(ffmpeg_path) = detect_ffmpeg_binary() else {
            return false;
        };

        let Some(umd_path) = locate_movie_on_umd(vfs, movie_filename) else {
            return false;
        };
        let Ok(mut reader) = vfs.open_umd_reader(&umd_path) else {
            return false;
        };

        let mut peek = [0u8; USM_CHUNK_HEADER_SIZE];
        let peek_len = reader.read(&mut peek).unwrap_or(0);
        if std::io::Seek::seek(&mut reader, SeekFrom::Start(0)).is_err() {
            return false;
        }
        let is_usm_stream =
            umd_path.to_ascii_lowercase().ends_with(".usm") || is_usm(&peek[..peek_len]);

        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(8);
        let (audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let cancel = Arc::new(PmfCancelState::new());
        let cancel_worker = Arc::clone(&cancel);

        let (frame_interval_secs, duration_secs, worker) = if is_usm_stream {
            let Ok(demuxer) = UsmDemuxer::open(reader) else {
                return false;
            };
            let info = demuxer.info().clone();
            let Some(ffmpeg_input_fmt) = usm_video_ffmpeg_format(info.video_codec) else {
                return false;
            };
            if info.width == 0 || info.height == 0 {
                return false;
            }
            let (fps_num, fps_den) = if info.fps_num > 0 && info.fps_den > 0 {
                (info.fps_num, info.fps_den)
            } else {
                (30_000, 1_001)
            };
            let frame_interval_secs = f64::from(fps_den) / f64::from(fps_num);
            let width = info.width;
            let height = info.height;
            let fps_arg = format!("{fps_num}/{fps_den}");
            let audio_codec = info.audio_codec;
            let alpha_info = info.alpha_info.clone();
            let duration_secs = info.duration_secs;

            let worker = thread::spawn(move || {
                run_usm_decode_pipeline(
                    ffmpeg_path,
                    demuxer,
                    ffmpeg_input_fmt,
                    fps_arg,
                    width,
                    height,
                    audio_codec,
                    alpha_info,
                    frame_tx,
                    audio_tx,
                    cancel_worker,
                );
            });
            (frame_interval_secs, duration_secs, worker)
        } else {
            let Ok(demuxer) = PsmfDemuxer::open(reader) else {
                return false;
            };

            let hdr = demuxer.header().clone();
            let width = u32::from(hdr.video_width.max(16));
            let height = u32::from(hdr.video_height.max(16));
            let audio_channels = u16::from(hdr.audio_channels.clamp(1, 2));
            let audio_rate = if hdr.audio_sample_rate > 0 {
                hdr.audio_sample_rate
            } else {
                44_100
            };
            let duration_secs = hdr.duration_seconds();

            let worker = thread::spawn(move || {
                run_pmf_decode_pipeline(
                    ffmpeg_path,
                    demuxer,
                    width,
                    height,
                    audio_channels,
                    audio_rate,
                    frame_tx,
                    audio_tx,
                    cancel_worker,
                );
            });
            (PSP_FRAME_INTERVAL_SECS, duration_secs, worker)
        };

        self.active = Some(ActivePmfStream {
            filename: movie_filename.to_string(),
            frame_rx: Some(frame_rx),
            audio_rx: Some(audio_rx),
            audio_started: false,
            paused: false,
            cancel,
            worker: Some(worker),
            frame_interval_secs,
            duration_secs,
            av_pts_offset_secs: 0.0,
            clock_secs: 0.0,
            presented_frames: 0,
            has_presented_first_frame: false,
        });
        true
    }

    /// Advances cutscene pacing by `dt_seconds` using sample-accurate audio master clock A/V
    /// synchronization, honors pause/resume cleanly, and returns the next RGBA video frame when due.
    pub fn poll(&mut self, dt_seconds: f32, audio: &mut AudioPlayer) -> PmfPollState {
        let Some(ref mut stream) = self.active else {
            return PmfPollState::FallbackCard;
        };

        // Start decoded ATRAC3plus PCM audio (volume automatically follows `master * bgm`)
        if !stream.audio_started {
            if let Some(ref audio_rx) = stream.audio_rx {
                if let Ok(decoded_audio) = audio_rx.try_recv() {
                    stream.av_pts_offset_secs = decoded_audio.av_pts_offset_secs;
                    let _ = audio.play_movie_pcm(
                        decoded_audio.samples,
                        decoded_audio.channels,
                        decoded_audio.sample_rate,
                    );
                    if stream.paused {
                        audio.set_movie_paused(true);
                    }
                    stream.audio_started = true;
                }
            }
        }

        if stream.paused {
            return if stream.has_presented_first_frame {
                PmfPollState::KeepCurrentFrame
            } else {
                PmfPollState::FallbackCard
            };
        }

        // Advance master playback clock: prefer sample-accurate audio telemetry when active
        if stream.has_presented_first_frame {
            if let Some(audio_secs) = audio.movie_playback_seconds() {
                // Smoothly track audio clock without jumping backwards
                let drift = audio_secs - stream.clock_secs;
                if drift.abs() > 0.15 {
                    stream.clock_secs = audio_secs.max(stream.clock_secs);
                } else {
                    stream.clock_secs += f64::from(dt_seconds.max(0.0)) + drift * 0.25;
                }
            } else {
                stream.clock_secs += f64::from(dt_seconds.max(0.0));
            }
        }

        let target_frame = compute_target_video_frame(
            stream.clock_secs,
            stream.av_pts_offset_secs,
            stream.frame_interval_secs,
        );

        if stream.has_presented_first_frame && stream.presented_frames > target_frame {
            return PmfPollState::KeepCurrentFrame;
        }

        // Pull due frame(s), skipping stale frames if video fell > 1 frame behind audio
        let frames_behind = if stream.has_presented_first_frame {
            (target_frame.saturating_sub(stream.presented_frames) + 1).min(4)
        } else {
            1
        };

        let mut latest_frame: Option<DecodedVideoFrame> = None;
        let mut disconnected = false;
        if let Some(ref frame_rx) = stream.frame_rx {
            for _ in 0..frames_behind {
                match frame_rx.try_recv() {
                    Ok(frame) => {
                        stream.presented_frames += 1;
                        stream.has_presented_first_frame = true;
                        latest_frame = Some(frame);
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        } else {
            disconnected = true;
        }

        if let Some(frame) = latest_frame {
            return PmfPollState::NewFrame(frame);
        }

        if disconnected {
            let presented = stream.has_presented_first_frame;
            if presented {
                self.stop(audio);
                PmfPollState::Finished
            } else {
                // Keep `attempted_filename` set when decoding failed before frame 0 so
                // `ensure_started` does not respawn ffmpeg in a loop on subsequent frames.
                if let Some(mut stream) = self.active.take() {
                    stream.stop();
                }
                audio.stop_movie_audio();
                PmfPollState::FallbackCard
            }
        } else if stream.has_presented_first_frame {
            PmfPollState::KeepCurrentFrame
        } else {
            PmfPollState::FallbackCard
        }
    }
}

/// Computes the expected 0-based video frame index given a master clock in seconds,
/// `(first_video_pts - first_audio_pts)` offset, and frame interval.
pub fn compute_target_video_frame(
    master_clock_secs: f64,
    av_pts_offset_secs: f64,
    frame_interval_secs: f64,
) -> u64 {
    let video_time = (master_clock_secs - av_pts_offset_secs).max(0.0);
    (video_time / frame_interval_secs.max(1e-4)).floor() as u64
}

fn usm_video_ffmpeg_format(codec: Option<UsmVideoCodec>) -> Option<&'static str> {
    match codec {
        Some(UsmVideoCodec::Mpeg1) => Some("mpegvideo"),
        Some(UsmVideoCodec::H264) => Some("h264"),
        _ => None,
    }
}

fn decode_usm_audio(audio_es: &[u8], codec: Option<UsmAudioCodec>) -> Option<DecodedMovieAudio> {
    if audio_es.is_empty() {
        return None;
    }
    let decoded = match codec {
        Some(UsmAudioCodec::Adx) => ogw_audio::decode_adx(audio_es).ok()?,
        Some(UsmAudioCodec::Hca) => ogw_audio::decode_hca(audio_es).ok()?,
        None if ogw_audio::is_adx(audio_es) => ogw_audio::decode_adx(audio_es).ok()?,
        None if ogw_audio::is_hca(audio_es) => ogw_audio::decode_hca(audio_es).ok()?,
        _ => return None,
    };
    Some(DecodedMovieAudio {
        channels: decoded.info.channels.clamp(1, 2),
        sample_rate: decoded.info.sample_rate.max(1),
        samples: decoded.samples,
        av_pts_offset_secs: 0.0,
    })
}

fn locate_movie_on_umd(vfs: &MountedVfs, filename: &str) -> Option<String> {
    let want = filename
        .trim()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(filename)
        .to_ascii_lowercase();
    let candidates = [
        format!("PSP_GAME/USRDIR/{want}"),
        format!("PS3_GAME/USRDIR/MOVIE/{want}"),
        format!("PS3_GAME/USRDIR/{want}"),
    ];
    for direct in candidates {
        if let Some(found) = vfs.umd().find(&direct) {
            return Some(found.path.clone());
        }
    }
    vfs.umd()
        .list_files()
        .into_iter()
        .find(|f| {
            let base = f
                .path
                .rsplit('/')
                .next()
                .unwrap_or(&f.path)
                .to_ascii_lowercase();
            base == want
        })
        .map(|f| f.path)
}

#[allow(clippy::too_many_arguments)]
fn run_usm_decode_pipeline<R: Read + std::io::Seek + Send + 'static>(
    ffmpeg: PathBuf,
    mut demuxer: UsmDemuxer<R>,
    ffmpeg_input_fmt: &'static str,
    fps_arg: String,
    width: u32,
    height: u32,
    audio_codec: Option<UsmAudioCodec>,
    alpha_info: Option<UsmAlphaInfo>,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    audio_tx: mpsc::SyncSender<DecodedMovieAudio>,
    cancel: Arc<PmfCancelState>,
) {
    if cancel.is_cancelled() {
        return;
    }

    // Extract `@SFV` video, `@SFA` audio, and optional `@ALP` matte elementary streams
    // in a single streaming pass.
    let Ok((video_es, audio_es, alpha_es_opt)) = demuxer.extract_elementary_streams_with_alpha()
    else {
        return;
    };
    if cancel.is_cancelled() || video_es.is_empty() {
        return;
    }

    // Decode CRI ADX / HCA audio directly in pure Rust via `ogw-audio`.
    let audio_handle = if !audio_es.is_empty() {
        let cancel_a = Arc::clone(&cancel);
        Some(thread::spawn(move || {
            if cancel_a.is_cancelled() {
                return;
            }
            if let Some(decoded) = decode_usm_audio(&audio_es, audio_codec) {
                let _ = audio_tx.send(decoded);
            }
        }))
    } else {
        None
    };

    // When an `@ALP` matte stream is present alongside `alpha_info`, decode its luma (`Y`) plane
    // concurrently via FFmpeg and composite per-pixel alpha onto each `@SFV` RGBA frame.
    let alpha_pipe = match (alpha_es_opt, alpha_info.as_ref()) {
        (Some(alpha_es), Some(info)) if !alpha_es.is_empty() => {
            let alpha_fmt = usm_video_ffmpeg_format(info.codec).unwrap_or(ffmpeg_input_fmt);
            let alpha_w = if info.width > 0 { info.width } else { width };
            let alpha_h = if info.height > 0 { info.height } else { height };
            let alpha_fps = if info.fps_num > 0 && info.fps_den > 0 {
                format!("{}/{}", info.fps_num, info.fps_den)
            } else {
                fps_arg.clone()
            };
            // CRI Sofdec2 color_space == 0 carries full-range luma when alpha_type == 1.
            let full_range = info.color_space == 0;
            let (alpha_tx, alpha_rx) = mpsc::sync_channel::<Vec<u8>>(8);
            let ff_alpha = ffmpeg.clone();
            let cancel_alp = Arc::clone(&cancel);
            let handle = thread::spawn(move || {
                pipe_alpha_es_to_ffmpeg(
                    &ff_alpha,
                    alpha_fmt,
                    &alpha_fps,
                    alpha_es,
                    alpha_w,
                    alpha_h,
                    alpha_tx,
                    &cancel_alp,
                );
            });
            Some((alpha_rx, full_range, handle))
        }
        _ => None,
    };

    let (alpha_rx, alpha_full_range, alpha_handle) = match alpha_pipe {
        Some((rx, full_range, h)) => (Some(rx), full_range, Some(h)),
        None => (None, true, None),
    };

    pipe_video_es_to_ffmpeg(
        &ffmpeg,
        ffmpeg_input_fmt,
        &fps_arg,
        video_es,
        width,
        height,
        alpha_rx,
        alpha_full_range,
        frame_tx,
        &cancel,
    );

    if let Some(h) = alpha_handle {
        let _ = h.join();
    }
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pmf_decode_pipeline<R: Read + std::io::Seek + Send + 'static>(
    ffmpeg: PathBuf,
    mut demuxer: PsmfDemuxer<R>,
    width: u32,
    height: u32,
    audio_channels: u16,
    audio_rate: u32,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    audio_tx: mpsc::SyncSender<DecodedMovieAudio>,
    cancel: Arc<PmfCancelState>,
) {
    // 1. Demux elementary H.264 video + Sony ATRAC3plus audio packets via pure-Rust `PsmfDemuxer`,
    // recording leading 90 kHz PTS timestamps for A/V sync offset compensation.
    let mut h264_es = Vec::with_capacity(2 * 1024 * 1024);
    let mut at3_es = Vec::with_capacity(512 * 1024);
    let mut first_video_pts: Option<u64> = None;
    let mut first_audio_pts: Option<u64> = None;

    while !cancel.is_cancelled() {
        match demuxer.next_packet() {
            Ok(Some(pkt)) => match pkt.stream {
                StreamKind::VideoH264 => {
                    if first_video_pts.is_none() {
                        first_video_pts = pkt.pts;
                    }
                    h264_es.extend_from_slice(&pkt.payload);
                }
                StreamKind::AudioAtrac3Plus => {
                    if first_audio_pts.is_none() {
                        first_audio_pts = pkt.pts;
                    }
                    at3_es.extend_from_slice(&pkt.payload);
                }
            },
            Ok(None) => break,
            Err(_) => return,
        }
    }
    if cancel.is_cancelled() || h264_es.is_empty() {
        return;
    }

    let av_pts_offset_secs = match (first_video_pts, first_audio_pts) {
        (Some(v), Some(a)) => {
            ((v as i64 - a as i64) as f64 / (PTS_CLOCK_HZ as f64)).clamp(-1.5, 1.5)
        }
        _ => 0.0,
    };

    // 2. Decode Sony ATRAC3plus audio track (wrapped in Sony EA3 OMA) concurrently if present.
    let audio_handle = if let Some(oma_bytes) = wrap_psp_atrac3plus_as_oma(&at3_es) {
        let ff_audio = ffmpeg.clone();
        let cancel_a = Arc::clone(&cancel);
        Some(thread::spawn(move || {
            if let Some(pcm) = decode_oma_audio_via_ffmpeg(
                &ff_audio,
                &oma_bytes,
                audio_channels,
                audio_rate,
                &cancel_a,
            ) {
                let _ = audio_tx.send(DecodedMovieAudio {
                    samples: pcm,
                    channels: audio_channels,
                    sample_rate: audio_rate,
                    av_pts_offset_secs,
                });
            }
        }))
    } else {
        None
    };

    // 3. Stream raw Annex-B H.264 video through FFmpeg pipe into RGBA8888 frames.
    pipe_video_es_to_ffmpeg(
        &ffmpeg,
        "h264",
        "30000/1001",
        h264_es,
        width,
        height,
        None,
        true,
        frame_tx,
        &cancel,
    );
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}

/// Composites an optional decoded `@ALP` grayscale luma plane onto an RGBA8 video frame.
/// Leaves the frame untouched (opaque) when `alpha_y` is absent or empty.
fn composite_usm_alpha_plane(rgba: &mut [u8], alpha_y: Option<&[u8]>, full_range: bool) {
    if let Some(plane) = alpha_y {
        if !plane.is_empty() {
            apply_luma_alpha_to_rgba(rgba, plane, full_range);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn pipe_alpha_es_to_ffmpeg(
    ffmpeg: &Path,
    input_fmt: &str,
    fps_arg: &str,
    alpha_es: Vec<u8>,
    width: u32,
    height: u32,
    alpha_tx: mpsc::SyncSender<Vec<u8>>,
    cancel: &Arc<PmfCancelState>,
) {
    let mut child = match Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            input_fmt,
            "-r",
            fps_arg,
            "-i",
            "pipe:0",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "gray",
            "-s",
            &format!("{width}x{height}"),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return,
    };

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let Some(child_slot) = cancel.register_child(child) else {
        drop(stdin);
        drop(stdout);
        return;
    };
    let cancel_w = Arc::clone(cancel);

    let writer = thread::spawn(move || {
        if let Some(ref mut sin) = stdin {
            for chunk in alpha_es.chunks(64 * 1024) {
                if cancel_w.is_cancelled() || sin.write_all(chunk).is_err() {
                    break;
                }
            }
        }
    });

    let frame_bytes = (width as usize) * (height as usize);
    if let Some(ref mut sout) = stdout {
        while !cancel.is_cancelled() {
            let mut buf = vec![0u8; frame_bytes];
            if read_exact_or_eof(sout, &mut buf, cancel).unwrap_or(false) {
                if alpha_tx.send(buf).is_err() {
                    break;
                }
            } else {
                break;
            }
        }
    }

    finish_child(&child_slot, true);
    let _ = writer.join();
}

#[allow(clippy::too_many_arguments)]
fn pipe_video_es_to_ffmpeg(
    ffmpeg: &Path,
    input_fmt: &str,
    fps_arg: &str,
    video_es: Vec<u8>,
    width: u32,
    height: u32,
    mut alpha_rx: Option<Receiver<Vec<u8>>>,
    alpha_full_range: bool,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    cancel: &Arc<PmfCancelState>,
) {
    let mut child = match Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            input_fmt,
            "-r",
            fps_arg,
            "-i",
            "pipe:0",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "-s",
            &format!("{width}x{height}"),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(_) => return,
    };

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let Some(child_slot) = cancel.register_child(child) else {
        drop(stdin);
        drop(stdout);
        return;
    };
    let cancel_w = Arc::clone(cancel);

    let writer = thread::spawn(move || {
        if let Some(ref mut sin) = stdin {
            for chunk in video_es.chunks(64 * 1024) {
                if cancel_w.is_cancelled() || sin.write_all(chunk).is_err() {
                    break;
                }
            }
        }
    });

    let frame_bytes = (width as usize) * (height as usize) * 4;
    let mut receiver_closed = false;
    if let Some(ref mut sout) = stdout {
        while !cancel.is_cancelled() {
            let mut buf = vec![0u8; frame_bytes];
            if read_exact_or_eof(sout, &mut buf, cancel).unwrap_or(false) {
                if let Some(rx) = alpha_rx.as_ref() {
                    match rx.recv() {
                        Ok(plane) => {
                            composite_usm_alpha_plane(&mut buf, Some(&plane), alpha_full_range);
                        }
                        Err(_) => {
                            // `@ALP` stream ended or failed to decode; continue opaque cleanly.
                            alpha_rx = None;
                        }
                    }
                }
                if frame_tx
                    .send(DecodedVideoFrame {
                        width,
                        height,
                        rgba: buf,
                    })
                    .is_err()
                {
                    receiver_closed = true;
                    break;
                }
            } else {
                break;
            }
        }
    }

    drop(alpha_rx);
    if receiver_closed || cancel.is_cancelled() {
        cancel.cancel();
    }
    finish_child(&child_slot, true);
    let _ = writer.join();
}

fn decode_oma_audio_via_ffmpeg(
    ffmpeg: &Path,
    oma_bytes: &[u8],
    channels: u16,
    sample_rate: u32,
    cancel: &Arc<PmfCancelState>,
) -> Option<Vec<i16>> {
    if cancel.is_cancelled() {
        return None;
    }
    let mut child = Command::new(ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "oma",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-ac",
            &channels.to_string(),
            "-ar",
            &sample_rate.to_string(),
            "pipe:1",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;

    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    let child_slot = cancel.register_child(child)?;
    let payload = oma_bytes.to_vec();
    let cancel_w = Arc::clone(cancel);
    let writer = thread::spawn(move || {
        for chunk in payload.chunks(64 * 1024) {
            if cancel_w.is_cancelled() || stdin.write_all(chunk).is_err() {
                break;
            }
        }
    });

    let mut raw_pcm = Vec::new();
    let mut tmp = [0u8; 32 * 1024];
    let mut read_failed = false;
    loop {
        if cancel.is_cancelled() {
            break;
        }
        match stdout.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw_pcm.extend_from_slice(&tmp[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                read_failed = true;
                break;
            }
        }
    }
    finish_child(&child_slot, cancel.is_cancelled() || read_failed);
    let _ = writer.join();

    if cancel.is_cancelled() || raw_pcm.len() < 2 {
        return None;
    }
    let samples: Vec<i16> = raw_pcm
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&c| i16::from_le_bytes(c))
        .collect();
    Some(samples)
}

fn read_exact_or_eof(
    r: &mut impl Read,
    mut buf: &mut [u8],
    cancel: &PmfCancelState,
) -> std::io::Result<bool> {
    while !buf.is_empty() {
        if cancel.is_cancelled() {
            return Ok(false);
        }
        match r.read(buf) {
            Ok(0) => return Ok(false),
            Ok(n) => {
                let tmp = buf;
                buf = &mut tmp[n..];
            }
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::time::Duration;

    #[test]
    fn idle_pmf_player_reports_fallback_card_and_computes_av_sync_frame() {
        let mut player = PmfVideoPlayer::new();
        let mut audio = AudioPlayer::new();
        assert!(!player.is_decoding_live());
        assert!(!player.is_paused());
        assert!(matches!(
            player.poll(0.016, &mut audio),
            PmfPollState::FallbackCard
        ));
        player.stop(&mut audio);

        // 1.0 second at NTSC 29.97 fps with 0.05s video-ahead PTS offset -> ~28 frames
        let frame_idx = compute_target_video_frame(1.0, 0.05, PSP_FRAME_INTERVAL_SECS);
        assert_eq!(frame_idx, 28);
        assert_eq!(
            compute_target_video_frame(0.01, 0.10, PSP_FRAME_INTERVAL_SECS),
            0
        );
    }

    #[test]
    fn stopping_stream_with_full_frame_channel_does_not_deadlock() {
        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(2);
        let (_audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let (filled_tx, filled_rx) = mpsc::channel::<()>();
        let cancel = Arc::new(PmfCancelState::new());
        let cancel_worker = Arc::clone(&cancel);

        let worker = thread::spawn(move || {
            for i in 0..3 {
                if i == 2 {
                    let _ = filled_tx.send(());
                }
                if frame_tx
                    .send(DecodedVideoFrame {
                        width: 16,
                        height: 16,
                        rgba: vec![0; 16 * 16 * 4],
                    })
                    .is_err()
                {
                    break;
                }
                if cancel_worker.is_cancelled() {
                    break;
                }
            }
        });

        // Wait until the bounded channel is full and the worker is entering the blocking 3rd send.
        filled_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("worker should fill bounded frame channel");
        thread::sleep(Duration::from_millis(20));

        let mut stream = ActivePmfStream {
            filename: "TEST_OP.pmf".to_string(),
            frame_rx: Some(frame_rx),
            audio_rx: Some(audio_rx),
            audio_started: false,
            paused: false,
            cancel,
            worker: Some(worker),
            frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
            duration_secs: 10.0,
            av_pts_offset_secs: 0.0,
            clock_secs: 0.0,
            presented_frames: 0,
            has_presented_first_frame: false,
        };

        let (done_tx, done_rx) = mpsc::channel();
        let stopper = thread::spawn(move || {
            stream.stop();
            let _ = done_tx.send(());
        });

        done_rx.recv_timeout(Duration::from_secs(2)).expect(
            "ActivePmfStream::stop() deadlocked while frame_tx was blocked on full sync_channel",
        );
        stopper.join().expect("stopper thread should not panic");
    }

    #[test]
    fn read_exact_or_eof_returns_false_on_partial_frame_eof() {
        let cancel = PmfCancelState::new();
        // Exactly half a buffer previously fooled `total == buf.len()` into returning Ok(true).
        let mut cursor = Cursor::new(vec![1u8, 2, 3, 4]);
        let mut buf = vec![0u8; 8];
        assert!(!read_exact_or_eof(&mut cursor, &mut buf, &cancel).unwrap());

        let mut full = Cursor::new(vec![9u8; 8]);
        assert!(read_exact_or_eof(&mut full, &mut buf, &cancel).unwrap());
        assert_eq!(buf, vec![9u8; 8]);
    }

    #[test]
    fn locates_ps3_movie_subdir_and_decodes_usm_audio_pure_rust() {
        let root = std::env::temp_dir().join(format!(
            "ogw_desktop_ps3_movie_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(root.join("PS3_GAME/USRDIR/MOVIE")).unwrap();
        std::fs::write(root.join("PS3_GAME/USRDIR/MOVIE/op.usm"), b"CRID").unwrap();
        let mut sfb = vec![0u8; 0x300];
        sfb[0..4].copy_from_slice(b".SFB");
        sfb[0x220..0x22A].copy_from_slice(b"BLJS-10238");
        std::fs::write(root.join("PS3_DISC.SFB"), &sfb).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        let found = locate_movie_on_umd(&vfs, "op.usm").expect("should locate PS3 MOVIE/op.usm");
        assert_eq!(found, "PS3_GAME/USRDIR/MOVIE/op.usm");

        // Pure-Rust ADX audio decode matches AudioPlayer handoff
        let pcm = vec![0i16; 128 * 2];
        let adx = ogw_audio::build_synthetic_adx(&pcm, 2, 48_000, None, 0);
        let decoded_adx = decode_usm_audio(&adx, Some(UsmAudioCodec::Adx)).unwrap();
        assert_eq!(decoded_adx.sample_rate, 48_000);
        assert_eq!(decoded_adx.channels, 2);
        assert!(!decoded_adx.samples.is_empty());

        // Pure-Rust HCA audio decode matches AudioPlayer handoff
        let hca = ogw_audio::build_synthetic_hca(2, 48_000, 2, 0, None);
        let decoded_hca = decode_usm_audio(&hca, Some(UsmAudioCodec::Hca)).unwrap();
        assert_eq!(decoded_hca.sample_rate, 48_000);
        assert_eq!(decoded_hca.channels, 2);
        assert!(!decoded_hca.samples.is_empty());

        assert_eq!(
            usm_video_ffmpeg_format(Some(UsmVideoCodec::Mpeg1)),
            Some("mpegvideo")
        );
        assert_eq!(
            usm_video_ffmpeg_format(Some(UsmVideoCodec::H264)),
            Some("h264")
        );
        assert_eq!(usm_video_ffmpeg_format(Some(UsmVideoCodec::Vp9)), None);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn composites_usm_alpha_luma_plane_and_falls_back_opaque() {
        let mut rgba = vec![10, 20, 30, 255, 40, 50, 60, 255];
        composite_usm_alpha_plane(&mut rgba, None, true);
        assert_eq!(rgba[3], 255);
        assert_eq!(rgba[7], 255);

        composite_usm_alpha_plane(&mut rgba, Some(&[0, 128]), true);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 128);
        assert_eq!(&rgba[0..3], &[10, 20, 30]);
        assert_eq!(&rgba[4..7], &[40, 50, 60]);

        // Studio range (16..=235) maps 16 -> 0 and 235 -> 255
        composite_usm_alpha_plane(&mut rgba, Some(&[16, 235]), false);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 255);
    }
}
