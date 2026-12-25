use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use ogw_vfs::MountedVfs;
use ogw_video::{
    is_usm, wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind, UsmAudioCodec, UsmChunkKind,
    UsmDemuxer, UsmInfo, UsmVideoCodec, PTS_CLOCK_HZ, USM_CHUNK_HEADER_SIZE,
};

/// Binary container magic written by [`prepare_android_movie`] and read by Kotlin `PmfMediaCodecPlayer`.
pub const OGWV_MAGIC: &[u8; 4] = b"OGWV";

/// `OGWV` header `codec_id` value for H.264 / AVC elementary video (backward-compatible default `0`).
pub const OGWV_CODEC_H264: u16 = 0;
/// `OGWV` header `codec_id` value for MPEG-2 elementary video.
pub const OGWV_CODEC_MPEG2: u16 = 1;
/// `OGWV` header `codec_id` value for MPEG-1 elementary video.
pub const OGWV_CODEC_MPEG1: u16 = 2;
/// `OGWV` header `codec_id` value for VP9 elementary video.
pub const OGWV_CODEC_VP9: u16 = 3;

/// Video codec carried inside a staged `OGWV` container for Android `MediaCodec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AndroidVideoCodec {
    H264,
    Mpeg2,
    Mpeg1,
    Vp9,
}

impl AndroidVideoCodec {
    /// Returns the `u16` codec identifier stored at bytes `[22..24]` of the `OGWV` header.
    pub fn ogwv_codec_id(self) -> u16 {
        match self {
            Self::H264 => OGWV_CODEC_H264,
            Self::Mpeg2 => OGWV_CODEC_MPEG2,
            Self::Mpeg1 => OGWV_CODEC_MPEG1,
            Self::Vp9 => OGWV_CODEC_VP9,
        }
    }

    /// Parses a `u16` `OGWV` header `codec_id` value.
    pub fn from_ogwv_codec_id(id: u16) -> Option<Self> {
        match id {
            OGWV_CODEC_H264 => Some(Self::H264),
            OGWV_CODEC_MPEG2 => Some(Self::Mpeg2),
            OGWV_CODEC_MPEG1 => Some(Self::Mpeg1),
            OGWV_CODEC_VP9 => Some(Self::Vp9),
            _ => None,
        }
    }

    /// Maps a CRI Sofdec2 `@SFV` `mpeg_codec` reported by [`UsmDemuxer`] onto a supported Android codec.
    pub fn from_usm_codec(codec: Option<UsmVideoCodec>) -> Option<Self> {
        match codec {
            Some(UsmVideoCodec::H264) => Some(Self::H264),
            Some(UsmVideoCodec::Mpeg1) => Some(Self::Mpeg1),
            // CRI Sofdec2 reports MPEG-2 as `mpeg_codec == 2` (`UsmVideoCodec::Unknown(2)`).
            Some(UsmVideoCodec::Unknown(2)) => Some(Self::Mpeg2),
            Some(UsmVideoCodec::Vp9) => Some(Self::Vp9),
            _ => None,
        }
    }
}

/// Demuxed `.pmf` or `.usm` elementary streams staged in app cache for native Android
/// `MediaCodec` + `AudioTrack` playback without requiring `ffmpeg`.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedAndroidMovie {
    pub filename: String,
    /// Path to framed elementary video + microsecond PTS packet file (`OGWV`).
    pub video_packets_path: PathBuf,
    /// Optional path to Sony OpenMG `EA3` OMA audio file extracted from ATRAC3plus PES stream.
    pub audio_oma_path: Option<PathBuf>,
    /// Optional path to decoded PCM16 RIFF `WAVE` audio file extracted from `.usm` ADX/HCA stream.
    pub audio_wav_path: Option<PathBuf>,
    /// Video codec encoded in `video_packets_path`.
    pub video_codec: AndroidVideoCodec,
    pub width: u16,
    pub height: u16,
    pub audio_channels: u8,
    pub audio_sample_rate: u32,
    pub duration_secs: f64,
    pub video_packet_count: u64,
}

impl PreparedAndroidMovie {
    /// Returns the preferred staged audio file path for Android playback (`.wav` PCM16 first,
    /// falling back to `.oma` EA3).
    pub fn effective_audio_path(&self) -> Option<&Path> {
        self.audio_wav_path
            .as_deref()
            .or(self.audio_oma_path.as_deref())
    }
}

/// Outcome returned by [`prepare_android_movie_outcome`].
#[derive(Debug, Clone, PartialEq)]
pub enum AndroidMovieOutcome {
    /// Demuxed PSP `.pmf` or PS3 `.usm` ready for hardware `MediaCodec` + `AudioTrack` playback.
    Ready(PreparedAndroidMovie),
    /// CRI Sofdec2 `.usm` container could not be staged for native playback; fall back to the
    /// skippable handoff card.
    UsmFallback {
        filename: String,
        info: UsmInfo,
        message: String,
    },
}

/// Locates `movie_filename` inside `vfs` (checking PSP and PS3 `USRDIR` / `MOVIE` paths),
/// returning either a staged `.pmf`/`.usm` ready for Android `MediaCodec` or a graceful `.usm`
/// handoff card description with title/duration metadata when demuxing fails, video packets are
/// absent, or the codec is unsupported.
pub fn prepare_android_movie_outcome(
    vfs: &MountedVfs,
    movie_filename: &str,
    cache_dir: &Path,
) -> Result<AndroidMovieOutcome, String> {
    let umd_path = locate_movie_on_umd(vfs, movie_filename)
        .ok_or_else(|| format!("Movie file {movie_filename:?} not found on disc"))?;
    let mut reader = vfs
        .open_umd_reader(&umd_path)
        .map_err(|e| format!("failed to open movie reader: {e}"))?;

    let mut peek = [0u8; USM_CHUNK_HEADER_SIZE];
    let peek_len = reader.read(&mut peek).unwrap_or(0);
    reader
        .seek(SeekFrom::Start(0))
        .map_err(|e| format!("failed to rewind movie reader: {e}"))?;

    if umd_path.to_ascii_lowercase().ends_with(".usm") || is_usm(&peek[..peek_len]) {
        let demuxer = match UsmDemuxer::open(reader) {
            Ok(d) => d,
            Err(_) => {
                let info = UsmInfo::default();
                let message = format_usm_handoff_message(movie_filename, &info);
                return Ok(AndroidMovieOutcome::UsmFallback {
                    filename: movie_filename.to_string(),
                    info,
                    message,
                });
            }
        };
        let info = demuxer.info().clone();
        return match prepare_from_usm_demuxer(demuxer, movie_filename, cache_dir) {
            Ok(prepared) => Ok(AndroidMovieOutcome::Ready(prepared)),
            Err(_) => {
                let message = format_usm_handoff_message(movie_filename, &info);
                Ok(AndroidMovieOutcome::UsmFallback {
                    filename: movie_filename.to_string(),
                    info,
                    message,
                })
            }
        };
    }

    let demuxer = PsmfDemuxer::open(reader).map_err(|e| format!("PSMF header error: {e}"))?;
    prepare_from_demuxer(demuxer, movie_filename, cache_dir).map(AndroidMovieOutcome::Ready)
}

/// Returns `true` when `info` advertises an `@ALP` alpha-matte stream.
pub fn usm_has_alpha_stream(info: &UsmInfo) -> bool {
    info.has_alpha || info.alpha_info.is_some()
}

/// Formats a concise skippable handoff message for a CRI Sofdec2 `.usm` cutscene,
/// including `@ALP` alpha-matte stream metadata when present.
pub fn format_usm_handoff_message(movie_filename: &str, info: &UsmInfo) -> String {
    let label = info
        .filenames
        .first()
        .map(String::as_str)
        .unwrap_or(movie_filename);
    let mut parts = Vec::new();
    if info.width > 0 && info.height > 0 {
        parts.push(format!("{}x{}", info.width, info.height));
    }
    if let Some(ref alp) = info.alpha_info {
        if alp.width > 0 && alp.height > 0 {
            parts.push(format!("+@ALP {}x{}", alp.width, alp.height));
        } else {
            parts.push("+@ALP".to_string());
        }
    } else if info.has_alpha {
        parts.push("+@ALP".to_string());
    }
    if info.duration_secs > 0.0 {
        parts.push(format!("{:.1}s", info.duration_secs));
    }
    if parts.is_empty() {
        format!("USM cutscene: {label} — tap to skip")
    } else {
        format!("USM cutscene: {label} ({}) — tap to skip", parts.join(", "))
    }
}

/// Locates `movie_filename` inside `vfs`, demuxes its MPEG-2 PS streams via pure-Rust
/// `ogw-video::PsmfDemuxer`, and writes:
/// 1. `<cache_dir>/active_movie.ogwv`: framed Annex-B H.264 packets with microsecond PTS
///    timestamps ready to feed directly into Android's hardware `MediaCodec("video/avc")`.
/// 2. `<cache_dir>/active_movie.oma` (optional): Sony OpenMG `EA3` wrapped ATRAC3plus stream
///    for optional Android `MediaExtractor` -> `AudioTrack` playback.
pub fn prepare_android_movie(
    vfs: &MountedVfs,
    movie_filename: &str,
    cache_dir: &Path,
) -> Result<PreparedAndroidMovie, String> {
    match prepare_android_movie_outcome(vfs, movie_filename, cache_dir)? {
        AndroidMovieOutcome::Ready(prepared) => Ok(prepared),
        AndroidMovieOutcome::UsmFallback { message, .. } => Err(message),
    }
}

/// Demuxes any `PsmfDemuxer` into `<cache_dir>/active_movie.ogwv` (+ optional `.oma`).
pub fn prepare_from_demuxer<R: std::io::Read + std::io::Seek>(
    mut demuxer: PsmfDemuxer<R>,
    movie_filename: &str,
    cache_dir: &Path,
) -> Result<PreparedAndroidMovie, String> {
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("failed to create movie cache dir: {e}"))?;

    let hdr = demuxer.header().clone();
    let width = hdr.video_width.max(16);
    let height = hdr.video_height.max(16);
    let audio_channels = hdr.audio_channels.clamp(1, 2);
    let audio_sample_rate = if hdr.audio_sample_rate > 0 {
        hdr.audio_sample_rate
    } else {
        44_100
    };
    let duration_secs = hdr.duration_seconds();

    let video_path = cache_dir.join("active_movie.ogwv");
    let video_tmp = cache_dir.join("active_movie.ogwv.tmp");
    let file = File::create(&video_tmp).map_err(|e| format!("create ogwv failed: {e}"))?;
    let mut writer = BufWriter::with_capacity(128 * 1024, file);

    // 24-byte OGWV header (little-endian):
    // [0..4]   magic "OGWV"
    // [4..6]   width (u16)
    // [6..8]   height (u16)
    // [8..12]  fps_num (30000)
    // [12..16] fps_den (1001)
    // [16..20] audio_sample_rate (u32)
    // [20..22] audio_channels (u16)
    // [22..24] codec_id (u16 = OGWV_CODEC_H264)
    write_ogwv_header(
        &mut writer,
        width,
        height,
        30_000,
        1_001,
        audio_sample_rate,
        u16::from(audio_channels),
        AndroidVideoCodec::H264.ogwv_codec_id(),
    )?;

    let mut at3_es = Vec::new();
    let mut first_video_pts: Option<u64> = None;
    let mut last_pts_us: u64 = 0;
    let mut video_packet_count = 0u64;

    while let Some(pkt) = demuxer
        .next_packet()
        .map_err(|e| format!("PSMF demux error: {e}"))?
    {
        match pkt.stream {
            StreamKind::VideoH264 => {
                if pkt.payload.is_empty() {
                    continue;
                }
                let pts_us = if let Some(pts) = pkt.pts {
                    let base = *first_video_pts.get_or_insert(pts);
                    let delta_ticks = pts.saturating_sub(base);
                    let us = delta_ticks.saturating_mul(1_000_000) / PTS_CLOCK_HZ;
                    last_pts_us = us;
                    us
                } else {
                    last_pts_us
                };
                let len = u32::try_from(pkt.payload.len())
                    .map_err(|_| "H.264 packet exceeds 4 GiB".to_string())?;
                writer
                    .write_all(&pts_us.to_le_bytes())
                    .and_then(|_| writer.write_all(&len.to_le_bytes()))
                    .and_then(|_| writer.write_all(&pkt.payload))
                    .map_err(|e| format!("write ogwv packet failed: {e}"))?;
                video_packet_count += 1;
            }
            StreamKind::AudioAtrac3Plus => {
                at3_es.extend_from_slice(&pkt.payload);
            }
        }
    }

    writer
        .flush()
        .map_err(|e| format!("flush ogwv failed: {e}"))?;
    drop(writer);

    if video_packet_count == 0 {
        let _ = std::fs::remove_file(&video_tmp);
        return Err(format!("PMF {movie_filename:?} contained 0 H.264 packets"));
    }

    std::fs::rename(&video_tmp, &video_path).map_err(|e| format!("rename ogwv failed: {e}"))?;

    // Clear any stale WAV audio left over from a previous USM cutscene.
    let stale_wav = cache_dir.join("active_movie.wav");
    if stale_wav.exists() {
        let _ = std::fs::remove_file(&stale_wav);
    }

    let audio_oma_path = if let Some(oma) = wrap_psp_atrac3plus_as_oma(&at3_es) {
        let p = cache_dir.join("active_movie.oma");
        std::fs::write(&p, oma).map_err(|e| format!("write oma audio failed: {e}"))?;
        Some(p)
    } else {
        None
    };

    Ok(PreparedAndroidMovie {
        filename: movie_filename.to_string(),
        video_packets_path: video_path,
        audio_oma_path,
        audio_wav_path: None,
        video_codec: AndroidVideoCodec::H264,
        width,
        height,
        audio_channels,
        audio_sample_rate,
        duration_secs,
        video_packet_count,
    })
}

/// Demuxes a CRI Sofdec2 `.usm` container via [`UsmDemuxer`] into:
/// 1. `<cache_dir>/active_movie.ogwv`: framed elementary video (`@SFV`) packets with microsecond
///    PTS timestamps and the matching `OGWV_CODEC_*` ID in bytes `[22..24]`.
/// 2. `<cache_dir>/active_movie.wav` (optional): decoded PCM16 RIFF `WAVE` audio from the `@SFA`
///    CRI ADX or HCA elementary stream via `ogw-audio`.
pub fn prepare_from_usm_demuxer<R: Read + Seek>(
    mut demuxer: UsmDemuxer<R>,
    movie_filename: &str,
    cache_dir: &Path,
) -> Result<PreparedAndroidMovie, String> {
    let info = demuxer.info().clone();
    let video_codec = AndroidVideoCodec::from_usm_codec(info.video_codec)
        .ok_or_else(|| format!("unsupported USM video codec: {:?}", info.video_codec))?;

    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("failed to create movie cache dir: {e}"))?;

    let width = u16::try_from(info.width.min(u32::from(u16::MAX)))
        .unwrap_or(1280)
        .max(16);
    let height = u16::try_from(info.height.min(u32::from(u16::MAX)))
        .unwrap_or(720)
        .max(16);
    let (fps_num, fps_den) = if info.fps_num > 0 && info.fps_den > 0 {
        (info.fps_num, info.fps_den)
    } else {
        (30_000, 1_001)
    };
    let frame_interval_us =
        (u64::from(fps_den).saturating_mul(1_000_000) / u64::from(fps_num)).max(1);

    let mut audio_sample_rate = if info.audio_sample_rate > 0 {
        info.audio_sample_rate
    } else {
        44_100
    };
    let mut audio_channels = info.audio_channels.clamp(1, 2);

    let video_path = cache_dir.join("active_movie.ogwv");
    let video_tmp = cache_dir.join("active_movie.ogwv.tmp");
    let file = File::create(&video_tmp).map_err(|e| format!("create ogwv failed: {e}"))?;
    let mut writer = BufWriter::with_capacity(128 * 1024, file);

    write_ogwv_header(
        &mut writer,
        width,
        height,
        fps_num,
        fps_den,
        audio_sample_rate,
        u16::from(audio_channels),
        video_codec.ogwv_codec_id(),
    )?;

    demuxer
        .reset()
        .map_err(|e| format!("USM reset error: {e}"))?;

    let mut audio_es = Vec::new();
    let mut video_ch: Option<u8> = None;
    let mut audio_ch: Option<u8> = None;
    let mut base_frame_time: Option<u32> = None;
    let mut last_pts_us: u64 = 0;
    let mut video_packet_count: u64 = 0;

    loop {
        let chunk = match demuxer.read_next_chunk() {
            Ok(Some(c)) => c,
            Ok(None) => break,
            Err(e) => {
                let _ = std::fs::remove_file(&video_tmp);
                return Err(format!("USM demux error: {e}"));
            }
        };
        if !chunk.is_stream_payload() || chunk.payload.is_empty() {
            continue;
        }
        match chunk.kind {
            UsmChunkKind::Video => {
                if *video_ch.get_or_insert(chunk.channel) != chunk.channel {
                    continue;
                }
                let pts_us = if video_packet_count == 0 {
                    base_frame_time = Some(chunk.frame_time);
                    0
                } else if chunk.frame_rate > 0 && chunk.frame_time > 0 {
                    let base = base_frame_time.unwrap_or(0);
                    if chunk.frame_time >= base {
                        let delta = u64::from(chunk.frame_time - base);
                        let raw_us = delta.saturating_mul(1_000_000) / u64::from(chunk.frame_rate);
                        raw_us.max(last_pts_us)
                    } else {
                        last_pts_us.saturating_add(frame_interval_us)
                    }
                } else {
                    last_pts_us.saturating_add(frame_interval_us)
                };
                last_pts_us = pts_us;

                let len = match u32::try_from(chunk.payload.len()) {
                    Ok(l) => l,
                    Err(_) => {
                        let _ = std::fs::remove_file(&video_tmp);
                        return Err("USM video packet exceeds 4 GiB".to_string());
                    }
                };
                if let Err(e) = writer
                    .write_all(&pts_us.to_le_bytes())
                    .and_then(|_| writer.write_all(&len.to_le_bytes()))
                    .and_then(|_| writer.write_all(&chunk.payload))
                {
                    let _ = std::fs::remove_file(&video_tmp);
                    return Err(format!("write ogwv packet failed: {e}"));
                }
                video_packet_count += 1;
            }
            UsmChunkKind::Audio if *audio_ch.get_or_insert(chunk.channel) == chunk.channel => {
                audio_es.extend_from_slice(&chunk.payload);
            }
            _ => {}
        }
    }

    if let Err(e) = writer.flush() {
        let _ = std::fs::remove_file(&video_tmp);
        return Err(format!("flush ogwv failed: {e}"));
    }
    drop(writer);

    if video_packet_count == 0 {
        let _ = std::fs::remove_file(&video_tmp);
        return Err(format!("USM {movie_filename:?} contained 0 video packets"));
    }

    // Decode optional `@SFA` CRI ADX / HCA audio stream into PCM16 WAV.
    let decoded_audio = decode_usm_audio(&audio_es, info.audio_codec);
    let mut audio_wav_path = None;
    let mut duration_secs = info.duration_secs;

    if let Some(decoded) = decoded_audio {
        if !decoded.samples.is_empty() {
            let dec_sr = decoded.info.sample_rate.max(1);
            let dec_ch = decoded.info.channels.clamp(1, 2);
            if dec_sr != audio_sample_rate || (dec_ch as u8) != audio_channels {
                audio_sample_rate = dec_sr;
                audio_channels = dec_ch as u8;
                patch_ogwv_audio_header(&video_tmp, audio_sample_rate, dec_ch)?;
            }
            if duration_secs <= 0.0 {
                duration_secs = decoded.frame_count() as f64 / f64::from(dec_sr);
            }
            let wav_path = cache_dir.join("active_movie.wav");
            write_pcm16_wav(&wav_path, &decoded.samples, dec_ch, dec_sr)?;
            audio_wav_path = Some(wav_path);
        }
    }

    if duration_secs <= 0.0 {
        duration_secs = last_pts_us.saturating_add(frame_interval_us) as f64 / 1_000_000.0;
    }

    // Clear any stale OMA or WAV file so playback never mixes audio from a prior cutscene.
    let stale_oma = cache_dir.join("active_movie.oma");
    if stale_oma.exists() {
        let _ = std::fs::remove_file(&stale_oma);
    }
    if audio_wav_path.is_none() {
        let stale_wav = cache_dir.join("active_movie.wav");
        if stale_wav.exists() {
            let _ = std::fs::remove_file(&stale_wav);
        }
    }

    std::fs::rename(&video_tmp, &video_path).map_err(|e| format!("rename ogwv failed: {e}"))?;

    Ok(PreparedAndroidMovie {
        filename: movie_filename.to_string(),
        video_packets_path: video_path,
        audio_oma_path: None,
        audio_wav_path,
        video_codec,
        width,
        height,
        audio_channels,
        audio_sample_rate,
        duration_secs,
        video_packet_count,
    })
}

#[allow(clippy::too_many_arguments)]
fn write_ogwv_header<W: Write>(
    writer: &mut W,
    width: u16,
    height: u16,
    fps_num: u32,
    fps_den: u32,
    audio_sample_rate: u32,
    audio_channels: u16,
    codec_id: u16,
) -> Result<(), String> {
    writer
        .write_all(OGWV_MAGIC)
        .and_then(|_| writer.write_all(&width.to_le_bytes()))
        .and_then(|_| writer.write_all(&height.to_le_bytes()))
        .and_then(|_| writer.write_all(&fps_num.to_le_bytes()))
        .and_then(|_| writer.write_all(&fps_den.to_le_bytes()))
        .and_then(|_| writer.write_all(&audio_sample_rate.to_le_bytes()))
        .and_then(|_| writer.write_all(&audio_channels.to_le_bytes()))
        .and_then(|_| writer.write_all(&codec_id.to_le_bytes()))
        .map_err(|e| format!("write ogwv header failed: {e}"))
}

fn patch_ogwv_audio_header(
    ogwv_path: &Path,
    audio_sample_rate: u32,
    audio_channels: u16,
) -> Result<(), String> {
    let mut file = OpenOptions::new()
        .write(true)
        .open(ogwv_path)
        .map_err(|e| format!("reopen ogwv header failed: {e}"))?;
    file.seek(SeekFrom::Start(16))
        .and_then(|_| file.write_all(&audio_sample_rate.to_le_bytes()))
        .and_then(|_| file.write_all(&audio_channels.to_le_bytes()))
        .and_then(|_| file.flush())
        .map_err(|e| format!("patch ogwv audio header failed: {e}"))
}

fn decode_usm_audio(
    audio_es: &[u8],
    codec: Option<UsmAudioCodec>,
) -> Option<ogw_audio::DecodedAudio> {
    if audio_es.is_empty() {
        return None;
    }
    match codec {
        Some(UsmAudioCodec::Adx) => ogw_audio::decode_adx(audio_es).ok(),
        Some(UsmAudioCodec::Hca) => ogw_audio::decode_hca(audio_es).ok(),
        _ => ogw_audio::decode_audio(audio_es).ok(),
    }
}

fn write_pcm16_wav(
    path: &Path,
    samples: &[i16],
    channels: u16,
    sample_rate: u32,
) -> Result<(), String> {
    let data_bytes = u32::try_from(
        samples
            .len()
            .checked_mul(2)
            .ok_or_else(|| "WAV payload size overflow".to_string())?,
    )
    .map_err(|_| "WAV payload exceeds 4 GiB".to_string())?;
    let riff_size = data_bytes
        .checked_add(36)
        .ok_or_else(|| "WAV RIFF size overflow".to_string())?;
    let block_align = channels
        .checked_mul(2)
        .ok_or_else(|| "WAV block_align overflow".to_string())?;
    let byte_rate = sample_rate
        .checked_mul(u32::from(block_align))
        .ok_or_else(|| "WAV byte_rate overflow".to_string())?;

    let tmp = path.with_extension("wav.tmp");
    let file = File::create(&tmp).map_err(|e| format!("create wav failed: {e}"))?;
    let mut writer = BufWriter::with_capacity(64 * 1024, file);
    writer
        .write_all(b"RIFF")
        .and_then(|_| writer.write_all(&riff_size.to_le_bytes()))
        .and_then(|_| writer.write_all(b"WAVE"))
        .and_then(|_| writer.write_all(b"fmt "))
        .and_then(|_| writer.write_all(&16u32.to_le_bytes()))
        .and_then(|_| writer.write_all(&1u16.to_le_bytes()))
        .and_then(|_| writer.write_all(&channels.to_le_bytes()))
        .and_then(|_| writer.write_all(&sample_rate.to_le_bytes()))
        .and_then(|_| writer.write_all(&byte_rate.to_le_bytes()))
        .and_then(|_| writer.write_all(&block_align.to_le_bytes()))
        .and_then(|_| writer.write_all(&16u16.to_le_bytes()))
        .and_then(|_| writer.write_all(b"data"))
        .and_then(|_| writer.write_all(&data_bytes.to_le_bytes()))
        .map_err(|e| format!("write wav header failed: {e}"))?;

    for &s in samples {
        writer
            .write_all(&s.to_le_bytes())
            .map_err(|e| format!("write wav sample failed: {e}"))?;
    }
    writer
        .flush()
        .map_err(|e| format!("flush wav failed: {e}"))?;
    drop(writer);
    std::fs::rename(&tmp, path).map_err(|e| format!("rename wav failed: {e}"))?;
    Ok(())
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

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_video::build_synthetic_pmf;
    use std::io::Cursor;

    #[test]
    fn prepares_android_mediacodec_ogwv_and_oma_from_synthetic_pmf() {
        let cache = std::env::temp_dir().join(format!(
            "ogw_android_movie_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let h264 = [
            0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1E, 0x00, 0x00, 0x00, 0x01, 0x68, 0xCE,
        ];
        let mut at3 = vec![0x0F, 0xD0, 0x28, 0x00, 0x00, 0x00, 0x00, 0x00]; // (0+1)*8 = 8 bytes
        at3.extend_from_slice(&[0x55; 8]);

        let pmf = build_synthetic_pmf(&h264, 90_000, &at3, 90_000);
        let demux = PsmfDemuxer::open(Cursor::new(pmf)).unwrap();
        let prepared = prepare_from_demuxer(demux, "TEST_OP.pmf", &cache).unwrap();

        assert_eq!(prepared.width, 480);
        assert_eq!(prepared.height, 272);
        assert_eq!(prepared.video_packet_count, 1);
        assert!(prepared.video_packets_path.is_file());
        assert!(prepared
            .audio_oma_path
            .as_ref()
            .is_some_and(|p| p.is_file()));

        // Verify OGWV binary framing header + 1st packet
        let raw = std::fs::read(&prepared.video_packets_path).unwrap();
        assert_eq!(&raw[0..4], OGWV_MAGIC);
        assert_eq!(u16::from_le_bytes([raw[4], raw[5]]), 480);
        assert_eq!(u16::from_le_bytes([raw[6], raw[7]]), 272);
        let pkt_pts = u64::from_le_bytes(raw[24..32].try_into().unwrap());
        let pkt_len = u32::from_le_bytes(raw[32..36].try_into().unwrap()) as usize;
        assert_eq!(pkt_pts, 0);
        assert_eq!(pkt_len, h264.len());
        assert_eq!(&raw[36..36 + pkt_len], &h264);

        let _ = std::fs::remove_dir_all(&cache);
    }

    #[test]
    fn locates_ps3_usm_and_falls_back_gracefully_with_metadata() {
        let root = std::env::temp_dir().join(format!(
            "ogw_android_usm_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let movie_dir = root.join("PS3_GAME/USRDIR/MOVIE");
        let cache = root.join("cache");
        std::fs::create_dir_all(&movie_dir).unwrap();

        let mut sfb = vec![0u8; 0x300];
        sfb[0..4].copy_from_slice(b".SFB");
        sfb[0x220..0x22A].copy_from_slice(b"BLJS-10238");
        std::fs::write(root.join("PS3_DISC.SFB"), &sfb).unwrap();

        // Minimal valid 32-byte CRID chunk header
        let mut usm = vec![0u8; USM_CHUNK_HEADER_SIZE];
        usm[0..4].copy_from_slice(b"CRID");
        usm[4..8].copy_from_slice(&(24u32).to_be_bytes());
        usm[0x09] = 24; // data_offset
        usm[0x0F] = 0x01; // header chunk
        std::fs::write(movie_dir.join("ending00.usm"), &usm).unwrap();

        let vfs = MountedVfs::open(&root).unwrap();
        assert_eq!(
            locate_movie_on_umd(&vfs, "ending00.usm").as_deref(),
            Some("PS3_GAME/USRDIR/MOVIE/ending00.usm")
        );

        let outcome = prepare_android_movie_outcome(&vfs, "ending00.usm", &cache).unwrap();
        match outcome {
            AndroidMovieOutcome::UsmFallback {
                filename, message, ..
            } => {
                assert_eq!(filename, "ending00.usm");
                assert!(message.contains("ending00.usm"));
                assert!(message.contains("tap to skip"));
            }
            AndroidMovieOutcome::Ready(_) => panic!("expected USM fallback outcome"),
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn formats_usm_handoff_message_with_alpha_stream_metadata() {
        let info = UsmInfo {
            width: 1280,
            height: 720,
            duration_secs: 263.5,
            has_alpha: true,
            alpha_info: Some(ogw_video::UsmAlphaInfo {
                width: 1280,
                height: 720,
                alpha_type: 1,
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(usm_has_alpha_stream(&info));
        let msg = format_usm_handoff_message("ENDING00.USM", &info);
        assert!(msg.contains("1280x720"));
        assert!(msg.contains("+@ALP 1280x720"));
        assert!(msg.contains("263.5s"));
    }

    fn build_test_utf_table(table_name: &str, cols: &[(&str, u8, &[u8])]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut push_str = |s: &str| -> u32 {
            let off = strings.len() as u32;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            off
        };
        let table_name_off = push_str(table_name);
        let mut col_defs = Vec::new();
        for &(name, flags, const_data) in cols {
            let name_off = push_str(name);
            col_defs.push(flags);
            col_defs.extend_from_slice(&name_off.to_be_bytes());
            if (flags & 0xF0) == 0x30 {
                col_defs.extend_from_slice(const_data);
            }
        }
        let rows_off = 24 + col_defs.len();
        let strings_off = rows_off;
        let data_off = strings_off + strings.len();
        let mut body = Vec::new();
        body.extend_from_slice(&(rows_off as u32).to_be_bytes());
        body.extend_from_slice(&(strings_off as u32).to_be_bytes());
        body.extend_from_slice(&(data_off as u32).to_be_bytes());
        body.extend_from_slice(&table_name_off.to_be_bytes());
        body.extend_from_slice(&(cols.len() as u16).to_be_bytes());
        body.extend_from_slice(&0u16.to_be_bytes()); // row_len (all constant columns)
        body.extend_from_slice(&1u32.to_be_bytes()); // 1 row
        body.extend_from_slice(&col_defs);
        body.extend_from_slice(&strings);
        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"@UTF");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn build_test_usm_chunk(
        magic: &[u8; 4],
        data_type: u8,
        frame_time: u32,
        frame_rate: u32,
        payload: &[u8],
    ) -> Vec<u8> {
        let data_offset: u8 = 0x18;
        let chunk_size = u32::from(data_offset) + (payload.len() as u32);
        let mut out = Vec::with_capacity(8 + chunk_size as usize);
        out.extend_from_slice(magic);
        out.extend_from_slice(&chunk_size.to_be_bytes());
        out.push(0);
        out.push(data_offset);
        out.extend_from_slice(&0u16.to_be_bytes());
        out.push(0); // channel
        out.push(0);
        out.push(0);
        out.push(data_type);
        out.extend_from_slice(&frame_time.to_be_bytes());
        out.extend_from_slice(&frame_rate.to_be_bytes());
        out.extend_from_slice(&[0u8; 8]);
        out.extend_from_slice(payload);
        out
    }

    fn build_synthetic_usm_with_streams(
        video_codec_code: u8,
        video_packets: &[(u32, &[u8])],
        audio_codec_code: u8,
        audio_sr: u32,
        audio_ch: u8,
        audio_bytes: &[u8],
    ) -> Vec<u8> {
        let sfv_utf = build_test_utf_table(
            "VIDEO_HDRINFO",
            &[
                ("width", 0x34, &1280u32.to_be_bytes()),
                ("height", 0x34, &720u32.to_be_bytes()),
                ("framerate_n", 0x34, &30000u32.to_be_bytes()),
                ("framerate_d", 0x34, &1001u32.to_be_bytes()),
                (
                    "total_frames",
                    0x34,
                    &(video_packets.len() as u32).to_be_bytes(),
                ),
                ("mpeg_codec", 0x30, &[video_codec_code]),
            ],
        );
        let sfa_utf = build_test_utf_table(
            "AUDIO_HDRINFO",
            &[
                ("audio_codec", 0x30, &[audio_codec_code]),
                ("sampling_rate", 0x34, &audio_sr.to_be_bytes()),
                ("num_channels", 0x30, &[audio_ch]),
            ],
        );
        let mut usm = Vec::new();
        usm.extend_from_slice(&build_test_usm_chunk(b"CRID", 1, 0, 30, &[]));
        usm.extend_from_slice(&build_test_usm_chunk(b"@SFV", 1, 0, 2997, &sfv_utf));
        usm.extend_from_slice(&build_test_usm_chunk(b"@SFA", 1, 0, 2997, &sfa_utf));
        for &(ft, pkt) in video_packets {
            usm.extend_from_slice(&build_test_usm_chunk(b"@SFV", 0, ft, 2997, pkt));
        }
        if !audio_bytes.is_empty() {
            let mid = audio_bytes.len() / 2;
            usm.extend_from_slice(&build_test_usm_chunk(
                b"@SFA",
                0,
                0,
                2997,
                &audio_bytes[..mid],
            ));
            usm.extend_from_slice(&build_test_usm_chunk(
                b"@SFA",
                0,
                0,
                2997,
                &audio_bytes[mid..],
            ));
        }
        usm
    }

    fn mount_temp_ps3_usm(usm_name: &str, bytes: &[u8]) -> (PathBuf, MountedVfs, PathBuf) {
        let root = std::env::temp_dir().join(format!(
            "ogw_android_usm_parity_{}_{}_{}",
            usm_name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let movie_dir = root.join("PS3_GAME/USRDIR/MOVIE");
        let cache = root.join("cache");
        std::fs::create_dir_all(&movie_dir).unwrap();
        let mut sfb = vec![0u8; 0x300];
        sfb[0..4].copy_from_slice(b".SFB");
        sfb[0x220..0x22A].copy_from_slice(b"BLJS-10238");
        std::fs::write(root.join("PS3_DISC.SFB"), &sfb).unwrap();
        std::fs::write(movie_dir.join(usm_name), bytes).unwrap();
        let vfs = MountedVfs::open(&root).unwrap();
        (root, vfs, cache)
    }

    fn assert_valid_pcm16_wav(path: &Path, expected_channels: u16, expected_sample_rate: u32) {
        let wav = std::fs::read(path).unwrap();
        assert!(
            wav.len() > 44,
            "WAV file must contain header + PCM16 payload"
        );
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(&wav[12..16], b"fmt ");
        assert_eq!(u32::from_le_bytes(wav[16..20].try_into().unwrap()), 16);
        assert_eq!(u16::from_le_bytes(wav[20..22].try_into().unwrap()), 1); // PCM
        assert_eq!(
            u16::from_le_bytes(wav[22..24].try_into().unwrap()),
            expected_channels
        );
        assert_eq!(
            u32::from_le_bytes(wav[24..28].try_into().unwrap()),
            expected_sample_rate
        );
        assert_eq!(u16::from_le_bytes(wav[34..36].try_into().unwrap()), 16);
        assert_eq!(&wav[36..40], b"data");
        let data_len = u32::from_le_bytes(wav[40..44].try_into().unwrap()) as usize;
        assert!(data_len > 0);
        assert_eq!(wav.len(), 44 + data_len);
    }

    #[test]
    fn prepares_usm_h264_with_adx_audio_as_ogwv_and_wav() {
        let adx = ogw_audio::build_synthetic_adx(&[1200i16; 128], 2, 44_100, None, 0);
        let p0 = [0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0x00, 0x1E];
        let p1 = [0x00, 0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x21];
        let usm = build_synthetic_usm_with_streams(5, &[(0, &p0), (100, &p1)], 2, 44_100, 2, &adx);
        let (root, vfs, cache) = mount_temp_ps3_usm("op_h264.usm", &usm);

        let outcome = prepare_android_movie_outcome(&vfs, "op_h264.usm", &cache).unwrap();
        let prepared = match outcome {
            AndroidMovieOutcome::Ready(p) => p,
            AndroidMovieOutcome::UsmFallback { message, .. } => {
                panic!("expected Ready for H.264 USM, got fallback: {message}")
            }
        };

        assert_eq!(prepared.video_codec, AndroidVideoCodec::H264);
        assert_eq!(prepared.width, 1280);
        assert_eq!(prepared.height, 720);
        assert_eq!(prepared.video_packet_count, 2);
        assert!(prepared.audio_oma_path.is_none());
        let wav_path = prepared.audio_wav_path.as_ref().expect("staged WAV audio");
        assert_eq!(prepared.effective_audio_path(), Some(wav_path.as_path()));
        assert_valid_pcm16_wav(wav_path, 2, 44_100);

        let raw = std::fs::read(&prepared.video_packets_path).unwrap();
        assert_eq!(&raw[0..4], OGWV_MAGIC);
        assert_eq!(u16::from_le_bytes([raw[4], raw[5]]), 1280);
        assert_eq!(u16::from_le_bytes([raw[6], raw[7]]), 720);
        assert_eq!(u16::from_le_bytes([raw[22], raw[23]]), OGWV_CODEC_H264);
        let pts0 = u64::from_le_bytes(raw[24..32].try_into().unwrap());
        let len0 = u32::from_le_bytes(raw[32..36].try_into().unwrap()) as usize;
        assert_eq!(pts0, 0);
        assert_eq!(&raw[36..36 + len0], &p0);
        let off1 = 36 + len0;
        let pts1 = u64::from_le_bytes(raw[off1..off1 + 8].try_into().unwrap());
        let len1 = u32::from_le_bytes(raw[off1 + 8..off1 + 12].try_into().unwrap()) as usize;
        assert_eq!(pts1, 100u64 * 1_000_000 / 2997);
        assert_eq!(&raw[off1 + 12..off1 + 12 + len1], &p1);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn prepares_usm_mpeg2_with_hca_audio_as_ogwv_and_wav() {
        let hca = ogw_audio::build_synthetic_hca(2, 48_000, 2, 0, None);
        let p0 = [0x00, 0x00, 0x01, 0xB3, 0x50, 0x02, 0xD0, 0x15];
        let usm = build_synthetic_usm_with_streams(2, &[(0, &p0)], 4, 48_000, 2, &hca);
        let (root, vfs, cache) = mount_temp_ps3_usm("ed_mpeg2.usm", &usm);

        let outcome = prepare_android_movie_outcome(&vfs, "ed_mpeg2.usm", &cache).unwrap();
        let prepared = match outcome {
            AndroidMovieOutcome::Ready(p) => p,
            AndroidMovieOutcome::UsmFallback { message, .. } => {
                panic!("expected Ready for MPEG-2 USM, got fallback: {message}")
            }
        };

        assert_eq!(prepared.video_codec, AndroidVideoCodec::Mpeg2);
        assert_eq!(prepared.video_packet_count, 1);
        let wav_path = prepared.audio_wav_path.as_ref().expect("staged WAV audio");
        assert_valid_pcm16_wav(wav_path, 2, 48_000);

        let raw = std::fs::read(&prepared.video_packets_path).unwrap();
        assert_eq!(&raw[0..4], OGWV_MAGIC);
        assert_eq!(u16::from_le_bytes([raw[22], raw[23]]), OGWV_CODEC_MPEG2);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn falls_back_gracefully_for_unsupported_corrupt_or_empty_usm() {
        // 1. Unsupported video codec (code 99)
        let unsupported =
            build_synthetic_usm_with_streams(99, &[(0, &[1, 2, 3, 4])], 2, 44_100, 2, &[]);
        let (root1, vfs1, cache1) = mount_temp_ps3_usm("bad_codec.usm", &unsupported);
        assert!(matches!(
            prepare_android_movie_outcome(&vfs1, "bad_codec.usm", &cache1).unwrap(),
            AndroidMovieOutcome::UsmFallback { .. }
        ));
        let _ = std::fs::remove_dir_all(&root1);

        // 2. Corrupt header/payload bytes with .usm extension
        let (root2, vfs2, cache2) = mount_temp_ps3_usm("corrupt.usm", b"NOT_A_VALID_USM_FILE");
        assert!(matches!(
            prepare_android_movie_outcome(&vfs2, "corrupt.usm", &cache2).unwrap(),
            AndroidMovieOutcome::UsmFallback { .. }
        ));
        let _ = std::fs::remove_dir_all(&root2);

        // 3. Valid H.264 header with 0 video packets
        let empty_vid = build_synthetic_usm_with_streams(5, &[], 2, 44_100, 2, &[]);
        let (root3, vfs3, cache3) = mount_temp_ps3_usm("empty.usm", &empty_vid);
        assert!(matches!(
            prepare_android_movie_outcome(&vfs3, "empty.usm", &cache3).unwrap(),
            AndroidMovieOutcome::UsmFallback { .. }
        ));
        let _ = std::fs::remove_dir_all(&root3);
    }
}
