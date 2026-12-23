use std::f64::consts::PI;

use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};
use crate::hca_tables::{
    ATH_CURVE, MDCT_WINDOW, QUANTIZED_SPECTRUM_BITS, QUANTIZED_SPECTRUM_MAX_BITS,
    QUANTIZED_SPECTRUM_VALUE, SCALE_TO_RESOLUTION_CURVE,
};
use crate::pcm::{AudioCodec, AudioInfo, DecodedAudio, LoopPoints};

const SUBFRAMES_PER_FRAME: usize = 8;
const SAMPLES_PER_SUBFRAME: usize = 128;
const SAMPLES_PER_FRAME: usize = SUBFRAMES_PER_FRAME * SAMPLES_PER_SUBFRAME; // 1024

/// Parsed CRI HCA (`HCA\0`) header across v1.02, v1.03 (`dec\0`), and v2.0 (`comp`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HcaHeader {
    pub version: u16,
    pub data_offset: u16,
    pub channels: u8,
    pub sample_rate: u32,
    pub frame_count: u32,
    pub inserted_samples: u16,
    pub appended_samples: u16,
    pub frame_size: u16,
    pub min_resolution: u8,
    pub max_resolution: u8,
    pub track_count: u8,
    pub channel_config: u8,
    pub total_band_count: u8,
    pub base_band_count: u8,
    pub stereo_band_count: u8,
    pub bands_per_hfr_group: u8,
    pub ath_type: u16,
    pub cipher_type: u16,
    pub rva_volume: f32,
    pub loop_points: Option<LoopPoints>,
    pub loop_start_frame: Option<u32>,
    pub loop_end_frame: Option<u32>,
    pub comment: Option<String>,
    pub header_crc_ok: bool,
}

impl HcaHeader {
    pub fn is_encrypted(&self) -> bool {
        self.cipher_type != 0
    }

    pub fn total_samples(&self) -> u64 {
        let raw = u64::from(self.frame_count) * (SAMPLES_PER_FRAME as u64);
        raw.saturating_sub(u64::from(self.inserted_samples))
            .saturating_sub(u64::from(self.appended_samples))
    }

    pub fn to_audio_info(&self) -> AudioInfo {
        AudioInfo {
            codec: AudioCodec::Hca,
            sample_rate: self.sample_rate,
            channels: u16::from(self.channels),
            total_samples: self.total_samples(),
            loop_points: self.loop_points,
            encrypted: self.is_encrypted(),
            encryption_type: self.cipher_type,
        }
    }
}

/// Returns true if `data` starts with the CRI HCA magic (`HCA\0`, tolerating bit-7 encryption mask).
pub fn is_hca(data: &[u8]) -> bool {
    data.len() >= 8
        && (data[0] & 0x7F) == b'H'
        && (data[1] & 0x7F) == b'C'
        && (data[2] & 0x7F) == b'A'
        && (data[3] & 0x7F) == 0
}

/// Standard CRI HCA CRC-16 (polynomial `0x8005`, MSB-first, init `0x0000`).
pub fn hca_crc16(data: &[u8]) -> u16 {
    const TABLE: [u16; 256] = {
        let mut t = [0u16; 256];
        let mut i = 0usize;
        while i < 256 {
            let mut c = (i as u16) << 8;
            let mut b = 0;
            while b < 8 {
                c = if (c & 0x8000) != 0 {
                    (c << 1) ^ 0x8005
                } else {
                    c << 1
                };
                b += 1;
            }
            t[i] = c;
            i += 1;
        }
        t
    };

    let mut crc = 0u16;
    for &b in data {
        let idx = ((crc >> 8) as u8 ^ b) as usize;
        crc = (crc << 8) ^ TABLE[idx];
    }
    crc
}

/// Parses a CRI HCA header (`fmt\0`, `comp`/`dec\0`, `ath\0`, `loop`, `ciph`, `rva\0`, `vbr\0`, `comm`, `pad\0`).
pub fn parse_hca_header(data: &[u8]) -> Result<HcaHeader> {
    if !is_hca(data) {
        return Err(AudioError::InvalidHca("missing HCA\\0 magic".into()));
    }
    let version = u16::from_be_bytes([data[4], data[5]]);
    let data_offset = u16::from_be_bytes([data[6], data[7]]);
    let hdr_len = usize::from(data_offset);
    if hdr_len < 16 || hdr_len > data.len() {
        return Err(AudioError::InvalidHca(format!(
            "invalid data_offset 0x{data_offset:04x} for buffer len {}",
            data.len()
        )));
    }

    let expected_crc = u16::from_be_bytes([data[hdr_len - 2], data[hdr_len - 1]]);
    let actual_crc = hca_crc16(&data[..hdr_len - 2]);
    let header_crc_ok = expected_crc == actual_crc;

    let mut channels = 0u8;
    let mut sample_rate = 0u32;
    let mut frame_count = 0u32;
    let mut inserted_samples = 0u16;
    let mut appended_samples = 0u16;
    let mut has_fmt = false;

    let mut frame_size = 0u16;
    let mut min_resolution = 1u8;
    let mut max_resolution = 15u8;
    let mut track_count = 1u8;
    let mut channel_config = 0u8;
    let mut total_band_count = 128u8;
    let mut base_band_count = 128u8;
    let mut stereo_band_count = 0u8;
    let mut bands_per_hfr_group = 0u8;
    let mut has_comp = false;

    let mut ath_type = if version < 0x0200 { 1u16 } else { 0u16 };
    let mut cipher_type = 0u16;
    let mut rva_volume = 1.0f32;
    let mut loop_raw: Option<(u32, u32, u16, u16)> = None;
    let mut comment: Option<String> = None;

    let mut pos = 8usize;
    let limit = hdr_len.saturating_sub(2);
    while pos + 4 <= limit {
        let tag = [
            data[pos] & 0x7F,
            data[pos + 1] & 0x7F,
            data[pos + 2] & 0x7F,
            data[pos + 3] & 0x7F,
        ];
        match &tag {
            b"fmt\0" => {
                if pos + 16 > limit {
                    return Err(AudioError::InvalidHca("truncated fmt chunk".into()));
                }
                channels = data[pos + 4];
                sample_rate = (u32::from(data[pos + 5]) << 16)
                    | (u32::from(data[pos + 6]) << 8)
                    | u32::from(data[pos + 7]);
                frame_count = u32::from_be_bytes(data[pos + 8..pos + 12].try_into().unwrap());
                inserted_samples = u16::from_be_bytes([data[pos + 12], data[pos + 13]]);
                appended_samples = u16::from_be_bytes([data[pos + 14], data[pos + 15]]);
                has_fmt = true;
                pos += 16;
            }
            b"comp" => {
                if pos + 16 > limit {
                    return Err(AudioError::InvalidHca("truncated comp chunk".into()));
                }
                frame_size = u16::from_be_bytes([data[pos + 4], data[pos + 5]]);
                min_resolution = data[pos + 6];
                max_resolution = data[pos + 7];
                track_count = data[pos + 8].max(1);
                channel_config = data[pos + 9];
                total_band_count = data[pos + 10];
                base_band_count = data[pos + 11];
                stereo_band_count = data[pos + 12];
                bands_per_hfr_group = data[pos + 13];
                has_comp = true;
                pos += 16;
            }
            b"dec\0" => {
                if pos + 12 > limit {
                    return Err(AudioError::InvalidHca("truncated dec chunk".into()));
                }
                frame_size = u16::from_be_bytes([data[pos + 4], data[pos + 5]]);
                min_resolution = data[pos + 6];
                max_resolution = data[pos + 7];
                let count1 = data[pos + 8].saturating_add(1);
                let count2 = data[pos + 9].saturating_add(1);
                let cfg = data[pos + 10];
                let stereo_type = data[pos + 11];

                channel_config = cfg >> 4;
                track_count = (cfg & 0x0F).max(1);
                total_band_count = count1;
                if stereo_type == 0 {
                    base_band_count = count1;
                    stereo_band_count = 0;
                } else {
                    base_band_count = count2.min(count1);
                    stereo_band_count = count1.saturating_sub(base_band_count);
                }
                bands_per_hfr_group = 0;
                has_comp = true;
                pos += 12;
            }
            b"vbr\0" => {
                if pos + 8 > limit {
                    break;
                }
                pos += 8;
            }
            b"ath\0" => {
                if pos + 6 > limit {
                    return Err(AudioError::InvalidHca("truncated ath chunk".into()));
                }
                ath_type = u16::from_be_bytes([data[pos + 4], data[pos + 5]]);
                pos += 6;
            }
            b"loop" => {
                if pos + 16 > limit {
                    return Err(AudioError::InvalidHca("truncated loop chunk".into()));
                }
                let start_frame = u32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap());
                let end_frame = u32::from_be_bytes(data[pos + 8..pos + 12].try_into().unwrap());
                let pre = u16::from_be_bytes([data[pos + 12], data[pos + 13]]);
                let post = u16::from_be_bytes([data[pos + 14], data[pos + 15]]);
                loop_raw = Some((start_frame, end_frame, pre, post));
                pos += 16;
            }
            b"ciph" => {
                if pos + 6 > limit {
                    return Err(AudioError::InvalidHca("truncated ciph chunk".into()));
                }
                cipher_type = u16::from_be_bytes([data[pos + 4], data[pos + 5]]);
                pos += 6;
            }
            b"rva\0" => {
                if pos + 8 > limit {
                    return Err(AudioError::InvalidHca("truncated rva chunk".into()));
                }
                rva_volume = f32::from_be_bytes(data[pos + 4..pos + 8].try_into().unwrap());
                pos += 8;
            }
            b"comm" => {
                if pos + 5 > limit {
                    break;
                }
                let clen = usize::from(data[pos + 4]);
                let end = (pos + 5 + clen).min(limit);
                let s = String::from_utf8_lossy(&data[pos + 5..end])
                    .trim_matches('\0')
                    .to_string();
                if !s.is_empty() {
                    comment = Some(s);
                }
                pos = end;
            }
            b"pad\0" => break,
            _ => break,
        }
    }

    if !has_fmt || !has_comp {
        return Err(AudioError::InvalidHca(
            "missing required fmt or comp/dec chunk".into(),
        ));
    }
    if channels == 0 || channels > 16 || sample_rate == 0 || frame_size < 4 {
        return Err(AudioError::InvalidHca(format!(
            "invalid HCA params (ch={channels}, sr={sample_rate}, frame_size={frame_size})"
        )));
    }
    if total_band_count == 0 || usize::from(total_band_count) > SAMPLES_PER_SUBFRAME {
        return Err(AudioError::InvalidHca(format!(
            "invalid total_band_count {total_band_count}"
        )));
    }

    let (loop_points, loop_start_frame, loop_end_frame) =
        if let Some((sf, ef, pre, post)) = loop_raw {
            let start = (u64::from(sf) * SAMPLES_PER_FRAME as u64 + u64::from(pre))
                .saturating_sub(u64::from(inserted_samples));
            let end = (u64::from(ef + 1) * SAMPLES_PER_FRAME as u64)
                .saturating_sub(u64::from(post))
                .saturating_sub(u64::from(inserted_samples));
            (
                Some(LoopPoints {
                    start_sample: start,
                    end_sample: end,
                }),
                Some(sf),
                Some(ef),
            )
        } else {
            (None, None, None)
        };

    Ok(HcaHeader {
        version,
        data_offset,
        channels,
        sample_rate,
        frame_count,
        inserted_samples,
        appended_samples,
        frame_size,
        min_resolution,
        max_resolution,
        track_count,
        channel_config,
        total_band_count,
        base_band_count,
        stereo_band_count,
        bands_per_hfr_group,
        ath_type,
        cipher_type,
        rva_volume,
        loop_points,
        loop_start_frame,
        loop_end_frame,
        comment,
        header_crc_ok,
    })
}

/// Decodes an unencrypted (or Type-1 static-cipher) CRI HCA stream to interleaved PCM16.
pub fn decode_hca(data: &[u8]) -> Result<DecodedAudio> {
    decode_hca_with_key(data, None, 0)
}

/// Decodes a CRI HCA stream, optionally supplying a 64-bit key and AWB subkey for `ciph=56`.
pub fn decode_hca_with_key(data: &[u8], key64: Option<u64>, subkey: u16) -> Result<DecodedAudio> {
    let hdr = parse_hca_header(data)?;

    let cipher_table = match hdr.cipher_type {
        0 => None,
        1 => Some(build_cipher_type1()),
        56 => {
            let key = key64.ok_or(AudioError::EncryptedStream {
                codec: "HCA",
                scheme: 56,
            })?;
            Some(build_cipher_type56(key, subkey))
        }
        other => {
            return Err(AudioError::EncryptedStream {
                codec: "HCA",
                scheme: other,
            });
        }
    };

    let mut decoder = HcaDecoderState::new(&hdr);
    let ch = usize::from(hdr.channels);
    let fsize = usize::from(hdr.frame_size);
    let total_raw_frames = hdr.frame_count as usize;

    let mut raw_pcm: Vec<i16> = Vec::with_capacity(total_raw_frames * SAMPLES_PER_FRAME * ch);
    let mut frame_buf = vec![0u8; fsize];

    let mut offset = usize::from(hdr.data_offset);
    for _ in 0..total_raw_frames {
        if offset + fsize > data.len() {
            break;
        }
        frame_buf.copy_from_slice(&data[offset..offset + fsize]);
        offset += fsize;

        // Verify frame CRC16 (over stored bytes before cipher substitution)
        let expected_crc = u16::from_be_bytes([frame_buf[fsize - 2], frame_buf[fsize - 1]]);
        let actual_crc = hca_crc16(&frame_buf[..fsize - 2]);
        if expected_crc != actual_crc {
            raw_pcm.extend(std::iter::repeat_n(0i16, SAMPLES_PER_FRAME * ch));
            continue;
        }

        if let Some(ref table) = cipher_table {
            for b in &mut frame_buf[..fsize - 2] {
                *b = table[usize::from(*b)];
            }
        }

        decoder.decode_frame(&frame_buf[..fsize - 2], &mut raw_pcm);
    }

    // Trim inserted_samples from front and appended_samples from back
    let skip_front = (usize::from(hdr.inserted_samples) * ch).min(raw_pcm.len());
    let trim_back = usize::from(hdr.appended_samples) * ch;
    let end = raw_pcm.len().saturating_sub(trim_back).max(skip_front);
    let samples = raw_pcm[skip_front..end].to_vec();

    let mut info = hdr.to_audio_info();
    info.total_samples = (samples.len() / ch) as u64;
    Ok(DecodedAudio { info, samples })
}

// === Cipher substitution tables (Type 1 static & Type 56 64-bit key) ===

fn build_cipher_type1() -> [u8; 256] {
    let mut table = [0u8; 256];
    let mut v = 0u32;
    for slot in table.iter_mut().take(255).skip(1) {
        v = (v.wrapping_mul(13).wrapping_add(11)) & 0xFF;
        if v == 0 || v == 255 {
            v = (v.wrapping_mul(13).wrapping_add(11)) & 0xFF;
        }
        *slot = v as u8;
    }
    table[0] = 0;
    table[255] = 255;
    table
}

fn cipher_init_subtable(seed: u8) -> [u8; 16] {
    let mut out = [0u8; 16];
    let mul = ((usize::from(seed) & 1) << 3) | 5;
    let add = (usize::from(seed) & 0xE) | 1;
    let mut x = usize::from(seed) >> 4;
    for slot in &mut out {
        x = (x * mul + add) & 0xF;
        *slot = x as u8;
    }
    out
}

fn build_cipher_type56(mut key: u64, subkey: u16) -> [u8; 256] {
    if subkey != 0 {
        let sk = u64::from(subkey);
        key = key.wrapping_mul((sk << 16) | ((!sk).wrapping_add(2) & 0xFFFF));
    }
    if key == 0 {
        return std::array::from_fn(|i| i as u8);
    }
    let k = key.wrapping_sub(1);
    let kc: [u8; 8] = [
        (k & 0xFF) as u8,
        ((k >> 8) & 0xFF) as u8,
        ((k >> 16) & 0xFF) as u8,
        ((k >> 24) & 0xFF) as u8,
        ((k >> 32) & 0xFF) as u8,
        ((k >> 40) & 0xFF) as u8,
        ((k >> 48) & 0xFF) as u8,
        0,
    ];
    let t1: [u8; 8] = [
        kc[1],
        kc[6] ^ kc[1],
        kc[2] ^ kc[3],
        kc[2],
        kc[1] ^ kc[2],
        kc[3] ^ kc[4],
        kc[4] ^ kc[5],
        kc[5] ^ kc[6],
    ];

    let t2 = cipher_init_subtable(kc[0]);
    let mut t3 = [0u8; 256];
    let mut idx = 0usize;
    for i in 0..16 {
        let sub = cipher_init_subtable(t1[i & 7]);
        let hi = t2[i] << 4;
        for s in sub {
            t3[idx] = hi | s;
            idx += 1;
        }
    }

    let mut table = [0u8; 256];
    let mut x = 0usize;
    let mut out_i = 1usize;
    for _ in 0..256 {
        x = (x + 17) & 0xFF;
        let v = t3[x];
        if v != 0 && v != 255 && out_i < 255 {
            table[out_i] = v;
            out_i += 1;
        }
    }
    table[0] = 0;
    table[255] = 255;
    table
}

// === HCA Bitstream Reader ===

struct HcaBits<'a> {
    data: &'a [u8],
    bit_pos: usize,
    total_bits: usize,
}

impl<'a> HcaBits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            bit_pos: 0,
            total_bits: data.len() * 8,
        }
    }

    fn peek_bits(&self, count: usize) -> u32 {
        if count == 0 {
            return 0;
        }
        let mut val = 0u32;
        for i in 0..count {
            let p = self.bit_pos + i;
            let bit = if p < self.total_bits {
                (self.data[p / 8] >> (7 - (p % 8))) & 1
            } else {
                0
            };
            val = (val << 1) | u32::from(bit);
        }
        val
    }

    fn skip_bits(&mut self, count: usize) {
        self.bit_pos = self.bit_pos.saturating_add(count).min(self.total_bits);
    }

    fn read_bits(&mut self, count: usize) -> u32 {
        let v = self.peek_bits(count);
        self.skip_bits(count);
        v
    }
}

// === HCA Channel & Frame Decoder ===

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChannelType {
    Discrete,
    StereoPrimary,
    StereoSecondary,
}

struct HcaChannel {
    ch_type: ChannelType,
    coded_count: usize,
    scale_factors: [u8; SAMPLES_PER_SUBFRAME],
    resolution: [u8; SAMPLES_PER_SUBFRAME],
    hfr_scales: [u8; 8],
    intensity: [u8; SUBFRAMES_PER_FRAME],
    gain: [f64; SAMPLES_PER_SUBFRAME],
    quant_spectra: [[i32; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
    spectra: [[f64; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
    imdct_prev: [f64; SAMPLES_PER_SUBFRAME],
    wave: [[f64; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
}

impl HcaChannel {
    fn new(ch_type: ChannelType, coded_count: usize) -> Self {
        Self {
            ch_type,
            coded_count,
            scale_factors: [0; SAMPLES_PER_SUBFRAME],
            resolution: [0; SAMPLES_PER_SUBFRAME],
            hfr_scales: [0; 8],
            intensity: [0; SUBFRAMES_PER_FRAME],
            gain: [0.0; SAMPLES_PER_SUBFRAME],
            quant_spectra: [[0; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
            spectra: [[0.0; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
            imdct_prev: [0.0; SAMPLES_PER_SUBFRAME],
            wave: [[0.0; SAMPLES_PER_SUBFRAME]; SUBFRAMES_PER_FRAME],
        }
    }
}

struct HcaDecoderState {
    total_band_count: usize,
    base_band_count: usize,
    stereo_band_count: usize,
    hfr_band_count: usize,
    hfr_group_count: usize,
    bands_per_hfr_group: usize,
    rva_volume: f64,
    ath: [u8; SAMPLES_PER_SUBFRAME],
    channels: Vec<HcaChannel>,
    dequant_scale: [f64; 64],
    quant_step_size: [f64; 16],
    scale_conv: [f64; 128],
    intensity_ratio: [f64; 15],
    dct4_cos: [[f64; SAMPLES_PER_SUBFRAME]; SAMPLES_PER_SUBFRAME],
}

impl HcaDecoderState {
    fn new(hdr: &HcaHeader) -> Self {
        let total = usize::from(hdr.total_band_count);
        let base = usize::from(hdr.base_band_count);
        let stereo = usize::from(hdr.stereo_band_count);
        let hfr_bands = total.saturating_sub(base + stereo);
        let bands_per_hfr = usize::from(hdr.bands_per_hfr_group);
        let hfr_group_count = if bands_per_hfr > 0 && hfr_bands > 0 {
            hfr_bands.div_ceil(bands_per_hfr).min(8)
        } else {
            0
        };

        let ch_count = usize::from(hdr.channels);
        let mut ch_types = vec![ChannelType::Discrete; ch_count];
        if stereo > 0 && ch_count >= 2 {
            let mut i = 0;
            while i + 1 < ch_count {
                ch_types[i] = ChannelType::StereoPrimary;
                ch_types[i + 1] = ChannelType::StereoSecondary;
                i += 2;
            }
        }
        let channels = ch_types
            .into_iter()
            .map(|ct| {
                let coded = if ct == ChannelType::StereoSecondary {
                    base
                } else {
                    (base + stereo).min(SAMPLES_PER_SUBFRAME)
                };
                HcaChannel::new(ct, coded)
            })
            .collect();

        let ath = build_ath_table(hdr.ath_type, hdr.sample_rate);

        // Exact HCA dequantization scaling: sqrt(128) * (2^(53/128))^(x - 63)
        let base_pow = 2.0f64.powf(53.0 / 128.0);
        let sqrt_n = (SAMPLES_PER_SUBFRAME as f64).sqrt();
        let mut dequant_scale = [0.0f64; 64];
        for (i, slot) in dequant_scale.iter_mut().enumerate() {
            *slot = sqrt_n * base_pow.powi(i as i32 - 63);
        }

        // Exact HCA quantization step sizes: 1 / (res_max(r) + 0.5)
        let mut quant_step_size = [0.0f64; 16];
        for (r, slot) in quant_step_size.iter_mut().enumerate().skip(1) {
            let max_val = if r < 8 { r } else { (1usize << (r - 4)) - 1 };
            *slot = 1.0 / (max_val as f64 + 0.5);
        }

        let mut scale_conv = [0.0f64; 128];
        for (i, slot) in scale_conv.iter_mut().enumerate().skip(2).take(125) {
            *slot = base_pow.powi(i as i32 - 64);
        }

        let mut intensity_ratio = [0.0f64; 15];
        for (i, slot) in intensity_ratio.iter_mut().enumerate() {
            *slot = (28.0 - (i as f64) * 2.0) / 14.0;
        }

        // Precompute 128-point orthogonal DCT-IV matrix scaled by sqrt(2 / 128)
        let n = SAMPLES_PER_SUBFRAME as f64;
        let dct_scale = (2.0 / n).sqrt();
        let mut dct4_cos = [[0.0f64; SAMPLES_PER_SUBFRAME]; SAMPLES_PER_SUBFRAME];
        for (i, row) in dct4_cos.iter_mut().enumerate() {
            for (k, cell) in row.iter_mut().enumerate() {
                let angle = (PI / n) * (i as f64 + 0.5) * (k as f64 + 0.5);
                *cell = angle.cos() * dct_scale;
            }
        }

        Self {
            total_band_count: total,
            base_band_count: base,
            stereo_band_count: stereo,
            hfr_band_count: hfr_bands,
            hfr_group_count,
            bands_per_hfr_group: bands_per_hfr,
            rva_volume: f64::from(hdr.rva_volume),
            ath,
            channels,
            dequant_scale,
            quant_step_size,
            scale_conv,
            intensity_ratio,
            dct4_cos,
        }
    }

    fn decode_frame(&mut self, frame: &[u8], out_pcm: &mut Vec<i16>) {
        if frame.len() < 4 || frame[0] != 0xFF || frame[1] != 0xFF {
            out_pcm.extend(std::iter::repeat_n(
                0i16,
                SAMPLES_PER_FRAME * self.channels.len(),
            ));
            return;
        }

        let mut br = HcaBits::new(&frame[2..]);
        let acceptable_noise_level = br.read_bits(9) as i32;
        let evaluation_boundary = (br.read_bits(7) as usize).min(SAMPLES_PER_SUBFRAME);

        // 1. Unpack per-channel scale factors, compute band resolutions, unpack intensity/HFR
        for ch in &mut self.channels {
            ch.scale_factors.fill(0);
            let delta_bits = br.read_bits(3) as usize;
            if delta_bits == 0 {
                // Silent channel
            } else if delta_bits >= 6 {
                for i in 0..ch.coded_count {
                    ch.scale_factors[i] = br.read_bits(6) as u8;
                }
            } else {
                ch.scale_factors[0] = br.read_bits(6) as u8;
                let max_delta = 1i32 << (delta_bits - 1);
                let bias = max_delta - 1;
                for i in 1..ch.coded_count {
                    let raw = br.read_bits(delta_bits) as i32;
                    let delta = raw - bias;
                    if delta < max_delta {
                        let val = i32::from(ch.scale_factors[i - 1]) + delta;
                        ch.scale_factors[i] = val.clamp(0, 63) as u8;
                    } else {
                        ch.scale_factors[i] = br.read_bits(6) as u8;
                    }
                }
            }

            // Calculate resolution for every coded band
            ch.resolution.fill(0);
            ch.gain.fill(0.0);
            let bound = evaluation_boundary.min(ch.coded_count);
            for i in 0..bound {
                let sf = ch.scale_factors[i];
                let res =
                    calculate_resolution(sf, i32::from(self.ath[i]) + acceptable_noise_level - 1);
                ch.resolution[i] = res;
                ch.gain[i] =
                    self.dequant_scale[usize::from(sf)] * self.quant_step_size[usize::from(res)];
            }
            for i in bound..ch.coded_count {
                let sf = ch.scale_factors[i];
                let res = calculate_resolution(sf, i32::from(self.ath[i]) + acceptable_noise_level);
                ch.resolution[i] = res;
                ch.gain[i] =
                    self.dequant_scale[usize::from(sf)] * self.quant_step_size[usize::from(res)];
            }

            // Intensity values or HFR scales
            ch.intensity.fill(0);
            ch.hfr_scales.fill(0);
            if ch.ch_type == ChannelType::StereoSecondary {
                for slot in &mut ch.intensity {
                    *slot = br.read_bits(4) as u8;
                }
            } else if self.hfr_group_count > 0 {
                for g in 0..self.hfr_group_count {
                    ch.hfr_scales[g] = br.read_bits(6) as u8;
                }
            }
        }

        // 2. Unpack quantized spectral coefficients & dequantize
        for sf in 0..SUBFRAMES_PER_FRAME {
            for ch in &mut self.channels {
                ch.spectra[sf].fill(0.0);
                for s in 0..ch.coded_count {
                    let res = usize::from(ch.resolution[s]);
                    let mut bits = usize::from(QUANTIZED_SPECTRUM_MAX_BITS[res]);
                    let code = br.peek_bits(bits) as usize;
                    let qval = if res < 8 {
                        let btab = QUANTIZED_SPECTRUM_BITS[res];
                        let vtab = QUANTIZED_SPECTRUM_VALUE[res];
                        if code < btab.len() {
                            bits = usize::from(btab[code]);
                            i32::from(vtab[code])
                        } else {
                            0
                        }
                    } else {
                        // Sign-magnitude with LSB as sign (0 = +, 1 = -); zero saves 1 bit
                        let mag = (code / 2) as i32;
                        let q = if (code & 1) == 0 { mag } else { -mag };
                        if q == 0 && bits > 0 {
                            bits -= 1;
                        }
                        q
                    };
                    br.skip_bits(bits);
                    ch.quant_spectra[sf][s] = qval;
                    ch.spectra[sf][s] = f64::from(qval) * ch.gain[s];
                }
            }
        }

        // 3. Reconstruct High Frequency (HFR) bands
        if self.hfr_group_count > 0 {
            let total_clamped = self.total_band_count.min(127);
            let hfr_start = self.base_band_count + self.stereo_band_count;
            let hfr_count = self
                .hfr_band_count
                .min(total_clamped.saturating_sub(self.hfr_band_count));
            for ch in &mut self.channels {
                if ch.ch_type == ChannelType::StereoSecondary {
                    continue;
                }
                let mut band = 0usize;
                for group in 0..self.hfr_group_count {
                    for _ in 0..self.bands_per_hfr_group {
                        if band >= hfr_count || hfr_start + band >= SAMPLES_PER_SUBFRAME {
                            break;
                        }
                        let high_band = hfr_start + band;
                        let low_band = hfr_start.saturating_sub(band + 1);
                        let idx = (i32::from(ch.hfr_scales[group])
                            - i32::from(ch.scale_factors[low_band])
                            + 64)
                            .clamp(0, 127) as usize;
                        let factor = self.scale_conv[idx];
                        for sf in 0..SUBFRAMES_PER_FRAME {
                            ch.spectra[sf][high_band] = factor * ch.spectra[sf][low_band];
                        }
                        band += 1;
                    }
                }
            }
        }

        // 4. Apply Intensity Stereo
        if self.stereo_band_count > 0 {
            let mut c = 0usize;
            while c + 1 < self.channels.len() {
                if self.channels[c].ch_type == ChannelType::StereoPrimary
                    && self.channels[c + 1].ch_type == ChannelType::StereoSecondary
                {
                    for sf in 0..SUBFRAMES_PER_FRAME {
                        let inten = usize::from(self.channels[c + 1].intensity[sf]);
                        if inten < self.intensity_ratio.len() {
                            let ratio_l = self.intensity_ratio[inten];
                            let ratio_r = ratio_l - 2.0;
                            let end = self.total_band_count.min(SAMPLES_PER_SUBFRAME);
                            for b in self.base_band_count..end {
                                let v = self.channels[c].spectra[sf][b];
                                self.channels[c].spectra[sf][b] = v * ratio_l;
                                self.channels[c + 1].spectra[sf][b] = v * ratio_r;
                            }
                        }
                    }
                }
                c += 2;
            }
        }

        // 5. Run 128-point IMDCT (DCT-IV + HCA 128-sample symmetric window overlap-add)
        let half = SAMPLES_PER_SUBFRAME / 2;
        for sf in 0..SUBFRAMES_PER_FRAME {
            for ch in &mut self.channels {
                let spec = &ch.spectra[sf];
                let mut dct_out = [0.0f64; SAMPLES_PER_SUBFRAME];
                for (out_val, row) in dct_out.iter_mut().zip(self.dct4_cos.iter()) {
                    let mut sum = 0.0f64;
                    for k in 0..SAMPLES_PER_SUBFRAME {
                        sum += spec[k] * row[k];
                    }
                    *out_val = sum;
                }

                for i in 0..half {
                    ch.wave[sf][i] = MDCT_WINDOW[i] * -dct_out[i + half] + ch.imdct_prev[i];
                    ch.wave[sf][i + half] = MDCT_WINDOW[i + half]
                        * dct_out[SAMPLES_PER_SUBFRAME - 1 - i]
                        - ch.imdct_prev[i + half];
                    ch.imdct_prev[i] =
                        MDCT_WINDOW[SAMPLES_PER_SUBFRAME - 1 - i] * dct_out[half - i - 1];
                    ch.imdct_prev[i + half] = MDCT_WINDOW[half - i - 1] * -dct_out[i];
                }
            }
        }

        // 6. Interleave 1024 samples × channels, apply RVA volume, clamp to i16
        let ch_count = self.channels.len();
        let scale = 32768.0 * self.rva_volume;
        for sf in 0..SUBFRAMES_PER_FRAME {
            for s in 0..SAMPLES_PER_SUBFRAME {
                for ch in 0..ch_count {
                    let v = (self.channels[ch].wave[sf][s] * scale)
                        .clamp(f64::from(i16::MIN), f64::from(i16::MAX))
                        as i16;
                    out_pcm.push(v);
                }
            }
        }
    }
}

fn calculate_resolution(scale_factor: u8, noise_level: i32) -> u8 {
    if scale_factor == 0 {
        return 0;
    }
    let pos = (noise_level - 5 * i32::from(scale_factor) / 2 + 2).clamp(0, 58) as usize;
    SCALE_TO_RESOLUTION_CURVE[pos]
}

fn build_ath_table(ath_type: u16, sample_rate: u32) -> [u8; SAMPLES_PER_SUBFRAME] {
    let mut out = [0u8; SAMPLES_PER_SUBFRAME];
    if ath_type == 0 {
        return out;
    }
    let mut acc = 0usize;
    let step = (0x8000usize.saturating_sub(sample_rate as usize / 2)).max(1);
    let _ = step;
    // Standard HCA ATH frequency scaling: map 0..128 bands across sample_rate/2 Hz
    let step_hz = (sample_rate as usize * 1000) / 24000;
    for slot in &mut out {
        let idx = (acc >> 13).min(ATH_CURVE.len() - 1);
        *slot = ATH_CURVE[idx];
        acc += step_hz;
    }
    out
}

/// Builds a valid synthetic CRI HCA v1.03 file with `frame_count` silent frames (for unit tests).
pub fn build_synthetic_hca(
    channels: u8,
    sample_rate: u32,
    frame_count: u32,
    cipher_type: u16,
    loop_frames: Option<(u32, u32)>,
) -> Vec<u8> {
    let frame_size: u16 = 128;
    let mut hdr = Vec::new();
    hdr.extend_from_slice(b"HCA\0");
    hdr.extend_from_slice(&0x0103u16.to_be_bytes());
    hdr.extend_from_slice(&0u16.to_be_bytes());

    // fmt chunk (16 bytes)
    hdr.extend_from_slice(b"fmt\0");
    hdr.push(channels);
    hdr.push(((sample_rate >> 16) & 0xFF) as u8);
    hdr.push(((sample_rate >> 8) & 0xFF) as u8);
    hdr.push((sample_rate & 0xFF) as u8);
    hdr.extend_from_slice(&frame_count.to_be_bytes());
    hdr.extend_from_slice(&0u16.to_be_bytes());
    hdr.extend_from_slice(&0u16.to_be_bytes());

    // dec chunk (12 bytes)
    hdr.extend_from_slice(b"dec\0");
    hdr.extend_from_slice(&frame_size.to_be_bytes());
    hdr.push(1);
    hdr.push(15);
    hdr.push(127);
    hdr.push(0);
    hdr.push(1);
    hdr.push(0);

    // ath chunk (6 bytes)
    hdr.extend_from_slice(b"ath\0");
    hdr.extend_from_slice(&0u16.to_be_bytes());

    if let Some((sf, ef)) = loop_frames {
        hdr.extend_from_slice(b"loop");
        hdr.extend_from_slice(&sf.to_be_bytes());
        hdr.extend_from_slice(&ef.to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
        hdr.extend_from_slice(&0u16.to_be_bytes());
    }

    // ciph chunk (6 bytes)
    hdr.extend_from_slice(b"ciph");
    hdr.extend_from_slice(&cipher_type.to_be_bytes());

    let data_offset = (hdr.len() + 2) as u16;
    hdr[6..8].copy_from_slice(&data_offset.to_be_bytes());
    let crc = hca_crc16(&hdr);
    hdr.extend_from_slice(&crc.to_be_bytes());

    let mut out = hdr;
    for _ in 0..frame_count {
        let mut f = vec![0u8; usize::from(frame_size)];
        f[0] = 0xFF;
        f[1] = 0xFF;
        let fcrc = hca_crc16(&f[..f.len() - 2]);
        let fl = f.len();
        f[fl - 2..fl].copy_from_slice(&fcrc.to_be_bytes());
        out.extend_from_slice(&f);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_decodes_synthetic_hca_with_loop() {
        let hca = build_synthetic_hca(2, 44100, 3, 0, Some((1, 2)));
        assert!(is_hca(&hca));
        let hdr = parse_hca_header(&hca).unwrap();
        assert!(hdr.header_crc_ok);
        assert_eq!(hdr.channels, 2);
        assert_eq!(hdr.sample_rate, 44100);
        assert_eq!(hdr.frame_count, 3);
        assert_eq!(
            hdr.loop_points,
            Some(LoopPoints {
                start_sample: 1024,
                end_sample: 3072
            })
        );

        let decoded = decode_hca(&hca).unwrap();
        assert_eq!(decoded.frame_count(), 3072);
        assert_eq!(decoded.samples.len(), 3072 * 2);
    }

    #[test]
    fn detects_encrypted_hca_type56() {
        let hca = build_synthetic_hca(1, 22050, 1, 56, None);
        let hdr = parse_hca_header(&hca).unwrap();
        assert!(hdr.is_encrypted());
        assert_eq!(hdr.cipher_type, 56);
        assert!(matches!(
            decode_hca(&hca),
            Err(AudioError::EncryptedStream {
                codec: "HCA",
                scheme: 56
            })
        ));
    }
}
