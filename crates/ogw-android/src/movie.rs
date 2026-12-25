use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use ogw_vfs::MountedVfs;
use ogw_video::{
    is_usm, wrap_psp_atrac3plus_as_oma, PsmfDemuxer, StreamKind, UsmDemuxer, UsmInfo, PTS_CLOCK_HZ,
    USM_CHUNK_HEADER_SIZE,
};

/// Binary container magic written by [`prepare_android_movie`] and read by Kotlin `PmfMediaCodecPlayer`.
pub const OGWV_MAGIC: &[u8; 4] = b"OGWV";

/// Demuxed `.pmf` elementary streams staged in app cache for native Android `MediaCodec` + `AudioTrack` playback
/// without requiring `ffmpeg`.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedAndroidMovie {
    pub filename: String,
    /// Path to framed Annex-B H.264 + microsecond PTS packet file (`OGWV`).
    pub video_packets_path: PathBuf,
    /// Optional path to Sony OpenMG `EA3` OMA audio file extracted from ATRAC3plus PES stream.
    pub audio_oma_path: Option<PathBuf>,
    pub width: u16,
    pub height: u16,
    pub audio_channels: u8,
    pub audio_sample_rate: u32,
    pub duration_secs: f64,
    pub video_packet_count: u64,
}

/// Outcome returned by [`prepare_android_movie_outcome`].
#[derive(Debug, Clone, PartialEq)]
pub enum AndroidMovieOutcome {
    /// Demuxed PSP `.pmf` ready for hardware `MediaCodec` + `AudioTrack` playback.
    Ready(PreparedAndroidMovie),
    /// PS3 CRI Sofdec2 `.usm` container inspected cleanly; fall back to the skippable handoff card.
    UsmFallback {
        filename: String,
        info: UsmInfo,
        message: String,
    },
}

/// Locates `movie_filename` inside `vfs` (checking PSP and PS3 `USRDIR` / `MOVIE` paths),
/// returning either a staged `.pmf` ready for Android `MediaCodec` or a graceful `.usm` handoff
/// card description with title/duration metadata.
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
        let demuxer = UsmDemuxer::open(reader).map_err(|e| format!("USM header error: {e}"))?;
        let info = demuxer.info().clone();
        let message = format_usm_handoff_message(movie_filename, &info);
        return Ok(AndroidMovieOutcome::UsmFallback {
            filename: movie_filename.to_string(),
            info,
            message,
        });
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
    // [22..24] reserved (u16 = 0)
    writer
        .write_all(OGWV_MAGIC)
        .and_then(|_| writer.write_all(&width.to_le_bytes()))
        .and_then(|_| writer.write_all(&height.to_le_bytes()))
        .and_then(|_| writer.write_all(&30_000u32.to_le_bytes()))
        .and_then(|_| writer.write_all(&1_001u32.to_le_bytes()))
        .and_then(|_| writer.write_all(&audio_sample_rate.to_le_bytes()))
        .and_then(|_| writer.write_all(&u16::from(audio_channels).to_le_bytes()))
        .and_then(|_| writer.write_all(&0u16.to_le_bytes()))
        .map_err(|e| format!("write ogwv header failed: {e}"))?;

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
        width,
        height,
        audio_channels,
        audio_sample_rate,
        duration_secs,
        video_packet_count,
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
}
