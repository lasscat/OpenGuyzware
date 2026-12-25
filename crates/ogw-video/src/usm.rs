use std::collections::BTreeMap;
use std::io::{BufReader, Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::error::{Result, VideoError};

/// Four-byte magic identifying a CRI Sofdec2 `.usm` (`CRID`) container header chunk.
pub const USM_MAGIC: &[u8; 4] = b"CRID";
/// Fixed size in bytes of every CRI Sofdec2 chunk header.
pub const USM_CHUNK_HEADER_SIZE: usize = 32;
/// Maximum byte span scanned during `UsmDemuxer::open` when locating `@SFV`/`@SFA`/`@ALP` headers.
const HEADER_SCAN_LIMIT: u64 = 256 * 1024;
/// Upper bound on a single header `@UTF` chunk read into memory during `open`.
const MAX_HEADER_PAYLOAD_LEN: usize = 1024 * 1024;

/// Returns `true` if `data` starts with a 32-byte CRI Sofdec2 `CRID` chunk header.
pub fn is_usm(data: &[u8]) -> bool {
    data.len() >= USM_CHUNK_HEADER_SIZE && &data[0..4] == USM_MAGIC
}

/// Video codec identifier reported by `@SFV` header `mpeg_codec`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UsmVideoCodec {
    /// MPEG-1 video (`mpeg_codec == 1`).
    Mpeg1,
    /// H.264 / AVC video (`mpeg_codec == 5`).
    H264,
    /// VP9 video (`mpeg_codec == 9`).
    Vp9,
    /// Unrecognized codec code.
    Unknown(u8),
}

impl UsmVideoCodec {
    pub fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Mpeg1,
            5 => Self::H264,
            9 => Self::Vp9,
            other => Self::Unknown(other),
        }
    }
}

/// Audio codec identifier reported by `@SFA` header `audio_codec`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UsmAudioCodec {
    /// CRI ADX ADPCM (`audio_codec == 2`).
    Adx,
    /// CRI HCA (`audio_codec == 4`).
    Hca,
    /// Unrecognized codec code.
    Unknown(u8),
}

impl UsmAudioCodec {
    pub fn from_code(code: u8) -> Self {
        match code {
            2 => Self::Adx,
            4 => Self::Hca,
            other => Self::Unknown(other),
        }
    }
}

/// Stream category of a CRI Sofdec2 chunk based on its 4-byte chunk magic.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum UsmChunkKind {
    /// Video chunk (`@SFV`).
    Video,
    /// Audio chunk (`@SFA`).
    Audio,
    /// Alpha channel video chunk (`@ALP`).
    Alpha,
    /// Container, subtitle, cue, or other auxiliary chunk (`CRID`, `@SBT`, etc.).
    Other,
}

impl UsmChunkKind {
    pub fn from_magic(magic: [u8; 4]) -> Self {
        match &magic {
            b"@SFV" => Self::Video,
            b"@SFA" => Self::Audio,
            b"@ALP" => Self::Alpha,
            _ => Self::Other,
        }
    }
}

/// Parsed `@ALP` alpha-plane stream metadata from its `VIDEO_HDRINFO` `@UTF` header chunk.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UsmAlphaInfo {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub total_frames: u32,
    pub codec: Option<UsmVideoCodec>,
    /// `alpha_type` column from `@ALP` `VIDEO_HDRINFO` (`1` = separate matte/alpha stream).
    pub alpha_type: u8,
    /// `color_space` column from `@ALP` `VIDEO_HDRINFO`.
    pub color_space: u8,
    pub channel: u8,
}

impl UsmAlphaInfo {
    /// Returns the alpha stream frame rate in frames per second (`0.0` when unset).
    pub fn fps(&self) -> f64 {
        if self.fps_num > 0 && self.fps_den > 0 {
            f64::from(self.fps_num) / f64::from(self.fps_den)
        } else {
            0.0
        }
    }
}

/// Parsed container and stream metadata gathered from CRI Sofdec2 header chunks.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
pub struct UsmInfo {
    pub width: u32,
    pub height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub total_frames: u32,
    pub duration_secs: f64,
    pub video_codec: Option<UsmVideoCodec>,
    pub audio_codec: Option<UsmAudioCodec>,
    pub audio_sample_rate: u32,
    pub audio_channels: u8,
    pub audio_total_samples: u32,
    pub has_alpha: bool,
    #[serde(default)]
    pub alpha_info: Option<UsmAlphaInfo>,
    pub filenames: Vec<String>,
}

/// A single demuxed CRI Sofdec2 chunk returned by `UsmDemuxer::read_next_chunk`.
#[derive(Debug, Clone)]
pub struct UsmChunk {
    pub kind: UsmChunkKind,
    pub magic: [u8; 4],
    pub channel: u8,
    /// Raw `data_type` byte from chunk header `+0x0F` (low 2 bits select payload/header/end/meta).
    pub data_type: u8,
    pub frame_time: u32,
    pub frame_rate: u32,
    pub payload: Vec<u8>,
}

impl UsmChunk {
    /// Returns `true` when this chunk carries elementary stream payload bytes (`data_type & 0x03 == 0`).
    pub fn is_stream_payload(&self) -> bool {
        (self.data_type & 0x03) == 0
    }
}

#[derive(Debug, Clone, Copy)]
struct RawChunkHeader {
    magic: [u8; 4],
    chunk_size: u32,
    data_offset: u8,
    padding_size: u16,
    channel_number: u8,
    data_type: u8,
    frame_time: u32,
    frame_rate: u32,
}

impl RawChunkHeader {
    fn parse(buf: &[u8; USM_CHUNK_HEADER_SIZE]) -> Self {
        let magic = [buf[0], buf[1], buf[2], buf[3]];
        let chunk_size = u32::from_be_bytes(buf[0x04..0x08].try_into().unwrap());
        let data_offset = buf[0x09];
        let padding_size = u16::from_be_bytes(buf[0x0A..0x0C].try_into().unwrap());
        let channel_number = buf[0x0C];
        let data_type = buf[0x0F];
        let frame_time = u32::from_be_bytes(buf[0x10..0x14].try_into().unwrap());
        let frame_rate = u32::from_be_bytes(buf[0x14..0x18].try_into().unwrap());
        Self {
            magic,
            chunk_size,
            data_offset,
            padding_size,
            channel_number,
            data_type,
            frame_time,
            frame_rate,
        }
    }

    fn payload_type(self) -> u8 {
        self.data_type & 0x03
    }

    fn total_len(self) -> u64 {
        8u64.saturating_add(u64::from(self.chunk_size))
    }

    /// Computes `(payload_start, payload_len, next_chunk_pos)` bounded safely within `file_len`.
    fn bounds(self, chunk_start: u64, file_len: u64) -> Result<(u64, usize, u64)> {
        let total = self.total_len();
        if total < USM_CHUNK_HEADER_SIZE as u64 {
            return Err(VideoError::InvalidUsm(format!(
                "chunk at 0x{chunk_start:x} has invalid chunk_size {} (total {total} < {USM_CHUNK_HEADER_SIZE})",
                self.chunk_size
            )));
        }
        let chunk_end = chunk_start.saturating_add(total);
        if chunk_end > file_len {
            return Err(VideoError::InvalidUsm(format!(
                "chunk at 0x{chunk_start:x} extends past EOF (end 0x{chunk_end:x} > len 0x{file_len:x})"
            )));
        }

        let payload_rel_start = 8u64.saturating_add(u64::from(self.data_offset));
        let payload_rel_end = total.saturating_sub(u64::from(self.padding_size));
        if payload_rel_start > total || payload_rel_end < payload_rel_start {
            return Ok((chunk_end, 0, chunk_end));
        }

        let payload_start = chunk_start.saturating_add(payload_rel_start);
        let payload_len = usize::try_from(payload_rel_end - payload_rel_start).map_err(|_| {
            VideoError::InvalidUsm(format!(
                "chunk payload at 0x{chunk_start:x} exceeds addressable size"
            ))
        })?;
        Ok((payload_start, payload_len, chunk_end))
    }
}

struct ChunkEntry {
    chunk_start: u64,
    hdr: RawChunkHeader,
    payload_start: u64,
    payload_len: usize,
    next_pos: u64,
}

/// Concatenated elementary streams extracted from a CRI Sofdec2 container:
/// `(video_bytes, audio_bytes, optional_alpha_bytes)`.
pub type UsmStreamsWithAlpha = (Vec<u8>, Vec<u8>, Option<Vec<u8>>);

/// Streaming demuxer for CRI Sofdec2 `.usm` (`CRID`) video containers.
pub struct UsmDemuxer<R: Read + Seek> {
    reader: BufReader<R>,
    file_len: u64,
    pos: u64,
    info: UsmInfo,
}

impl<R: Read + Seek> UsmDemuxer<R> {
    /// Opens a `.usm` container from any `Read + Seek` source.
    ///
    /// Scans only the initial header chunks (stopping once headers are parsed and the first stream
    /// payload is reached, or after 256 KiB) so opening very large `.usm` files is near-instant.
    pub fn open(mut raw_reader: R) -> Result<Self> {
        let file_len = raw_reader.seek(SeekFrom::End(0))?;
        raw_reader.seek(SeekFrom::Start(0))?;

        if file_len < USM_CHUNK_HEADER_SIZE as u64 {
            return Err(VideoError::InvalidUsm(format!(
                "file shorter than {USM_CHUNK_HEADER_SIZE} bytes"
            )));
        }

        let mut reader = BufReader::with_capacity(64 * 1024, raw_reader);
        let mut first_hdr = [0u8; USM_CHUNK_HEADER_SIZE];
        reader.read_exact(&mut first_hdr)?;
        if !is_usm(&first_hdr) {
            return Err(VideoError::InvalidUsm(format!(
                "expected CRID magic, got {:02X?}",
                &first_hdr[0..4]
            )));
        }

        reader.seek(SeekFrom::Start(0))?;

        let mut info = UsmInfo::default();
        let mut pos = 0u64;
        let mut saw_sfv = false;
        let mut saw_sfa = false;
        let mut saw_alp = false;
        let mut crid_lists_sfa = false;
        let mut crid_lists_alp = false;
        let mut first_video_frame_rate = 0u32;

        while pos < file_len && pos < HEADER_SCAN_LIMIT {
            if file_len - pos < USM_CHUNK_HEADER_SIZE as u64 {
                break;
            }
            let mut hdr_buf = [0u8; USM_CHUNK_HEADER_SIZE];
            reader.read_exact(&mut hdr_buf)?;
            let hdr = RawChunkHeader::parse(&hdr_buf);
            let Ok((payload_start, payload_len, next_pos)) = hdr.bounds(pos, file_len) else {
                break;
            };

            let ptype = hdr.payload_type();
            if hdr.magic == *b"@ALP" {
                info.has_alpha = true;
            }

            if ptype == 0 {
                if hdr.magic == *b"@SFV" && first_video_frame_rate == 0 && hdr.frame_rate != 0 {
                    first_video_frame_rate = hdr.frame_rate;
                }
                if saw_sfv && (saw_sfa || !crid_lists_sfa) && (saw_alp || !crid_lists_alp) {
                    break;
                }
                reader.seek(SeekFrom::Start(next_pos))?;
                pos = next_pos;
                continue;
            }

            if ptype == 1 && payload_len <= MAX_HEADER_PAYLOAD_LEN {
                let header_end_offset = pos + USM_CHUNK_HEADER_SIZE as u64;
                if payload_start > header_end_offset {
                    reader.seek(SeekFrom::Start(payload_start))?;
                }
                let mut payload = vec![0u8; payload_len];
                reader.read_exact(&mut payload)?;

                if let Ok(rows) = parse_utf_table(&payload) {
                    match &hdr.magic {
                        b"CRID" => {
                            for row in &rows {
                                if let Some(name) = utf_get_str(row, "filename") {
                                    if !name.is_empty()
                                        && !info.filenames.iter().any(|existing| existing == name)
                                    {
                                        info.filenames.push(name.to_owned());
                                    }
                                }
                                if let Some(stmid) = utf_get_u64(row, "stmid") {
                                    if (stmid as u32).to_be_bytes() == *b"@SFA" {
                                        crid_lists_sfa = true;
                                    } else if (stmid as u32).to_be_bytes() == *b"@ALP" {
                                        crid_lists_alp = true;
                                        info.has_alpha = true;
                                    }
                                }
                            }
                        }
                        b"@SFV" => {
                            if let Some(row) = rows.first() {
                                saw_sfv = true;
                                apply_sfv_metadata(&mut info, row);
                            }
                        }
                        b"@SFA" => {
                            if let Some(row) = rows.first() {
                                saw_sfa = true;
                                apply_sfa_metadata(&mut info, row);
                            }
                        }
                        b"@ALP" => {
                            info.has_alpha = true;
                            saw_alp = true;
                            if let Some(row) = rows.first() {
                                apply_alp_metadata(&mut info, row, hdr.channel_number);
                            }
                        }
                        _ => {}
                    }
                } else if hdr.magic == *b"@ALP" {
                    info.has_alpha = true;
                    saw_alp = true;
                }
            }

            reader.seek(SeekFrom::Start(next_pos))?;
            pos = next_pos;
        }

        if info.fps_num == 0 && first_video_frame_rate != 0 {
            info.fps_num = first_video_frame_rate;
            info.fps_den = 100;
        }
        info.duration_secs = compute_duration(&info);

        reader.seek(SeekFrom::Start(0))?;
        Ok(Self {
            reader,
            file_len,
            pos: 0,
            info,
        })
    }

    /// Returns parsed container and stream metadata.
    pub fn info(&self) -> &UsmInfo {
        &self.info
    }

    /// Resets the read cursor back to the start of the `.usm` file.
    pub fn reset(&mut self) -> Result<()> {
        self.reader.seek(SeekFrom::Start(0))?;
        self.pos = 0;
        Ok(())
    }

    fn read_next_header(&mut self) -> Result<Option<ChunkEntry>> {
        if self.pos >= self.file_len || self.file_len - self.pos < USM_CHUNK_HEADER_SIZE as u64 {
            self.pos = self.file_len;
            return Ok(None);
        }
        let chunk_start = self.pos;
        let mut hdr_buf = [0u8; USM_CHUNK_HEADER_SIZE];
        self.reader.read_exact(&mut hdr_buf)?;
        let hdr = RawChunkHeader::parse(&hdr_buf);
        let (payload_start, payload_len, next_pos) = hdr.bounds(chunk_start, self.file_len)?;
        Ok(Some(ChunkEntry {
            chunk_start,
            hdr,
            payload_start,
            payload_len,
            next_pos,
        }))
    }

    /// Streams the next chunk from the current cursor position.
    ///
    /// Returns `Ok(None)` at EOF.
    pub fn read_next_chunk(&mut self) -> Result<Option<UsmChunk>> {
        let Some(entry) = self.read_next_header()? else {
            return Ok(None);
        };

        let header_end = entry.chunk_start + USM_CHUNK_HEADER_SIZE as u64;
        let payload = if entry.payload_len == 0 {
            Vec::new()
        } else {
            if entry.payload_start != header_end {
                self.reader.seek(SeekFrom::Start(entry.payload_start))?;
            }
            let mut buf = vec![0u8; entry.payload_len];
            self.reader.read_exact(&mut buf)?;
            buf
        };

        let cur_pos = entry.payload_start.saturating_add(entry.payload_len as u64);
        if cur_pos != entry.next_pos {
            self.reader.seek(SeekFrom::Start(entry.next_pos))?;
        }
        self.pos = entry.next_pos;

        Ok(Some(UsmChunk {
            kind: UsmChunkKind::from_magic(entry.hdr.magic),
            magic: entry.hdr.magic,
            channel: entry.hdr.channel_number,
            data_type: entry.hdr.data_type,
            frame_time: entry.hdr.frame_time,
            frame_rate: entry.hdr.frame_rate,
            payload,
        }))
    }

    /// Extracts concatenated elementary stream bytes for the first video (`@SFV`) channel,
    /// skipping non-video chunks via `Seek`. Resets the cursor to `0` before scanning.
    pub fn extract_video_stream(&mut self) -> Result<Vec<u8>> {
        self.extract_single_stream(b"@SFV")
    }

    /// Extracts concatenated elementary stream bytes for the first audio (`@SFA`) channel,
    /// skipping video and alpha payloads via `Seek`. Resets the cursor to `0` before scanning.
    pub fn extract_audio_stream(&mut self) -> Result<Vec<u8>> {
        self.extract_single_stream(b"@SFA")
    }

    /// Extracts concatenated elementary stream bytes for the first alpha (`@ALP`) channel,
    /// returning `Ok(None)` when the container has no `@ALP` elementary stream payload.
    /// Resets the cursor to `0` before scanning.
    pub fn extract_alpha_stream(&mut self) -> Result<Option<Vec<u8>>> {
        let bytes = self.extract_single_stream(b"@ALP")?;
        if bytes.is_empty() {
            Ok(None)
        } else {
            Ok(Some(bytes))
        }
    }

    /// Extracts `(video_bytes, audio_bytes)` in a single streaming pass over the container.
    ///
    /// Resets the cursor to `0` before scanning and keeps only the first seen channel for each
    /// stream kind so multi-track containers are not interleaved.
    pub fn extract_elementary_streams(&mut self) -> Result<(Vec<u8>, Vec<u8>)> {
        let (video, audio, _alpha) = self.extract_elementary_streams_with_alpha()?;
        Ok((video, audio))
    }

    /// Extracts `(video_bytes, audio_bytes, alpha_bytes)` in a single streaming pass over the
    /// container.
    ///
    /// Resets the cursor to `0` before scanning and keeps only the first seen channel for each
    /// stream kind so multi-track containers are not interleaved. `alpha_bytes` is `None` when
    /// no `@ALP` payload chunks are present.
    pub fn extract_elementary_streams_with_alpha(&mut self) -> Result<UsmStreamsWithAlpha> {
        self.reset()?;
        let mut video = Vec::new();
        let mut audio = Vec::new();
        let mut alpha = Vec::new();
        let mut video_ch: Option<u8> = None;
        let mut audio_ch: Option<u8> = None;
        let mut alpha_ch: Option<u8> = None;

        while let Some(entry) = self.read_next_header()? {
            if entry.hdr.payload_type() == 0 && entry.payload_len > 0 {
                let target = if entry.hdr.magic == *b"@SFV"
                    && *video_ch.get_or_insert(entry.hdr.channel_number) == entry.hdr.channel_number
                {
                    Some(&mut video)
                } else if entry.hdr.magic == *b"@SFA"
                    && *audio_ch.get_or_insert(entry.hdr.channel_number) == entry.hdr.channel_number
                {
                    Some(&mut audio)
                } else if entry.hdr.magic == *b"@ALP"
                    && *alpha_ch.get_or_insert(entry.hdr.channel_number) == entry.hdr.channel_number
                {
                    Some(&mut alpha)
                } else {
                    None
                };

                if let Some(out) = target {
                    self.append_payload(
                        entry.chunk_start,
                        entry.payload_start,
                        entry.payload_len,
                        out,
                    )?;
                }
            }

            self.reader.seek(SeekFrom::Start(entry.next_pos))?;
            self.pos = entry.next_pos;
        }

        let alpha_opt = if alpha.is_empty() { None } else { Some(alpha) };
        Ok((video, audio, alpha_opt))
    }

    fn extract_single_stream(&mut self, magic: &[u8; 4]) -> Result<Vec<u8>> {
        self.reset()?;
        let mut out = Vec::new();
        let mut selected_ch: Option<u8> = None;

        while let Some(entry) = self.read_next_header()? {
            if entry.hdr.magic == *magic
                && entry.hdr.payload_type() == 0
                && entry.payload_len > 0
                && *selected_ch.get_or_insert(entry.hdr.channel_number) == entry.hdr.channel_number
            {
                self.append_payload(
                    entry.chunk_start,
                    entry.payload_start,
                    entry.payload_len,
                    &mut out,
                )?;
            }

            self.reader.seek(SeekFrom::Start(entry.next_pos))?;
            self.pos = entry.next_pos;
        }

        Ok(out)
    }

    fn append_payload(
        &mut self,
        chunk_start: u64,
        payload_start: u64,
        payload_len: usize,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let header_end = chunk_start + USM_CHUNK_HEADER_SIZE as u64;
        if payload_start != header_end {
            self.reader.seek(SeekFrom::Start(payload_start))?;
        }
        let prev_len = out.len();
        out.resize(prev_len + payload_len, 0);
        self.reader.read_exact(&mut out[prev_len..])?;
        Ok(())
    }
}

fn apply_sfv_metadata(info: &mut UsmInfo, row: &UtfRow) {
    if let Some(w) = utf_get_u64(row, "width")
        .filter(|&v| v > 0)
        .or_else(|| utf_get_u64(row, "mat_width").filter(|&v| v > 0))
    {
        info.width = w as u32;
    }
    if let Some(h) = utf_get_u64(row, "height")
        .filter(|&v| v > 0)
        .or_else(|| utf_get_u64(row, "mat_height").filter(|&v| v > 0))
    {
        info.height = h as u32;
    }
    if let Some(frames) = utf_get_u64(row, "total_frames") {
        info.total_frames = frames as u32;
    }
    if let Some(n) = utf_get_u64(row, "framerate_n") {
        info.fps_num = n as u32;
    }
    if let Some(d) = utf_get_u64(row, "framerate_d") {
        info.fps_den = d as u32;
    }
    if let Some(codec) = utf_get_u64(row, "mpeg_codec") {
        info.video_codec = Some(UsmVideoCodec::from_code(codec as u8));
    }
    if let Some(alpha_type) = utf_get_u64(row, "alpha_type") {
        if alpha_type != 0 {
            info.has_alpha = true;
        }
    }
}

fn apply_sfa_metadata(info: &mut UsmInfo, row: &UtfRow) {
    if let Some(codec) = utf_get_u64(row, "audio_codec") {
        info.audio_codec = Some(UsmAudioCodec::from_code(codec as u8));
    }
    if let Some(sr) = utf_get_u64(row, "sampling_rate") {
        info.audio_sample_rate = sr as u32;
    }
    if let Some(ch) = utf_get_u64(row, "num_channels") {
        info.audio_channels = ch as u8;
    }
    if let Some(samples) = utf_get_u64(row, "total_samples") {
        info.audio_total_samples = samples as u32;
    }
}

fn apply_alp_metadata(info: &mut UsmInfo, row: &UtfRow, channel: u8) {
    let mut alpha = UsmAlphaInfo {
        channel,
        ..UsmAlphaInfo::default()
    };
    if let Some(w) = utf_get_u64(row, "width")
        .filter(|&v| v > 0)
        .or_else(|| utf_get_u64(row, "mat_width").filter(|&v| v > 0))
    {
        alpha.width = w as u32;
    }
    if let Some(h) = utf_get_u64(row, "height")
        .filter(|&v| v > 0)
        .or_else(|| utf_get_u64(row, "mat_height").filter(|&v| v > 0))
    {
        alpha.height = h as u32;
    }
    if let Some(frames) = utf_get_u64(row, "total_frames") {
        alpha.total_frames = frames as u32;
    }
    if let Some(n) = utf_get_u64(row, "framerate_n") {
        alpha.fps_num = n as u32;
    }
    if let Some(d) = utf_get_u64(row, "framerate_d") {
        alpha.fps_den = d as u32;
    }
    if let Some(codec) = utf_get_u64(row, "mpeg_codec") {
        alpha.codec = Some(UsmVideoCodec::from_code(codec as u8));
    }
    if let Some(alpha_type) = utf_get_u64(row, "alpha_type") {
        alpha.alpha_type = alpha_type as u8;
    }
    if let Some(color_space) = utf_get_u64(row, "color_space") {
        alpha.color_space = color_space as u8;
    }
    info.has_alpha = true;
    info.alpha_info = Some(alpha);
}

#[inline]
fn scale_alpha_sample(y: u8, full_range: bool) -> u8 {
    if full_range {
        y
    } else {
        ((u32::from(y.saturating_sub(16)) * 255) / 219).min(255) as u8
    }
}

/// Applies a decoded 8-bit grayscale luma plane (`@ALP` `Y` channel) into the alpha channel
/// of an RGBA8 frame buffer.
///
/// When `full_range` is `true`, luma samples map directly `[0..=255]`.
/// When `false`, studio/broadcast range `[16..=235]` is expanded to `[0..=255]`.
pub fn apply_luma_alpha_to_rgba(rgba: &mut [u8], y_alpha: &[u8], full_range: bool) {
    let pixels = (rgba.len() / 4).min(y_alpha.len());
    for i in 0..pixels {
        rgba[i * 4 + 3] = scale_alpha_sample(y_alpha[i], full_range);
    }
}

/// Applies a decoded RGBA8 `@ALP` matte frame onto a destination RGBA8 video frame by converting
/// each alpha-frame pixel's RGB channels to Rec.601 luma and writing the result into `dst_rgba`
/// alpha.
///
/// For grayscale `@ALP` frames (`R == G == B == Y`), Rec.601 luma matches the raw channel value
/// identically.
pub fn apply_rgba_alpha_plane(dst_rgba: &mut [u8], alpha_rgba: &[u8], full_range: bool) {
    let pixels = (dst_rgba.len() / 4).min(alpha_rgba.len() / 4);
    for i in 0..pixels {
        let base = i * 4;
        let r = u32::from(alpha_rgba[base]);
        let g = u32::from(alpha_rgba[base + 1]);
        let b = u32::from(alpha_rgba[base + 2]);
        let y = ((77 * r + 150 * g + 29 * b + 128) >> 8).min(255) as u8;
        dst_rgba[base + 3] = scale_alpha_sample(y, full_range);
    }
}

fn compute_duration(info: &UsmInfo) -> f64 {
    if info.total_frames > 0 && info.fps_num > 0 && info.fps_den > 0 {
        f64::from(info.total_frames) * f64::from(info.fps_den) / f64::from(info.fps_num)
    } else if info.audio_total_samples > 0 && info.audio_sample_rate > 0 {
        f64::from(info.audio_total_samples) / f64::from(info.audio_sample_rate)
    } else {
        0.0
    }
}

// === Minimal Clean-Room CRI `@UTF` Big-Endian Table Parser ===

#[derive(Debug, Clone)]
enum UtfValue {
    U8(u8),
    I8(i8),
    U16(u16),
    I16(i16),
    U32(u32),
    I32(i32),
    U64(u64),
    I64(i64),
    Str(String),
    Null,
}

type UtfRow = BTreeMap<String, UtfValue>;

fn utf_get_u64(row: &UtfRow, key: &str) -> Option<u64> {
    match row.get(key)? {
        UtfValue::U8(v) => Some(u64::from(*v)),
        UtfValue::U16(v) => Some(u64::from(*v)),
        UtfValue::U32(v) => Some(u64::from(*v)),
        UtfValue::U64(v) => Some(*v),
        UtfValue::I8(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I16(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I32(v) if *v >= 0 => Some(*v as u64),
        UtfValue::I64(v) if *v >= 0 => Some(*v as u64),
        _ => None,
    }
}

fn utf_get_str<'a>(row: &'a UtfRow, key: &str) -> Option<&'a str> {
    match row.get(key)? {
        UtfValue::Str(s) => Some(s.as_str()),
        _ => None,
    }
}

fn parse_utf_table(raw: &[u8]) -> Result<Vec<UtfRow>> {
    if raw.len() < 8 || &raw[0..4] != b"@UTF" {
        return Err(VideoError::InvalidUsm("missing @UTF magic".into()));
    }
    let table_size = u32::from_be_bytes(raw[4..8].try_into().unwrap()) as usize;
    let end = 8usize
        .checked_add(table_size)
        .ok_or_else(|| VideoError::InvalidUsm("@UTF table_size overflow".into()))?;
    if end > raw.len() || table_size < 24 {
        return Err(VideoError::InvalidUsm(
            "@UTF table_size out of bounds".into(),
        ));
    }

    let t = &raw[8..end];
    let raw_rows_off = u32::from_be_bytes(t[0..4].try_into().unwrap()) as usize;
    // Handle both v0 (`rows_off: u32`) and v1 (`encoding: u16` + `rows_off: u16`).
    let rows_off = if raw_rows_off <= t.len() {
        raw_rows_off
    } else if u16::from_be_bytes(t[0..2].try_into().unwrap()) <= 1 {
        u16::from_be_bytes(t[2..4].try_into().unwrap()) as usize
    } else {
        return Err(VideoError::InvalidUsm("@UTF rows_off out of bounds".into()));
    };

    let strings_off = u32::from_be_bytes(t[4..8].try_into().unwrap()) as usize;
    let data_off = u32::from_be_bytes(t[8..12].try_into().unwrap()) as usize;
    let num_cols = u16::from_be_bytes(t[16..18].try_into().unwrap()) as usize;
    let row_len = u16::from_be_bytes(t[18..20].try_into().unwrap()) as usize;
    let num_rows = u32::from_be_bytes(t[20..24].try_into().unwrap()) as usize;

    let read_str = |off: usize| -> Result<String> {
        let start = strings_off
            .checked_add(off)
            .ok_or_else(|| VideoError::InvalidUsm("@UTF string offset overflow".into()))?;
        if start >= t.len() {
            return Err(VideoError::InvalidUsm(
                "@UTF string offset out of bounds".into(),
            ));
        }
        let nul = t[start..]
            .iter()
            .position(|&b| b == 0)
            .map(|p| start + p)
            .unwrap_or(t.len());
        Ok(String::from_utf8_lossy(&t[start..nul]).into_owned())
    };

    let read_val = |pos: &mut usize, ctype: u8| -> Result<UtfValue> {
        let p = *pos;
        let ensure = |n: usize| -> Result<()> {
            if p.checked_add(n).is_none_or(|v| v > t.len()) {
                Err(VideoError::InvalidUsm("@UTF field out of bounds".into()))
            } else {
                Ok(())
            }
        };
        let val = match ctype {
            0 => {
                ensure(1)?;
                *pos += 1;
                UtfValue::U8(t[p])
            }
            1 => {
                ensure(1)?;
                *pos += 1;
                UtfValue::I8(t[p] as i8)
            }
            2 => {
                ensure(2)?;
                *pos += 2;
                UtfValue::U16(u16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
            }
            3 => {
                ensure(2)?;
                *pos += 2;
                UtfValue::I16(i16::from_be_bytes(t[p..p + 2].try_into().unwrap()))
            }
            4 => {
                ensure(4)?;
                *pos += 4;
                UtfValue::U32(u32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
            }
            5 => {
                ensure(4)?;
                *pos += 4;
                UtfValue::I32(i32::from_be_bytes(t[p..p + 4].try_into().unwrap()))
            }
            6 => {
                ensure(8)?;
                *pos += 8;
                UtfValue::U64(u64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
            }
            7 => {
                ensure(8)?;
                *pos += 8;
                UtfValue::I64(i64::from_be_bytes(t[p..p + 8].try_into().unwrap()))
            }
            8 => {
                ensure(4)?;
                *pos += 4;
                UtfValue::Null
            }
            10 => {
                ensure(4)?;
                *pos += 4;
                let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                UtfValue::Str(read_str(off)?)
            }
            11 => {
                ensure(8)?;
                *pos += 8;
                let off = u32::from_be_bytes(t[p..p + 4].try_into().unwrap()) as usize;
                let sz = u32::from_be_bytes(t[p + 4..p + 8].try_into().unwrap()) as usize;
                let ds = data_off
                    .checked_add(off)
                    .ok_or_else(|| VideoError::InvalidUsm("@UTF data offset overflow".into()))?;
                let de = ds
                    .checked_add(sz)
                    .ok_or_else(|| VideoError::InvalidUsm("@UTF data size overflow".into()))?;
                if de > t.len() {
                    return Err(VideoError::InvalidUsm(
                        "@UTF data blob out of bounds".into(),
                    ));
                }
                UtfValue::Null
            }
            other => {
                return Err(VideoError::InvalidUsm(format!(
                    "unknown @UTF column type 0x{other:02x}"
                )));
            }
        };
        Ok(val)
    };

    let mut cols = Vec::with_capacity(num_cols);
    let mut pos = 24usize;
    for _ in 0..num_cols {
        if pos.checked_add(5).is_none_or(|v| v > t.len()) {
            return Err(VideoError::InvalidUsm(
                "@UTF column header out of bounds".into(),
            ));
        }
        let flags = t[pos];
        pos += 1;
        let name_off = u32::from_be_bytes(t[pos..pos + 4].try_into().unwrap()) as usize;
        pos += 4;
        let name = read_str(name_off)?;
        let storage = flags & 0xF0;
        let ctype = flags & 0x0F;
        let const_val = if storage == 0x30 {
            Some(read_val(&mut pos, ctype)?)
        } else {
            None
        };
        cols.push((name, storage, ctype, const_val));
    }

    let mut rows = Vec::with_capacity(num_rows.min(1024));
    for r in 0..num_rows {
        let mut rp = r
            .checked_mul(row_len)
            .and_then(|off| rows_off.checked_add(off))
            .ok_or_else(|| VideoError::InvalidUsm("@UTF row offset overflow".into()))?;
        if rp > t.len() {
            return Err(VideoError::InvalidUsm(
                "@UTF row offset out of bounds".into(),
            ));
        }
        let mut row = UtfRow::new();
        for (name, storage, ctype, cval) in &cols {
            let val = match *storage {
                0x10 => UtfValue::Null,
                0x30 => cval.clone().unwrap_or(UtfValue::Null),
                0x50 => read_val(&mut rp, *ctype)?,
                _ => UtfValue::Null,
            };
            row.insert(name.clone(), val);
        }
        rows.push(row);
    }

    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn build_utf_table(table_name: &str, cols: &[(&str, u8, &[u8])], row_bytes: &[u8]) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut push_str = |s: &str| -> u32 {
            let off = strings.len() as u32;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            off
        };

        let table_name_off = push_str(table_name);
        let mut col_defs = Vec::new();
        let mut row_len = 0usize;
        for &(name, flags, const_data) in cols {
            let name_off = push_str(name);
            col_defs.push(flags);
            col_defs.extend_from_slice(&name_off.to_be_bytes());
            if (flags & 0xF0) == 0x30 {
                col_defs.extend_from_slice(const_data);
            } else if (flags & 0xF0) == 0x50 {
                row_len += match flags & 0x0F {
                    0 | 1 => 1,
                    2 | 3 => 2,
                    4 | 5 | 8 | 10 => 4,
                    6 | 7 | 11 => 8,
                    _ => 0,
                };
            }
        }

        let rows_off = 24 + col_defs.len();
        let strings_off = rows_off + row_bytes.len();
        let data_off = strings_off + strings.len();

        let mut body = Vec::new();
        body.extend_from_slice(&(rows_off as u32).to_be_bytes());
        body.extend_from_slice(&(strings_off as u32).to_be_bytes());
        body.extend_from_slice(&(data_off as u32).to_be_bytes());
        body.extend_from_slice(&table_name_off.to_be_bytes());
        body.extend_from_slice(&(cols.len() as u16).to_be_bytes());
        body.extend_from_slice(&(row_len as u16).to_be_bytes());
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&col_defs);
        body.extend_from_slice(row_bytes);
        body.extend_from_slice(&strings);

        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"@UTF");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn build_utf_table_with_strings(
        table_name: &str,
        cols: &[(&str, u8, &[u8])],
        row_str_val: Option<(&str, &str)>,
        mut extra_row_bytes: Vec<u8>,
    ) -> Vec<u8> {
        let mut strings = Vec::new();
        let mut push_str = |s: &str| -> u32 {
            let off = strings.len() as u32;
            strings.extend_from_slice(s.as_bytes());
            strings.push(0);
            off
        };

        let table_name_off = push_str(table_name);
        let mut col_defs = Vec::new();
        let mut row_len = 0usize;
        for &(name, flags, const_data) in cols {
            let name_off = push_str(name);
            col_defs.push(flags);
            col_defs.extend_from_slice(&name_off.to_be_bytes());
            if (flags & 0xF0) == 0x30 {
                col_defs.extend_from_slice(const_data);
            } else if (flags & 0xF0) == 0x50 {
                if let Some((target_col, val)) = row_str_val {
                    if target_col == name {
                        let v_off = push_str(val);
                        let mut prefix = v_off.to_be_bytes().to_vec();
                        prefix.extend_from_slice(&extra_row_bytes);
                        extra_row_bytes = prefix;
                    }
                }
                row_len += match flags & 0x0F {
                    0 | 1 => 1,
                    2 | 3 => 2,
                    4 | 5 | 8 | 10 => 4,
                    6 | 7 | 11 => 8,
                    _ => 0,
                };
            }
        }

        let rows_off = 24 + col_defs.len();
        let strings_off = rows_off + extra_row_bytes.len();
        let data_off = strings_off + strings.len();

        let mut body = Vec::new();
        body.extend_from_slice(&(rows_off as u32).to_be_bytes());
        body.extend_from_slice(&(strings_off as u32).to_be_bytes());
        body.extend_from_slice(&(data_off as u32).to_be_bytes());
        body.extend_from_slice(&table_name_off.to_be_bytes());
        body.extend_from_slice(&(cols.len() as u16).to_be_bytes());
        body.extend_from_slice(&(row_len as u16).to_be_bytes());
        body.extend_from_slice(&1u32.to_be_bytes());
        body.extend_from_slice(&col_defs);
        body.extend_from_slice(&extra_row_bytes);
        body.extend_from_slice(&strings);

        let mut out = Vec::with_capacity(8 + body.len());
        out.extend_from_slice(b"@UTF");
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn build_usm_chunk(
        magic: &[u8; 4],
        channel: u8,
        data_type: u8,
        frame_time: u32,
        frame_rate: u32,
        payload: &[u8],
        padding: usize,
    ) -> Vec<u8> {
        let data_offset: u8 = 0x18;
        let chunk_size = (u32::from(data_offset)) + (payload.len() as u32) + (padding as u32);
        let mut out = Vec::with_capacity(8 + chunk_size as usize);
        out.extend_from_slice(magic);
        out.extend_from_slice(&chunk_size.to_be_bytes());
        out.push(0); // unk
        out.push(data_offset);
        out.extend_from_slice(&(padding as u16).to_be_bytes());
        out.push(channel);
        out.push(0); // reserved
        out.push(0); // reserved
        out.push(data_type);
        out.extend_from_slice(&frame_time.to_be_bytes());
        out.extend_from_slice(&frame_rate.to_be_bytes());
        out.extend_from_slice(&[0u8; 8]); // reserved
        out.extend_from_slice(payload);
        out.resize(out.len() + padding, 0);
        out
    }

    fn build_synthetic_usm() -> Vec<u8> {
        let crid_utf = build_utf_table_with_strings(
            "CRIUSF_DIR_STREAM",
            &[("filename", 0x5A, &[]), ("stmid", 0x54, &[])],
            Some(("filename", "intro.usm")),
            u32::from_be_bytes(*b"@SFA").to_be_bytes().to_vec(),
        );

        let mut sfv_row = Vec::new();
        sfv_row.extend_from_slice(&1280u32.to_be_bytes());
        sfv_row.extend_from_slice(&720u32.to_be_bytes());
        sfv_row.extend_from_slice(&29970u32.to_be_bytes());
        sfv_row.extend_from_slice(&1000u32.to_be_bytes());
        sfv_row.extend_from_slice(&100u32.to_be_bytes());
        sfv_row.push(1u8); // MPEG-1
        let sfv_utf = build_utf_table(
            "VIDEO_HDRINFO",
            &[
                ("width", 0x54, &[]),
                ("height", 0x54, &[]),
                ("framerate_n", 0x54, &[]),
                ("framerate_d", 0x54, &[]),
                ("total_frames", 0x54, &[]),
                ("mpeg_codec", 0x50, &[]),
            ],
            &sfv_row,
        );

        let mut sfa_row = Vec::new();
        sfa_row.push(2u8); // CRI ADX
        sfa_row.extend_from_slice(&44100u32.to_be_bytes());
        sfa_row.push(2u8); // stereo
        sfa_row.extend_from_slice(&147000u32.to_be_bytes());
        let sfa_utf = build_utf_table(
            "AUDIO_HDRINFO",
            &[
                ("audio_codec", 0x50, &[]),
                ("sampling_rate", 0x54, &[]),
                ("num_channels", 0x50, &[]),
                ("total_samples", 0x54, &[]),
            ],
            &sfa_row,
        );

        let mut usm = Vec::new();
        usm.extend_from_slice(&build_usm_chunk(b"CRID", 0, 1, 0, 30, &crid_utf, 4));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 1, 0, 2997, &sfv_utf, 2));
        usm.extend_from_slice(&build_usm_chunk(b"@SFA", 0, 1, 0, 2997, &sfa_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(
            b"@SFV",
            0,
            2,
            0,
            2997,
            b"#HEADER END     ",
            0,
        ));
        usm.extend_from_slice(&build_usm_chunk(
            b"@SFV",
            0,
            0,
            0,
            2997,
            &[0x00, 0x00, 0x01, 0xB3, 0x11, 0x22],
            6,
        ));
        usm.extend_from_slice(&build_usm_chunk(
            b"@SFA",
            0,
            0,
            0,
            2997,
            &[0x80, 0x00, 0xAA, 0xBB],
            4,
        ));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 0, 33, 2997, &[0x33, 0x44], 2));
        usm.extend_from_slice(&build_usm_chunk(b"@SFA", 0, 0, 33, 2997, &[0xCC, 0xDD], 0));
        usm.extend_from_slice(&build_usm_chunk(
            b"@SFV",
            0,
            2,
            0,
            2997,
            b"#CONTENTS END   ",
            0,
        ));
        usm.extend_from_slice(&build_usm_chunk(
            b"@SFA",
            0,
            2,
            0,
            2997,
            b"#CONTENTS END   ",
            0,
        ));
        usm
    }

    #[test]
    fn parses_synthetic_usm_headers_chunks_and_streams() {
        let usm = build_synthetic_usm();
        assert!(is_usm(&usm));
        assert!(!is_usm(b"PSMF0015"));

        let mut demux = UsmDemuxer::open(Cursor::new(usm)).unwrap();
        let info = demux.info();
        assert_eq!(info.width, 1280);
        assert_eq!(info.height, 720);
        assert_eq!(info.fps_num, 29970);
        assert_eq!(info.fps_den, 1000);
        assert_eq!(info.total_frames, 100);
        assert_eq!(info.video_codec, Some(UsmVideoCodec::Mpeg1));
        assert_eq!(info.audio_codec, Some(UsmAudioCodec::Adx));
        assert_eq!(info.audio_sample_rate, 44100);
        assert_eq!(info.audio_channels, 2);
        assert_eq!(info.audio_total_samples, 147000);
        assert!(!info.has_alpha);
        assert_eq!(info.filenames, vec!["intro.usm"]);
        assert!((info.duration_secs - (100.0 * 1000.0 / 29970.0)).abs() < 1e-6);

        let mut chunks = Vec::new();
        while let Some(c) = demux.read_next_chunk().unwrap() {
            chunks.push(c);
        }
        assert_eq!(chunks.len(), 10);
        assert_eq!(chunks[0].kind, UsmChunkKind::Other);
        assert_eq!(&chunks[0].magic, b"CRID");
        assert_eq!(chunks[4].kind, UsmChunkKind::Video);
        assert!(chunks[4].is_stream_payload());
        assert_eq!(chunks[4].payload, vec![0x00, 0x00, 0x01, 0xB3, 0x11, 0x22]);
        assert_eq!(chunks[5].kind, UsmChunkKind::Audio);
        assert!(chunks[5].is_stream_payload());
        assert_eq!(chunks[5].payload, vec![0x80, 0x00, 0xAA, 0xBB]);
        assert_eq!(chunks[8].data_type & 0x03, 2);
        assert_eq!(chunks[8].payload, b"#CONTENTS END   ");

        let video = demux.extract_video_stream().unwrap();
        assert_eq!(video, vec![0x00, 0x00, 0x01, 0xB3, 0x11, 0x22, 0x33, 0x44]);

        let audio = demux.extract_audio_stream().unwrap();
        assert_eq!(audio, vec![0x80, 0x00, 0xAA, 0xBB, 0xCC, 0xDD]);

        let (v2, a2) = demux.extract_elementary_streams().unwrap();
        assert_eq!(v2, video);
        assert_eq!(a2, audio);

        demux.reset().unwrap();
        let first = demux.read_next_chunk().unwrap().unwrap();
        assert_eq!(&first.magic, b"CRID");
    }

    #[test]
    fn detects_alpha_and_h264_hca_and_handles_v1_utf() {
        let mut usm = Vec::new();
        let mut sfv_utf = build_utf_table(
            "VIDEO_HDRINFO",
            &[
                ("width", 0x34, &1920u32.to_be_bytes()),
                ("height", 0x34, &1080u32.to_be_bytes()),
                ("mpeg_codec", 0x30, &[5u8]),
            ],
            &[],
        );
        // Flip UTF encoding field to 1 (UTF-8 v1 encoding) to exercise fallback rows_off parsing
        sfv_utf[8] = 0x00;
        sfv_utf[9] = 0x01;

        let sfa_utf = build_utf_table(
            "AUDIO_HDRINFO",
            &[
                ("audio_codec", 0x30, &[4u8]),
                ("sampling_rate", 0x34, &48000u32.to_be_bytes()),
                ("num_channels", 0x30, &[2u8]),
            ],
            &[],
        );
        let alp_utf = build_utf_table("ALPHA_HDRINFO", &[], &[]);

        usm.extend_from_slice(&build_usm_chunk(b"CRID", 0, 1, 0, 30, &[], 0));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 1, 0, 6000, &sfv_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(b"@SFA", 0, 1, 0, 6000, &sfa_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(b"@ALP", 0, 1, 0, 6000, &alp_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 0, 0, 6000, &[1, 2, 3], 0));

        let demux = UsmDemuxer::open(Cursor::new(usm)).unwrap();
        let info = demux.info();
        assert_eq!(info.width, 1920);
        assert_eq!(info.height, 1080);
        assert_eq!(info.fps_num, 6000);
        assert_eq!(info.fps_den, 100);
        assert_eq!(info.video_codec, Some(UsmVideoCodec::H264));
        assert_eq!(info.audio_codec, Some(UsmAudioCodec::Hca));
        assert_eq!(info.audio_sample_rate, 48000);
        assert_eq!(info.audio_channels, 2);
        assert!(info.has_alpha);
    }

    #[test]
    fn extracts_alpha_stream_metadata_and_composites_rgba() {
        let crid_utf = build_utf_table_with_strings(
            "CRIUSF_DIR_STREAM",
            &[("filename", 0x5A, &[]), ("stmid", 0x54, &[])],
            Some(("filename", "ending.usm")),
            u32::from_be_bytes(*b"@ALP").to_be_bytes().to_vec(),
        );

        let mut sfv_row = Vec::new();
        sfv_row.extend_from_slice(&1280u32.to_be_bytes());
        sfv_row.extend_from_slice(&720u32.to_be_bytes());
        sfv_row.extend_from_slice(&29970u32.to_be_bytes());
        sfv_row.extend_from_slice(&1000u32.to_be_bytes());
        sfv_row.extend_from_slice(&2u32.to_be_bytes());
        sfv_row.push(1u8); // MPEG-1
        sfv_row.push(0u8); // alpha_type = 0
        let sfv_utf = build_utf_table(
            "VIDEO_HDRINFO",
            &[
                ("width", 0x54, &[]),
                ("height", 0x54, &[]),
                ("framerate_n", 0x54, &[]),
                ("framerate_d", 0x54, &[]),
                ("total_frames", 0x54, &[]),
                ("mpeg_codec", 0x50, &[]),
                ("alpha_type", 0x50, &[]),
            ],
            &sfv_row,
        );

        let mut alp_row = Vec::new();
        alp_row.extend_from_slice(&1280u32.to_be_bytes());
        alp_row.extend_from_slice(&720u32.to_be_bytes());
        alp_row.extend_from_slice(&29970u32.to_be_bytes());
        alp_row.extend_from_slice(&1000u32.to_be_bytes());
        alp_row.extend_from_slice(&2u32.to_be_bytes());
        alp_row.push(1u8); // MPEG-1
        alp_row.push(1u8); // alpha_type = 1
        alp_row.push(0u8); // color_space = 0
        let alp_utf = build_utf_table(
            "VIDEO_HDRINFO",
            &[
                ("width", 0x54, &[]),
                ("height", 0x54, &[]),
                ("framerate_n", 0x54, &[]),
                ("framerate_d", 0x54, &[]),
                ("total_frames", 0x54, &[]),
                ("mpeg_codec", 0x50, &[]),
                ("alpha_type", 0x50, &[]),
                ("color_space", 0x50, &[]),
            ],
            &alp_row,
        );

        let mut usm = Vec::new();
        usm.extend_from_slice(&build_usm_chunk(b"CRID", 0, 1, 0, 30, &crid_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 1, 0, 2997, &sfv_utf, 0));
        // Put an @SFV payload chunk BEFORE @ALP header to confirm CRID @ALP keeps scanning alive.
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 0, 0, 2997, &[0x00, 0x01], 0));
        usm.extend_from_slice(&build_usm_chunk(b"@ALP", 0, 1, 0, 2997, &alp_utf, 0));
        usm.extend_from_slice(&build_usm_chunk(b"@ALP", 0, 0, 0, 2997, &[0xAA, 0xBB], 2));
        usm.extend_from_slice(&build_usm_chunk(b"@SFA", 0, 0, 0, 2997, &[0x80, 0x00], 0));
        usm.extend_from_slice(&build_usm_chunk(b"@SFV", 0, 0, 100, 2997, &[0x02, 0x03], 0));
        usm.extend_from_slice(&build_usm_chunk(b"@ALP", 0, 0, 100, 2997, &[0xCC, 0xDD], 0));
        // Second @ALP channel should be ignored.
        usm.extend_from_slice(&build_usm_chunk(b"@ALP", 1, 0, 100, 2997, &[0xEE, 0xFF], 0));

        let mut demux = UsmDemuxer::open(Cursor::new(usm)).unwrap();
        let info = demux.info();
        assert!(info.has_alpha);
        let alpha_info = info.alpha_info.as_ref().expect("alpha_info parsed");
        assert_eq!(alpha_info.width, 1280);
        assert_eq!(alpha_info.height, 720);
        assert_eq!(alpha_info.fps_num, 29970);
        assert_eq!(alpha_info.fps_den, 1000);
        assert!((alpha_info.fps() - 29.97).abs() < 1e-4);
        assert_eq!(alpha_info.total_frames, 2);
        assert_eq!(alpha_info.codec, Some(UsmVideoCodec::Mpeg1));
        assert_eq!(alpha_info.alpha_type, 1);
        assert_eq!(alpha_info.color_space, 0);
        assert_eq!(alpha_info.channel, 0);

        let alpha = demux.extract_alpha_stream().unwrap().expect("alpha bytes");
        assert_eq!(alpha, vec![0xAA, 0xBB, 0xCC, 0xDD]);

        let (v, a, alp) = demux.extract_elementary_streams_with_alpha().unwrap();
        assert_eq!(v, vec![0x00, 0x01, 0x02, 0x03]);
        assert_eq!(a, vec![0x80, 0x00]);
        assert_eq!(alp.as_deref(), Some([0xAA, 0xBB, 0xCC, 0xDD].as_slice()));

        // Existing USM without @ALP yields None.
        let mut no_alpha = UsmDemuxer::open(Cursor::new(build_synthetic_usm())).unwrap();
        assert!(no_alpha.info().alpha_info.is_none());
        assert!(no_alpha.extract_alpha_stream().unwrap().is_none());
        let (_, _, none_alp) = no_alpha.extract_elementary_streams_with_alpha().unwrap();
        assert!(none_alp.is_none());

        // Full-range and studio-range luma compositing.
        let mut rgba = vec![10, 20, 30, 255, 40, 50, 60, 255, 70, 80, 90, 255];
        apply_luma_alpha_to_rgba(&mut rgba, &[0, 128, 255], true);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 128);
        assert_eq!(rgba[11], 255);

        apply_luma_alpha_to_rgba(&mut rgba, &[16, 126, 235], false);
        assert_eq!(rgba[3], 0);
        assert!((rgba[7] as i32 - 128).abs() <= 1);
        assert_eq!(rgba[11], 255);

        let matte = [0, 0, 0, 255, 128, 128, 128, 255, 255, 255, 255, 255];
        apply_rgba_alpha_plane(&mut rgba, &matte, true);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 128);
        assert_eq!(rgba[11], 255);

        let matte_studio = [16, 16, 16, 255, 235, 235, 235, 255];
        apply_rgba_alpha_plane(&mut rgba, &matte_studio, false);
        assert_eq!(rgba[3], 0);
        assert_eq!(rgba[7], 255);
    }

    #[test]
    fn rejects_invalid_or_truncated_usm() {
        assert!(UsmDemuxer::open(Cursor::new(b"short")).is_err());
        assert!(UsmDemuxer::open(Cursor::new(vec![0u8; 64])).is_err());
    }
}
