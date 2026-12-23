use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};
use crate::pcm::{AudioCodec, AudioInfo, DecodedAudio, LoopPoints};

/// Parsed CRI ADX header (`0x8000`, encoding types `0x02`/`0x03`/`0x04`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AdxHeader {
    pub copyright_offset: u16,
    pub data_offset: usize,
    pub encoding_type: u8,
    pub block_size: u8,
    pub sample_bitdepth: u8,
    pub channels: u8,
    pub sample_rate: u32,
    pub total_samples: u32,
    pub highpass_frequency: u16,
    pub version: u8,
    pub flags: u8,
    pub loop_points: Option<LoopPoints>,
    pub loop_start_byte: Option<u32>,
    pub loop_end_byte: Option<u32>,
}

impl AdxHeader {
    pub fn is_encrypted(&self) -> bool {
        self.flags == 0x08 || self.flags == 0x09
    }

    pub fn to_audio_info(&self) -> AudioInfo {
        AudioInfo {
            codec: AudioCodec::Adx,
            sample_rate: self.sample_rate,
            channels: u16::from(self.channels),
            total_samples: u64::from(self.total_samples),
            loop_points: self.loop_points,
            encrypted: self.is_encrypted(),
            encryption_type: u16::from(self.flags),
        }
    }
}

/// Returns true if `data` starts with a CRI ADX header (magic `0x8000` and encoding `0x02..=0x04`).
pub fn is_adx(data: &[u8]) -> bool {
    data.len() >= 20 && data[0] == 0x80 && data[1] == 0x00 && matches!(data[4], 0x02..=0x04)
}

/// Parses a CRI ADX header without decoding audio frames.
pub fn parse_adx_header(data: &[u8]) -> Result<AdxHeader> {
    if data.len() < 20 {
        return Err(AudioError::InvalidAdx(
            "buffer shorter than 20 bytes".into(),
        ));
    }
    if data[0] != 0x80 || data[1] != 0x00 {
        return Err(AudioError::InvalidAdx(format!(
            "expected 0x8000 magic, got {:02X} {:02X}",
            data[0], data[1]
        )));
    }

    let copyright_offset = u16::from_be_bytes([data[2], data[3]]);
    let data_offset = usize::from(copyright_offset) + 4;
    if copyright_offset < 6 || data_offset > data.len() {
        return Err(AudioError::InvalidAdx(format!(
            "invalid copyright_offset 0x{copyright_offset:04x} for length {}",
            data.len()
        )));
    }
    if &data[data_offset - 6..data_offset] != b"(c)CRI" {
        return Err(AudioError::InvalidAdx(
            "missing (c)CRI signature at copyright offset".into(),
        ));
    }

    let encoding_type = data[4];
    if !matches!(encoding_type, 0x02..=0x04) {
        return Err(AudioError::InvalidAdx(format!(
            "unexpected ADX encoding_type 0x{encoding_type:02x}"
        )));
    }
    let block_size = data[5];
    let sample_bitdepth = data[6];
    let channels = data[7];
    let sample_rate = u32::from_be_bytes(data[8..12].try_into().unwrap());
    let total_samples = u32::from_be_bytes(data[12..16].try_into().unwrap());
    let highpass_frequency = u16::from_be_bytes(data[16..18].try_into().unwrap());
    let version = data[18];
    let flags = data[19];

    if channels == 0 || sample_rate == 0 {
        return Err(AudioError::InvalidAdx(format!(
            "invalid channels ({channels}) or sample_rate ({sample_rate})"
        )));
    }

    let (loop_points, loop_start_byte, loop_end_byte) = match version {
        3 if data_offset >= 0x2C => {
            let enabled = u32::from_be_bytes(data[0x18..0x1C].try_into().unwrap());
            if enabled != 0 {
                let start_s = u32::from_be_bytes(data[0x1C..0x20].try_into().unwrap());
                let start_b = u32::from_be_bytes(data[0x20..0x24].try_into().unwrap());
                let end_s = u32::from_be_bytes(data[0x24..0x28].try_into().unwrap());
                let end_b = u32::from_be_bytes(data[0x28..0x2C].try_into().unwrap());
                (
                    Some(LoopPoints {
                        start_sample: u64::from(start_s),
                        end_sample: u64::from(end_s),
                    }),
                    Some(start_b),
                    Some(end_b),
                )
            } else {
                (None, None, None)
            }
        }
        4 if data_offset >= 0x38 => {
            let enabled = u32::from_be_bytes(data[0x24..0x28].try_into().unwrap());
            if enabled != 0 {
                let start_s = u32::from_be_bytes(data[0x28..0x2C].try_into().unwrap());
                let start_b = u32::from_be_bytes(data[0x2C..0x30].try_into().unwrap());
                let end_s = u32::from_be_bytes(data[0x30..0x34].try_into().unwrap());
                let end_b = u32::from_be_bytes(data[0x34..0x38].try_into().unwrap());
                (
                    Some(LoopPoints {
                        start_sample: u64::from(start_s),
                        end_sample: u64::from(end_s),
                    }),
                    Some(start_b),
                    Some(end_b),
                )
            } else {
                (None, None, None)
            }
        }
        _ => (None, None, None),
    };

    Ok(AdxHeader {
        copyright_offset,
        data_offset,
        encoding_type,
        block_size,
        sample_bitdepth,
        channels,
        sample_rate,
        total_samples,
        highpass_frequency,
        version,
        flags,
        loop_points,
        loop_start_byte,
        loop_end_byte,
    })
}

/// Computes the two 12-bit fixed-point IIR prediction coefficients `(c1, c2)` for ADX type 3/4.
fn adx_coefficients(highpass_freq: u16, sample_rate: u32) -> (i32, i32) {
    let a = std::f64::consts::SQRT_2
        - (2.0 * std::f64::consts::PI * f64::from(highpass_freq) / f64::from(sample_rate)).cos();
    let b = std::f64::consts::SQRT_2 - 1.0;
    let c = (a - ((a + b) * (a - b)).sqrt()) / b;
    let c1 = (c * 8192.0).floor() as i32;
    let c2 = (-(c * c) * 4096.0).floor() as i32;
    (c1, c2)
}

/// Decodes a CRI ADX stream (4-bit ADPCM, standard type `0x03`, exponential `0x04`, fixed `0x02`)
/// into interleaved signed 16-bit PCM.
pub fn decode_adx(data: &[u8]) -> Result<DecodedAudio> {
    let hdr = parse_adx_header(data)?;
    if hdr.is_encrypted() {
        return Err(AudioError::EncryptedStream {
            codec: "ADX",
            scheme: u16::from(hdr.flags),
        });
    }
    if hdr.sample_bitdepth != 4 || hdr.block_size < 3 {
        return Err(AudioError::Unsupported(format!(
            "unsupported ADX block_size={} bitdepth={}",
            hdr.block_size, hdr.sample_bitdepth
        )));
    }

    let channels = usize::from(hdr.channels);
    let block_size = usize::from(hdr.block_size);
    let samples_per_block = (block_size - 2) * 2; // 32 samples for standard 18-byte blocks
    let total_frames = hdr.total_samples as usize;

    let (base_c1, base_c2) = adx_coefficients(hdr.highpass_frequency, hdr.sample_rate);
    const FIXED_COEFS: [(i32, i32); 4] =
        [(0, 0), (0x0F00, 0), (0x1CC0, -0x0D00), (0x1880, -0x0DC0)];

    let mut hist = vec![(0i32, 0i32); channels];
    let mut out = vec![0i16; total_frames.saturating_mul(channels)];

    let mut pos = hdr.data_offset;
    let mut frame_cursor = 0usize;

    while frame_cursor < total_frames && pos + block_size * channels <= data.len() {
        // Check CRI EOF terminator frame (`0x8001` at start of block)
        if data[pos] == 0x80 && data[pos + 1] == 0x01 {
            break;
        }

        let frames_this_block = (total_frames - frame_cursor).min(samples_per_block);

        for (ch, hist_ch) in hist.iter_mut().enumerate() {
            let blk = &data[pos + ch * block_size..pos + (ch + 1) * block_size];
            let raw_scale = u16::from_be_bytes([blk[0], blk[1]]);
            let (scale, c1, c2) = match hdr.encoding_type {
                0x02 => {
                    let idx = usize::from((raw_scale >> 13) & 0x03);
                    let (fc1, fc2) = FIXED_COEFS[idx];
                    (i32::from(raw_scale & 0x1FFF) + 1, fc1, fc2)
                }
                0x04 => {
                    let exp = (raw_scale & 0x1FFF).min(15);
                    (1i32 << (12u16.saturating_sub(exp)), base_c1, base_c2)
                }
                _ => {
                    // Standard ADX type 0x03: scale = (raw_scale & 0x1FFF) + 1
                    (i32::from(raw_scale & 0x1FFF) + 1, base_c1, base_c2)
                }
            };

            let (mut s1, mut s2) = *hist_ch;
            for i in 0..samples_per_block {
                let byte = blk[2 + i / 2];
                let nib = if i % 2 == 0 {
                    (byte >> 4) as i32
                } else {
                    (byte & 0x0F) as i32
                };
                // 4-bit two's complement sign extension (-8..=7)
                let delta = if nib >= 8 { nib - 16 } else { nib };
                let predicted = (c1 * s1 + c2 * s2) >> 12;
                let sample =
                    (delta * scale + predicted).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
                s2 = s1;
                s1 = sample;

                if i < frames_this_block {
                    out[(frame_cursor + i) * channels + ch] = sample as i16;
                }
            }
            *hist_ch = (s1, s2);
        }

        pos += block_size * channels;
        frame_cursor += frames_this_block;
    }

    // Truncate if the stream ended early via EOF block
    out.truncate(frame_cursor * channels);

    let mut info = hdr.to_audio_info();
    info.total_samples = frame_cursor as u64;
    Ok(DecodedAudio { info, samples: out })
}

/// Encodes PCM16 mono or stereo samples into a valid synthetic CRI ADX v4 stream (for unit tests).
pub fn build_synthetic_adx(
    samples: &[i16],
    channels: u8,
    sample_rate: u32,
    loop_points: Option<LoopPoints>,
    flags: u8,
) -> Vec<u8> {
    let ch = usize::from(channels.max(1));
    let total_frames = samples.len() / ch;
    let highpass: u16 = 500;
    let (c1, c2) = adx_coefficients(highpass, sample_rate);

    let data_offset: usize = if loop_points.is_some() { 0x40 } else { 0x28 };
    let copyright_offset = (data_offset - 4) as u16;

    let mut out = vec![0u8; data_offset];
    out[0] = 0x80;
    out[1] = 0x00;
    out[2..4].copy_from_slice(&copyright_offset.to_be_bytes());
    out[4] = 0x03; // standard ADX
    out[5] = 18; // block_size
    out[6] = 4; // 4-bit
    out[7] = channels;
    out[8..12].copy_from_slice(&sample_rate.to_be_bytes());
    out[12..16].copy_from_slice(&(total_frames as u32).to_be_bytes());
    out[16..18].copy_from_slice(&highpass.to_be_bytes());
    out[18] = 4; // version 4
    out[19] = flags;

    if let Some(lp) = loop_points {
        out[0x24..0x28].copy_from_slice(&1u32.to_be_bytes());
        out[0x28..0x2C].copy_from_slice(&(lp.start_sample as u32).to_be_bytes());
        out[0x2C..0x30].copy_from_slice(&(data_offset as u32).to_be_bytes());
        out[0x30..0x34].copy_from_slice(&(lp.end_sample as u32).to_be_bytes());
        out[0x34..0x38].copy_from_slice(&(data_offset as u32).to_be_bytes());
    }
    out[data_offset - 6..data_offset].copy_from_slice(b"(c)CRI");

    let mut hist = vec![(0i32, 0i32); ch];
    let blocks = total_frames.div_ceil(32);
    for blk_idx in 0..blocks {
        let base_frame = blk_idx * 32;
        for (c, hist_c) in hist.iter_mut().enumerate() {
            // Find max residual to choose scale
            let (mut p1, mut p2) = *hist_c;
            let mut max_err = 0i32;
            for i in 0..32 {
                let target = if base_frame + i < total_frames {
                    i32::from(samples[(base_frame + i) * ch + c])
                } else {
                    0
                };
                let pred = (c1 * p1 + c2 * p2) >> 12;
                max_err = max_err.max((target - pred).abs());
                p2 = p1;
                p1 = target;
            }
            let scale = ((max_err + 6) / 7).clamp(1, 0x1FFF);
            let raw_scale = (scale - 1) as u16;
            out.extend_from_slice(&raw_scale.to_be_bytes());

            let (mut s1, mut s2) = *hist_c;
            let mut nibbles = [0u8; 32];
            for (i, slot) in nibbles.iter_mut().enumerate() {
                let target = if base_frame + i < total_frames {
                    i32::from(samples[(base_frame + i) * ch + c])
                } else {
                    0
                };
                let pred = (c1 * s1 + c2 * s2) >> 12;
                let q = ((target - pred) as f64 / f64::from(scale))
                    .round()
                    .clamp(-8.0, 7.0) as i32;
                let recon = (q * scale + pred).clamp(i32::from(i16::MIN), i32::from(i16::MAX));
                s2 = s1;
                s1 = recon;
                *slot = (q & 0x0F) as u8;
            }
            *hist_c = (s1, s2);
            for i in (0..32).step_by(2) {
                out.push((nibbles[i] << 4) | nibbles[i + 1]);
            }
        }
    }
    // EOF block
    out.extend_from_slice(&[0x80, 0x01, 0x00, 0x0E]);
    out.extend_from_slice(&[0u8; 14]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_synthetic_stereo_adx_with_loops() {
        let sr = 44100;
        let frames = 256;
        let mut src = Vec::with_capacity(frames * 2);
        for i in 0..frames {
            let t = i as f32 / sr as f32;
            let l = ((2.0 * std::f32::consts::PI * 440.0 * t).sin() * 12000.0) as i16;
            let r = ((2.0 * std::f32::consts::PI * 880.0 * t).sin() * 10000.0) as i16;
            src.push(l);
            src.push(r);
        }
        let lp = LoopPoints {
            start_sample: 32,
            end_sample: 224,
        };
        let encoded = build_synthetic_adx(&src, 2, sr, Some(lp), 0);
        assert!(is_adx(&encoded));

        let decoded = decode_adx(&encoded).unwrap();
        assert_eq!(decoded.info.sample_rate, sr);
        assert_eq!(decoded.info.channels, 2);
        assert_eq!(decoded.info.loop_points, Some(lp));
        assert!(!decoded.info.encrypted);
        assert_eq!(decoded.samples.len(), src.len());

        // ADPCM error should stay small compared to signal amplitude
        let mse: f64 = src
            .iter()
            .zip(&decoded.samples)
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
            .sum::<f64>()
            / src.len() as f64;
        assert!(mse.sqrt() < 800.0, "ADPCM RMSE too high: {}", mse.sqrt());
    }

    #[test]
    fn detects_encrypted_adx_flags() {
        let encoded = build_synthetic_adx(&[0i16; 64], 1, 22050, None, 0x08);
        let hdr = parse_adx_header(&encoded).unwrap();
        assert!(hdr.is_encrypted());
        assert!(matches!(
            decode_adx(&encoded),
            Err(AudioError::EncryptedStream {
                codec: "ADX",
                scheme: 8
            })
        ));
    }
}
