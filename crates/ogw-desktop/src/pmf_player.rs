use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use ogw_vfs::MountedVfs;
use ogw_video::{wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind, PTS_CLOCK_HZ};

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

struct ActivePmfStream {
    filename: String,
    frame_rx: Receiver<DecodedVideoFrame>,
    audio_rx: Receiver<DecodedMovieAudio>,
    audio_started: bool,
    paused: bool,
    cancel: Arc<AtomicBool>,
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
        self.cancel.store(true, Ordering::Relaxed);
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

        let Some(umd_path) = locate_pmf_on_umd(vfs, movie_filename) else {
            return false;
        };
        let Ok(reader) = vfs.open_umd_reader(&umd_path) else {
            return false;
        };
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

        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(8);
        let (audio_tx, audio_rx) = mpsc::sync_channel::<DecodedMovieAudio>(1);
        let cancel = Arc::new(AtomicBool::new(false));
        let cancel_worker = Arc::clone(&cancel);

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

        self.active = Some(ActivePmfStream {
            filename: movie_filename.to_string(),
            frame_rx,
            audio_rx,
            audio_started: false,
            paused: false,
            cancel,
            worker: Some(worker),
            frame_interval_secs: PSP_FRAME_INTERVAL_SECS,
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
            if let Ok(decoded_audio) = stream.audio_rx.try_recv() {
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
        for _ in 0..frames_behind {
            match stream.frame_rx.try_recv() {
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

        if let Some(frame) = latest_frame {
            return PmfPollState::NewFrame(frame);
        }

        if disconnected {
            let presented = stream.has_presented_first_frame;
            self.stop(audio);
            if presented {
                PmfPollState::Finished
            } else {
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

fn locate_pmf_on_umd(vfs: &MountedVfs, filename: &str) -> Option<String> {
    let want = filename
        .trim()
        .replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or(filename)
        .to_ascii_lowercase();
    let direct = format!("PSP_GAME/USRDIR/{want}");
    if let Some(found) = vfs.umd().find(&direct) {
        return Some(found.path.clone());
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
fn run_pmf_decode_pipeline<R: Read + std::io::Seek + Send + 'static>(
    ffmpeg: PathBuf,
    mut demuxer: PsmfDemuxer<R>,
    width: u32,
    height: u32,
    audio_channels: u16,
    audio_rate: u32,
    frame_tx: mpsc::SyncSender<DecodedVideoFrame>,
    audio_tx: mpsc::SyncSender<DecodedMovieAudio>,
    cancel: Arc<AtomicBool>,
) {
    // 1. Demux elementary H.264 video + Sony ATRAC3plus audio packets via pure-Rust `PsmfDemuxer`,
    // recording leading 90 kHz PTS timestamps for A/V sync offset compensation.
    let mut h264_es = Vec::with_capacity(2 * 1024 * 1024);
    let mut at3_es = Vec::with_capacity(512 * 1024);
    let mut first_video_pts: Option<u64> = None;
    let mut first_audio_pts: Option<u64> = None;

    while !cancel.load(Ordering::Relaxed) {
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
    if cancel.load(Ordering::Relaxed) || h264_es.is_empty() {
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
    let mut child = match Command::new(&ffmpeg)
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "h264",
            "-r",
            "30000/1001",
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
        Err(_) => {
            if let Some(h) = audio_handle {
                let _ = h.join();
            }
            return;
        }
    };

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let cancel_w = Arc::clone(&cancel);

    let writer = thread::spawn(move || {
        if let Some(ref mut sin) = stdin {
            for chunk in h264_es.chunks(64 * 1024) {
                if cancel_w.load(Ordering::Relaxed) || sin.write_all(chunk).is_err() {
                    break;
                }
            }
        }
    });

    let frame_bytes = (width as usize) * (height as usize) * 4;
    if let Some(ref mut sout) = stdout {
        while !cancel.load(Ordering::Relaxed) {
            let mut buf = vec![0u8; frame_bytes];
            if read_exact_or_eof(sout, &mut buf).unwrap_or(false) {
                if frame_tx
                    .send(DecodedVideoFrame {
                        width,
                        height,
                        rgba: buf,
                    })
                    .is_err()
                {
                    break;
                }
            } else {
                break;
            }
        }
    }

    cancel.store(true, Ordering::Relaxed);
    let _ = child.kill();
    let _ = child.wait();
    let _ = writer.join();
    if let Some(h) = audio_handle {
        let _ = h.join();
    }
}

fn decode_oma_audio_via_ffmpeg(
    ffmpeg: &Path,
    oma_bytes: &[u8],
    channels: u16,
    sample_rate: u32,
    cancel: &AtomicBool,
) -> Option<Vec<i16>> {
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
    let payload = oma_bytes.to_vec();
    let writer = thread::spawn(move || {
        let _ = stdin.write_all(&payload);
    });

    let mut raw_pcm = Vec::new();
    let mut tmp = [0u8; 32 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break;
        }
        match stdout.read(&mut tmp) {
            Ok(0) => break,
            Ok(n) => raw_pcm.extend_from_slice(&tmp[..n]),
            Err(_) => break,
        }
    }
    let _ = child.wait();
    let _ = writer.join();

    if raw_pcm.len() < 2 {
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

fn read_exact_or_eof(r: &mut impl Read, mut buf: &mut [u8]) -> std::io::Result<bool> {
    let mut total = 0usize;
    while !buf.is_empty() {
        match r.read(buf) {
            Ok(0) => return Ok(total == buf.len() && total > 0),
            Ok(n) => {
                total += n;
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
}
