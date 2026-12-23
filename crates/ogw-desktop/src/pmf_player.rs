use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use ogw_vfs::MountedVfs;
use ogw_video::{wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind};

use crate::audio_player::AudioPlayer;

/// Stable GPU texture key used in `SceneCompositor::upsert_texture` for live PMF video frames.
pub const PMF_VIDEO_TEXTURE_KEY: &str = "__ogw_pmf_video_frame__";

/// Decoded `RGBA8888` video frame streamed from the optional FFmpeg CLI pipe.
pub struct DecodedVideoFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decoded stereo PCM16 cutscene audio ready for `rodio` playback.
struct DecodedMovieAudio {
    samples: Vec<i16>,
    channels: u16,
    sample_rate: u32,
}

/// Frame poll result returned by [`PmfVideoPlayer::poll`].
pub enum PmfPollState {
    /// No external codec active; caller should render the graceful PMF handoff card.
    FallbackCard,
    /// Active decoder emitted a new `RGBA8888` video frame to upload into `SceneCompositor`.
    NewFrame(DecodedVideoFrame),
    /// Active decoder is still playing; keep displaying the previous uploaded frame.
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
    cancel: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    frame_interval_secs: f32,
    frame_accum_secs: f32,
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
/// frames for `SceneCompositor` and synced PCM16 audio for `rodio`. Automatically falls back
/// cleanly to the existing skippable PMF handoff card when no system `ffmpeg` codec is present.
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

        let (frame_tx, frame_rx) = mpsc::sync_channel::<DecodedVideoFrame>(6);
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
            cancel,
            worker: Some(worker),
            // Sony PSP PMF cutscenes run at NTSC 29.97 fps (`30000/1001`)
            frame_interval_secs: 1001.0 / 30_000.0,
            frame_accum_secs: 0.0,
            has_presented_first_frame: false,
        });
        true
    }

    /// Advances cutscene pacing by `dt_seconds`, starts decoded ATRAC3plus audio on `rodio`
    /// once ready, and returns the next RGBA video frame when due.
    pub fn poll(&mut self, dt_seconds: f32, audio: &mut AudioPlayer) -> PmfPollState {
        let Some(ref mut stream) = self.active else {
            return PmfPollState::FallbackCard;
        };

        if !stream.audio_started {
            if let Ok(decoded_audio) = stream.audio_rx.try_recv() {
                let _ = audio.play_movie_pcm(
                    decoded_audio.samples,
                    decoded_audio.channels,
                    decoded_audio.sample_rate,
                );
                stream.audio_started = true;
            }
        }

        stream.frame_accum_secs += dt_seconds.max(0.0);
        let should_pull = !stream.has_presented_first_frame
            || stream.frame_accum_secs >= stream.frame_interval_secs;
        if !should_pull {
            return PmfPollState::KeepCurrentFrame;
        }

        match stream.frame_rx.try_recv() {
            Ok(frame) => {
                if stream.has_presented_first_frame {
                    stream.frame_accum_secs =
                        (stream.frame_accum_secs - stream.frame_interval_secs).max(0.0);
                } else {
                    stream.has_presented_first_frame = true;
                    stream.frame_accum_secs = 0.0;
                }
                PmfPollState::NewFrame(frame)
            }
            Err(TryRecvError::Empty) => {
                if stream.has_presented_first_frame {
                    PmfPollState::KeepCurrentFrame
                } else {
                    PmfPollState::FallbackCard
                }
            }
            Err(TryRecvError::Disconnected) => {
                let presented = stream.has_presented_first_frame;
                self.stop(audio);
                if presented {
                    PmfPollState::Finished
                } else {
                    PmfPollState::FallbackCard
                }
            }
        }
    }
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
    // 1. Demux elementary H.264 video + Sony ATRAC3plus audio packets via pure-Rust `PsmfDemuxer`.
    let mut h264_es = Vec::with_capacity(2 * 1024 * 1024);
    let mut at3_es = Vec::with_capacity(512 * 1024);
    while !cancel.load(Ordering::Relaxed) {
        match demuxer.next_packet() {
            Ok(Some(pkt)) => match pkt.stream {
                StreamKind::VideoH264 => h264_es.extend_from_slice(&pkt.payload),
                StreamKind::AudioAtrac3Plus => at3_es.extend_from_slice(&pkt.payload),
            },
            Ok(None) => break,
            Err(_) => return,
        }
    }
    if cancel.load(Ordering::Relaxed) || h264_es.is_empty() {
        return;
    }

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
    fn idle_pmf_player_reports_fallback_card_cleanly() {
        let mut player = PmfVideoPlayer::new();
        let mut audio = AudioPlayer::new();
        assert!(!player.is_decoding_live());
        assert!(matches!(
            player.poll(0.016, &mut audio),
            PmfPollState::FallbackCard
        ));
        player.stop(&mut audio);
    }
}
