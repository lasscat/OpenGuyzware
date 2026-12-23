use std::io::{BufReader, Read, Seek, SeekFrom};

use serde::{Deserialize, Serialize};

use crate::error::{Result, VideoError};

pub const PSMF_MAGIC: &[u8; 4] = b"PSMF";
/// Standard MPEG-2 Program Stream clock frequency (90 kHz).
pub const PTS_CLOCK_HZ: u64 = 90_000;

/// Elementary stream descriptor parsed from the PSMF header table (`0x82..`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PsmfStreamDescriptor {
    pub stream_id: u8,
    pub private_stream_id: u8,
    pub width: Option<u16>,
    pub height: Option<u16>,
    pub audio_channels: Option<u8>,
    pub audio_sample_rate: Option<u32>,
}

/// Parsed 2048-byte Sony PSP `PSMF` (`.pmf`) container header.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PsmfHeader {
    /// ASCII version string (e.g. `"0014"`, `"0015"`).
    pub version: String,
    /// Byte offset where the MPEG-2 Program Stream begins (typically `0x0800`).
    pub stream_offset: u32,
    /// Byte length of the MPEG-2 Program Stream payload.
    pub stream_size: u32,
    /// Presentation start timestamp in 90 kHz ticks (typically `90000` = 1.0 s).
    pub start_pts: u32,
    /// Presentation end timestamp in 90 kHz ticks.
    pub end_pts: u32,
    /// Declared video width in pixels (typically `480`).
    pub video_width: u16,
    /// Declared video height in pixels (typically `272`).
    pub video_height: u16,
    /// Declared audio channel count (typically `2`).
    pub audio_channels: u8,
    /// Declared audio sample rate in Hz (typically `44100`).
    pub audio_sample_rate: u32,
    /// Stream descriptor entries declared in the PSMF header.
    pub streams: Vec<PsmfStreamDescriptor>,
}

impl PsmfHeader {
    pub fn duration_seconds(&self) -> f64 {
        if self.end_pts >= self.start_pts {
            f64::from(self.end_pts - self.start_pts) / (PTS_CLOCK_HZ as f64)
        } else {
            0.0
        }
    }

    /// Parses a PSMF header from the leading bytes of a `.pmf` file (at least `0xA2` bytes,
    /// typically 2048 bytes).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(VideoError::InvalidPsmf(
                "header shorter than 16 bytes".into(),
            ));
        }
        if &data[0..4] != PSMF_MAGIC {
            return Err(VideoError::InvalidPsmf(format!(
                "expected PSMF magic, got {:02X?}",
                &data[0..4]
            )));
        }

        let version = String::from_utf8_lossy(&data[4..8]).into_owned();
        let stream_offset = u32::from_be_bytes(data[8..12].try_into().unwrap());
        let stream_size = u32::from_be_bytes(data[12..16].try_into().unwrap());

        if stream_offset < 16 {
            return Err(VideoError::InvalidPsmf(format!(
                "invalid stream_offset 0x{stream_offset:x}"
            )));
        }

        let mut start_pts = 0u32;
        let mut end_pts = 0u32;
        let mut video_width = 0u16;
        let mut video_height = 0u16;
        let mut audio_channels = 0u8;
        let mut audio_sample_rate = 0u32;
        let mut streams = Vec::new();

        // Standard Sony PSMF v0014/v0015 stream descriptor block starts at 0x50
        if data.len() >= 0x82 {
            start_pts = u32::from_be_bytes(data[0x56..0x5A].try_into().unwrap());
            end_pts = u32::from_be_bytes(data[0x5C..0x60].try_into().unwrap());

            let stream_count = usize::from(u16::from_be_bytes([data[0x80], data[0x81]]));
            let max_entries = ((data.len().saturating_sub(0x82)) / 16).min(16);
            let count = stream_count.min(max_entries);

            for i in 0..count {
                let base = 0x82 + i * 16;
                let stream_id = data[base];
                let private_stream_id = data[base + 1];

                if (0xE0..=0xEF).contains(&stream_id) {
                    let w = u16::from(data[base + 12]) * 16;
                    let h = u16::from(data[base + 13]) * 16;
                    if video_width == 0 && w > 0 {
                        video_width = w;
                        video_height = h;
                    }
                    streams.push(PsmfStreamDescriptor {
                        stream_id,
                        private_stream_id,
                        width: Some(w),
                        height: Some(h),
                        audio_channels: None,
                        audio_sample_rate: None,
                    });
                } else if stream_id == 0xBD {
                    let ch = data[base + 14];
                    let sr = match data[base + 15] {
                        1 => 48_000,
                        2 => 44_100,
                        _ => 44_100,
                    };
                    if audio_channels == 0 && ch > 0 {
                        audio_channels = ch;
                        audio_sample_rate = sr;
                    }
                    streams.push(PsmfStreamDescriptor {
                        stream_id,
                        private_stream_id,
                        width: None,
                        height: None,
                        audio_channels: Some(ch),
                        audio_sample_rate: Some(sr),
                    });
                } else {
                    streams.push(PsmfStreamDescriptor {
                        stream_id,
                        private_stream_id,
                        width: None,
                        height: None,
                        audio_channels: None,
                        audio_sample_rate: None,
                    });
                }
            }
        }

        Ok(Self {
            version,
            stream_offset,
            stream_size,
            start_pts,
            end_pts,
            video_width,
            video_height,
            audio_channels,
            audio_sample_rate,
            streams,
        })
    }
}

/// Elementary stream type extracted by `PsmfDemuxer`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum StreamKind {
    /// H.264 / AVC Annex-B video elementary stream (`0xE0..=0xEF`).
    VideoH264,
    /// Sony ATRAC3plus audio elementary stream (`0xBD` private stream 1).
    AudioAtrac3Plus,
}

/// A single demuxed elementary stream packet with optional 90 kHz PTS/DTS timestamps.
#[derive(Debug, Clone)]
pub struct DemuxPacket {
    pub stream: StreamKind,
    pub stream_id: u8,
    pub substream_id: u8,
    /// Presentation Timestamp in 90 kHz clock ticks (`Some` on access unit start packets).
    pub pts: Option<u64>,
    /// Decoding Timestamp in 90 kHz clock ticks (when present in the PES header).
    pub dts: Option<u64>,
    /// Elementary stream bytes (Annex-B H.264 bytes or ATRAC3plus payload with PSP 4-byte subheader stripped).
    pub payload: Vec<u8>,
}

/// Summary statistics gathered by scanning an entire PSMF MPEG-PS stream.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PsmfDemuxStats {
    pub video_packets: u64,
    pub audio_packets: u64,
    pub video_bytes: u64,
    pub audio_bytes: u64,
    pub h264_nal_starts: u64,
    pub atrac3plus_syncs: u64,
    pub first_video_pts: Option<u64>,
    pub last_video_pts: Option<u64>,
    pub first_audio_pts: Option<u64>,
    pub last_audio_pts: Option<u64>,
}

/// Streaming MPEG-2 Program Stream demuxer for Sony PSP `.pmf` (`PSMF`) cutscenes.
pub struct PsmfDemuxer<R: Read + Seek> {
    reader: BufReader<R>,
    header: PsmfHeader,
    stream_end: u64,
    pos: u64,
}

impl<R: Read + Seek> PsmfDemuxer<R> {
    /// Opens a `.pmf` stream from any `Read + Seek` source (including `UmdRangeReader`
    /// directly inside an `.iso` without loading the cutscene into RAM).
    pub fn open(mut raw_reader: R) -> Result<Self> {
        let file_len = raw_reader.seek(SeekFrom::End(0))?;
        raw_reader.seek(SeekFrom::Start(0))?;
        if file_len < 16 {
            return Err(VideoError::InvalidPsmf("file shorter than 16 bytes".into()));
        }

        let hdr_read_len = (file_len as usize).min(2048);
        let mut hdr_buf = vec![0u8; hdr_read_len];
        raw_reader.read_exact(&mut hdr_buf)?;
        let header = PsmfHeader::parse(&hdr_buf)?;

        let stream_start = u64::from(header.stream_offset);
        let declared_end = stream_start.saturating_add(u64::from(header.stream_size));
        if stream_start > file_len {
            return Err(VideoError::InvalidPsmf(format!(
                "stream_offset 0x{stream_start:x} exceeds file size {file_len}"
            )));
        }
        let stream_end = declared_end.min(file_len);

        raw_reader.seek(SeekFrom::Start(stream_start))?;
        Ok(Self {
            reader: BufReader::with_capacity(64 * 1024, raw_reader),
            header,
            stream_end,
            pos: stream_start,
        })
    }

    pub fn header(&self) -> &PsmfHeader {
        &self.header
    }

    /// Resets the demuxer cursor back to the beginning of the MPEG-PS stream.
    pub fn rewind(&mut self) -> Result<()> {
        let start = u64::from(self.header.stream_offset);
        self.reader.seek(SeekFrom::Start(start))?;
        self.pos = start;
        Ok(())
    }

    fn read_u8(&mut self) -> Result<Option<u8>> {
        if self.pos >= self.stream_end {
            return Ok(None);
        }
        let mut b = [0u8; 1];
        let n = self.reader.read(&mut b)?;
        if n == 0 {
            self.pos = self.stream_end;
            return Ok(None);
        }
        self.pos += 1;
        Ok(Some(b[0]))
    }

    fn read_exact_bounded(&mut self, len: usize) -> Result<Option<Vec<u8>>> {
        let rem = self.stream_end.saturating_sub(self.pos) as usize;
        if len > rem {
            return Ok(None);
        }
        let mut buf = vec![0u8; len];
        self.reader.read_exact(&mut buf)?;
        self.pos += len as u64;
        Ok(Some(buf))
    }

    fn skip_bounded(&mut self, len: u64) -> Result<bool> {
        let rem = self.stream_end.saturating_sub(self.pos);
        if len > rem {
            self.pos = self.stream_end;
            return Ok(false);
        }
        self.reader.seek_relative(len as i64)?;
        self.pos += len;
        Ok(true)
    }

    /// Scans forward to the next MPEG-2 start code (`00 00 01 XX`) and returns `Some(XX)`.
    fn next_start_code(&mut self) -> Result<Option<u8>> {
        let mut zeros = 0u32;
        while let Some(b) = self.read_u8()? {
            if b == 0 {
                zeros = zeros.saturating_add(1);
            } else if b == 1 && zeros >= 2 {
                return self.read_u8();
            } else {
                zeros = 0;
            }
        }
        Ok(None)
    }

    /// Reads the next H.264 video or ATRAC3plus audio packet from the MPEG-PS stream.
    pub fn next_packet(&mut self) -> Result<Option<DemuxPacket>> {
        while let Some(stream_id) = self.next_start_code()? {
            match stream_id {
                // MPEG-2 Program End Code
                0xB9 => {
                    self.pos = self.stream_end;
                    return Ok(None);
                }
                // MPEG-2 Pack Header: 10 bytes following start code + stuffing length in low 3 bits of byte 9
                0xBA => {
                    let Some(hdr) = self.read_exact_bounded(10)? else {
                        return Ok(None);
                    };
                    let stuffing = u64::from(hdr[9] & 0x07);
                    if !self.skip_bounded(stuffing)? {
                        return Ok(None);
                    }
                }
                // System Header / Padding / Private Stream 2 / Program Stream Map
                0xBB | 0xBC | 0xBE | 0xBF => {
                    let Some(len_b) = self.read_exact_bounded(2)? else {
                        return Ok(None);
                    };
                    let plen = u64::from(u16::from_be_bytes([len_b[0], len_b[1]]));
                    if !self.skip_bounded(plen)? {
                        return Ok(None);
                    }
                }
                // Video PES (H.264/AVC) or Private Stream 1 PES (Sony ATRAC3plus)
                0xE0..=0xEF | 0xBD => {
                    let Some(len_b) = self.read_exact_bounded(2)? else {
                        return Ok(None);
                    };
                    let plen = usize::from(u16::from_be_bytes([len_b[0], len_b[1]]));
                    if plen < 3 {
                        if !self.skip_bounded(plen as u64)? {
                            return Ok(None);
                        }
                        continue;
                    }
                    let Some(pes) = self.read_exact_bounded(plen)? else {
                        return Ok(None);
                    };

                    // Parse MPEG-2 PES optional header (`flags1`, `flags2`, `hdr_data_len`)
                    let flags2 = pes[1];
                    let hdr_data_len = usize::from(pes[2]);
                    let es_start = 3 + hdr_data_len;
                    if es_start > pes.len() {
                        return Err(VideoError::InvalidMpegPs(format!(
                            "PES header_data_len {hdr_data_len} exceeds packet length {plen}"
                        )));
                    }

                    let has_pts = (flags2 & 0x80) != 0;
                    let has_dts = (flags2 & 0x40) != 0;
                    let pts = if has_pts && hdr_data_len >= 5 {
                        Some(decode_mpeg_ts(&pes[3..8]))
                    } else {
                        None
                    };
                    let dts = if has_pts && has_dts && hdr_data_len >= 10 {
                        Some(decode_mpeg_ts(&pes[8..13]))
                    } else {
                        None
                    };

                    if stream_id == 0xBD {
                        // Sony PSP PSMF Private Stream 1 carries a 4-byte subheader before ATRAC3+ bytes
                        if es_start + 4 > pes.len() {
                            continue;
                        }
                        let substream_id = pes[es_start];
                        let payload = pes[es_start + 4..].to_vec();
                        return Ok(Some(DemuxPacket {
                            stream: StreamKind::AudioAtrac3Plus,
                            stream_id,
                            substream_id,
                            pts,
                            dts,
                            payload,
                        }));
                    } else {
                        let payload = pes[es_start..].to_vec();
                        return Ok(Some(DemuxPacket {
                            stream: StreamKind::VideoH264,
                            stream_id,
                            substream_id: 0,
                            pts,
                            dts,
                            payload,
                        }));
                    }
                }
                // Any other PES packet with 16-bit length
                0xC0..=0xDF | 0xF0..=0xFF => {
                    let Some(len_b) = self.read_exact_bounded(2)? else {
                        return Ok(None);
                    };
                    let plen = u64::from(u16::from_be_bytes([len_b[0], len_b[1]]));
                    if !self.skip_bounded(plen)? {
                        return Ok(None);
                    }
                }
                _ => {}
            }
        }
        Ok(None)
    }

    /// Walks up to `max_packets` (or the full stream if `None`) and gathers demux statistics.
    pub fn scan_stats(&mut self, max_packets: Option<u64>) -> Result<PsmfDemuxStats> {
        let mut stats = PsmfDemuxStats::default();
        let mut seen = 0u64;
        while let Some(pkt) = self.next_packet()? {
            match pkt.stream {
                StreamKind::VideoH264 => {
                    stats.video_packets += 1;
                    stats.video_bytes += pkt.payload.len() as u64;
                    stats.h264_nal_starts += count_annexb_nals(&pkt.payload);
                    if let Some(pts) = pkt.pts {
                        if stats.first_video_pts.is_none() {
                            stats.first_video_pts = Some(pts);
                        }
                        stats.last_video_pts = Some(pts);
                    }
                }
                StreamKind::AudioAtrac3Plus => {
                    stats.audio_packets += 1;
                    stats.audio_bytes += pkt.payload.len() as u64;
                    if pkt.payload.len() >= 2 && pkt.payload[0] == 0x0F && pkt.payload[1] == 0xD0 {
                        stats.atrac3plus_syncs += 1;
                    }
                    if let Some(pts) = pkt.pts {
                        if stats.first_audio_pts.is_none() {
                            stats.first_audio_pts = Some(pts);
                        }
                        stats.last_audio_pts = Some(pts);
                    }
                }
            }
            seen += 1;
            if let Some(limit) = max_packets {
                if seen >= limit {
                    break;
                }
            }
        }
        Ok(stats)
    }
}

/// Decodes a 33-bit MPEG-2 PES PTS/DTS timestamp from its 5-byte marker-bit encoding.
pub fn decode_mpeg_ts(b: &[u8]) -> u64 {
    ((u64::from(b[0] & 0x0E)) << 29)
        | (u64::from(b[1]) << 22)
        | ((u64::from(b[2] & 0xFE)) << 14)
        | (u64::from(b[3]) << 7)
        | (u64::from(b[4]) >> 1)
}

/// Encodes a 33-bit 90 kHz timestamp into MPEG-2 PES 5-byte marker-bit format (for synthetic tests).
pub fn encode_mpeg_ts(prefix_nibble: u8, ts: u64) -> [u8; 5] {
    [
        (prefix_nibble << 4) | ((((ts >> 30) & 0x07) as u8) << 1) | 1,
        ((ts >> 22) & 0xFF) as u8,
        ((((ts >> 15) & 0x7F) as u8) << 1) | 1,
        ((ts >> 7) & 0xFF) as u8,
        (((ts & 0x7F) as u8) << 1) | 1,
    ]
}

fn count_annexb_nals(data: &[u8]) -> u64 {
    let mut count = 0u64;
    let mut i = 0usize;
    while i + 3 < data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 0 && data[i + 3] == 1 {
            count += 1;
            i += 4;
        } else {
            i += 1;
        }
    }
    count
}

/// Builds a 96-byte unencrypted Sony OpenMG (`EA3`) OMA container header for Sony PSP
/// ATRAC3plus frames using the 2-byte config word extracted from a `0F D0 <c0> <c1>` frame header.
pub fn build_atrac3plus_oma_header(config_bytes: [u8; 2]) -> [u8; 96] {
    let mut hdr = [0u8; 96];
    hdr[0..4].copy_from_slice(b"EA3\x01");
    hdr[4..6].copy_from_slice(&96u16.to_be_bytes()); // header size = 96 bytes
    hdr[6..8].copy_from_slice(&0xFFFFu16.to_be_bytes()); // unencrypted
    hdr[32] = 0x01; // ATRAC3plus codec ID
    hdr[33] = 0x00;
    hdr[34] = config_bytes[0];
    hdr[35] = config_bytes[1];
    hdr
}

/// Computes the raw payload byte length of a single Sony ATRAC3plus frame from its
/// 2-byte big-endian config word (after the `0x0F 0xD0` PSP sync word).
pub fn atrac3plus_frame_bytes(config_bytes: [u8; 2]) -> usize {
    let word = u16::from_be_bytes(config_bytes);
    (usize::from(word & 0x03FF) + 1) * 8
}

/// Strips Sony PSP 8-byte per-frame headers (`0x0F 0xD0 <c0> <c1> 00 00 00 00`) from concatenated
/// `StreamKind::AudioAtrac3Plus` elementary stream bytes and wraps them in a valid Sony `EA3` OMA
/// container stream decodable by standard LGPL FFmpeg (`-f oma`).
///
/// Returns `None` if no valid `0F D0` ATRAC3plus sync header is found.
pub fn wrap_psp_atrac3plus_as_oma(at3_stream: &[u8]) -> Option<Vec<u8>> {
    // Locate first 0F D0 sync marker
    let mut pos = 0usize;
    while pos + 8 <= at3_stream.len() {
        if at3_stream[pos] == 0x0F && at3_stream[pos + 1] == 0xD0 {
            break;
        }
        pos += 1;
    }
    if pos + 8 > at3_stream.len() {
        return None;
    }

    let config = [at3_stream[pos + 2], at3_stream[pos + 3]];
    let frame_len = atrac3plus_frame_bytes(config);
    if frame_len == 0 || frame_len > 8192 {
        return None;
    }

    let mut out = Vec::with_capacity(96 + at3_stream.len());
    out.extend_from_slice(&build_atrac3plus_oma_header(config));

    while pos + 8 + frame_len <= at3_stream.len() {
        if at3_stream[pos] == 0x0F && at3_stream[pos + 1] == 0xD0 {
            let f_cfg = [at3_stream[pos + 2], at3_stream[pos + 3]];
            let f_len = atrac3plus_frame_bytes(f_cfg);
            if pos + 8 + f_len <= at3_stream.len() {
                out.extend_from_slice(&at3_stream[pos + 8..pos + 8 + f_len]);
                pos += 8 + f_len;
                continue;
            }
            break;
        }
        pos += 1;
    }

    if out.len() <= 96 {
        None
    } else {
        Some(out)
    }
}

/// Builds a minimal valid synthetic Sony PSMF `.pmf` stream containing 1 H.264 video packet
/// and 1 ATRAC3plus audio packet (for clean-room unit tests).
pub fn build_synthetic_pmf(
    video_es: &[u8],
    video_pts: u64,
    audio_es: &[u8],
    audio_pts: u64,
) -> Vec<u8> {
    let mut mpeg = Vec::new();
    // Pack header (14 bytes)
    mpeg.extend_from_slice(&[
        0x00, 0x00, 0x01, 0xBA, 0x44, 0x00, 0x04, 0x00, 0x04, 0x01, 0x01, 0x86, 0xA3, 0xF8,
    ]);

    // Video PES packet (0xE0)
    let v_pts_bytes = encode_mpeg_ts(0x02, video_pts);
    let v_plen = (3 + 5 + video_es.len()) as u16;
    mpeg.extend_from_slice(&[0x00, 0x00, 0x01, 0xE0]);
    mpeg.extend_from_slice(&v_plen.to_be_bytes());
    mpeg.extend_from_slice(&[0x80, 0x80, 0x05]);
    mpeg.extend_from_slice(&v_pts_bytes);
    mpeg.extend_from_slice(video_es);

    // Audio PES packet (0xBD with 4-byte PSP subheader)
    let a_pts_bytes = encode_mpeg_ts(0x02, audio_pts);
    let a_plen = (3 + 5 + 4 + audio_es.len()) as u16;
    mpeg.extend_from_slice(&[0x00, 0x00, 0x01, 0xBD]);
    mpeg.extend_from_slice(&a_plen.to_be_bytes());
    mpeg.extend_from_slice(&[0x80, 0x80, 0x05]);
    mpeg.extend_from_slice(&a_pts_bytes);
    mpeg.extend_from_slice(&[0x00, 0x00, 0x00, 0x00]); // PSP subheader
    mpeg.extend_from_slice(audio_es);

    // Program end code
    mpeg.extend_from_slice(&[0x00, 0x00, 0x01, 0xB9]);

    let mut hdr = vec![0u8; 2048];
    hdr[0..4].copy_from_slice(PSMF_MAGIC);
    hdr[4..8].copy_from_slice(b"0015");
    hdr[8..12].copy_from_slice(&2048u32.to_be_bytes());
    hdr[12..16].copy_from_slice(&(mpeg.len() as u32).to_be_bytes());
    hdr[0x56..0x5A].copy_from_slice(&(video_pts as u32).to_be_bytes());
    hdr[0x5C..0x60].copy_from_slice(&((video_pts + 90_000) as u32).to_be_bytes());
    hdr[0x80..0x82].copy_from_slice(&2u16.to_be_bytes());
    // Video descriptor (480x272)
    hdr[0x82] = 0xE0;
    hdr[0x8E] = 30; // 480 / 16
    hdr[0x8F] = 17; // 272 / 16
                    // Audio descriptor (stereo 44100 Hz)
    hdr[0x92] = 0xBD;
    hdr[0xA0] = 2;
    hdr[0xA1] = 2;

    hdr.extend_from_slice(&mpeg);
    hdr
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn demuxes_synthetic_pmf_video_and_audio_packets() {
        let h264 = [
            0x00, 0x00, 0x00, 0x01, 0x09, 0x10, 0x00, 0x00, 0x00, 0x01, 0x27, 0x4D,
        ];
        let at3 = [0x0F, 0xD0, 0x28, 0x5C, 0x11, 0x22, 0x33, 0x44];
        let pmf = build_synthetic_pmf(&h264, 90_000, &at3, 85_069);

        let mut demux = PsmfDemuxer::open(Cursor::new(pmf)).unwrap();
        assert_eq!(demux.header().version, "0015");
        assert_eq!(demux.header().video_width, 480);
        assert_eq!(demux.header().video_height, 272);
        assert_eq!(demux.header().audio_channels, 2);
        assert_eq!(demux.header().audio_sample_rate, 44_100);
        assert!((demux.header().duration_seconds() - 1.0).abs() < 1e-6);

        let p0 = demux.next_packet().unwrap().unwrap();
        assert_eq!(p0.stream, StreamKind::VideoH264);
        assert_eq!(p0.pts, Some(90_000));
        assert_eq!(p0.payload, h264);

        let p1 = demux.next_packet().unwrap().unwrap();
        assert_eq!(p1.stream, StreamKind::AudioAtrac3Plus);
        assert_eq!(p1.pts, Some(85_069));
        assert_eq!(p1.payload, at3);

        assert!(demux.next_packet().unwrap().is_none());

        demux.rewind().unwrap();
        let stats = demux.scan_stats(None).unwrap();
        assert_eq!(stats.video_packets, 1);
        assert_eq!(stats.audio_packets, 1);
        assert_eq!(stats.h264_nal_starts, 2);
        assert_eq!(stats.atrac3plus_syncs, 1);
    }

    #[test]
    fn wraps_psp_atrac3plus_frames_into_sony_ea3_oma_container() {
        // Real PSP PMF config 0x285C -> (0x5C + 1) * 8 = 744 bytes per frame (752 stride with 8-byte header)
        let cfg = [0x28u8, 0x5Cu8];
        assert_eq!(atrac3plus_frame_bytes(cfg), 744);

        let mut es = Vec::new();
        for f in 0u8..2u8 {
            es.extend_from_slice(&[0x0F, 0xD0, cfg[0], cfg[1], 0x00, 0x00, 0x00, 0x00]);
            es.extend(std::iter::repeat_n(0xA0 + f, 744));
        }

        let oma = wrap_psp_atrac3plus_as_oma(&es).unwrap();
        assert_eq!(&oma[0..4], b"EA3\x01");
        assert_eq!(u16::from_be_bytes([oma[4], oma[5]]), 96);
        assert_eq!(oma[32], 0x01);
        assert_eq!(&oma[34..36], &cfg);
        assert_eq!(oma.len(), 96 + 744 * 2);
        assert_eq!(oma[96], 0xA0);
        assert_eq!(oma[96 + 744], 0xA1);
    }
}
