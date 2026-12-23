use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{AudioError, Result};

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioCodec {
    Adx,
    Ahx,
    Hca,
}

/// Sample-accurate loop range (in per-channel PCM frames).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct LoopPoints {
    pub start_sample: u64,
    pub end_sample: u64,
}

/// Decoded stream metadata common across ADX, AHX, and HCA.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AudioInfo {
    pub codec: AudioCodec,
    pub sample_rate: u32,
    pub channels: u16,
    /// Total per-channel PCM sample frames.
    pub total_samples: u64,
    pub loop_points: Option<LoopPoints>,
    pub encrypted: bool,
    /// Codec-specific encryption scheme flag (`0` = unencrypted; ADX `8`/`9`; HCA `1`/`56`).
    pub encryption_type: u16,
}

impl AudioInfo {
    pub fn duration_seconds(&self) -> f64 {
        if self.sample_rate == 0 {
            0.0
        } else {
            self.total_samples as f64 / f64::from(self.sample_rate)
        }
    }
}

/// Decoded interleaved 16-bit signed PCM audio buffer.
#[derive(Debug, Clone)]
pub struct DecodedAudio {
    pub info: AudioInfo,
    /// Interleaved signed 16-bit PCM samples (`frame_count * channels`).
    pub samples: Vec<i16>,
}

impl DecodedAudio {
    /// Returns the number of per-channel sample frames currently stored in `samples`.
    pub fn frame_count(&self) -> usize {
        let ch = usize::from(self.info.channels.max(1));
        self.samples.len() / ch
    }

    /// Converts interleaved PCM16 samples to normalized `[-1.0, 1.0]` f32 samples.
    pub fn samples_f32(&self) -> Vec<f32> {
        self.samples
            .iter()
            .map(|&s| f32::from(s) / 32768.0)
            .collect()
    }

    /// Computes a normalized `[0.0, 1.0]` RMS amplitude envelope for lip-sync animation
    /// (e.g. driving Live2D mouth-open parameters or MotionPortrait jaw curves).
    ///
    /// `window_ms` specifies the window length in milliseconds (commonly `16.67` for 60 fps
    /// or `33.33` for 30 fps).
    pub fn rms_envelope(&self, window_ms: f32) -> Vec<f32> {
        let ch = usize::from(self.info.channels.max(1));
        let sr = self.info.sample_rate.max(1) as f32;
        let frames_per_window = ((sr * window_ms.max(1.0) / 1000.0).round() as usize).max(1);
        let total_frames = self.frame_count();
        if total_frames == 0 {
            return Vec::new();
        }

        let mut env = Vec::with_capacity(total_frames.div_ceil(frames_per_window));
        let mut frame_idx = 0usize;
        while frame_idx < total_frames {
            let end_frame = (frame_idx + frames_per_window).min(total_frames);
            let mut sum_sq = 0.0f64;
            let mut count = 0usize;
            for f in frame_idx..end_frame {
                for c in 0..ch {
                    let v = f64::from(self.samples[f * ch + c]) / 32768.0;
                    sum_sq += v * v;
                    count += 1;
                }
            }
            let rms = if count > 0 {
                (sum_sq / count as f64).sqrt() as f32
            } else {
                0.0
            };
            env.push(rms.clamp(0.0, 1.0));
            frame_idx = end_frame;
        }
        env
    }

    /// Writes a standard RIFF WAVE (PCM 16-bit little-endian) stream.
    /// When `info.loop_points` is present, appends a standard `smpl` sampler loop chunk.
    pub fn write_wav(&self, mut writer: impl Write) -> Result<()> {
        let channels = self.info.channels.max(1);
        let sample_rate = self.info.sample_rate.max(1);
        let bits_per_sample: u16 = 16;
        let block_align = channels * (bits_per_sample / 8);
        let byte_rate = sample_rate * u32::from(block_align);
        let data_bytes = (self.samples.len() * 2) as u32;
        let smpl_chunk_total: u32 = if self.info.loop_points.is_some() {
            8 + 36 + 24
        } else {
            0
        };
        let riff_size = 4 + (8 + 16) + (8 + data_bytes) + smpl_chunk_total;

        writer.write_all(b"RIFF")?;
        writer.write_all(&riff_size.to_le_bytes())?;
        writer.write_all(b"WAVE")?;

        // fmt chunk
        writer.write_all(b"fmt ")?;
        writer.write_all(&16u32.to_le_bytes())?;
        writer.write_all(&1u16.to_le_bytes())?; // PCM
        writer.write_all(&channels.to_le_bytes())?;
        writer.write_all(&sample_rate.to_le_bytes())?;
        writer.write_all(&byte_rate.to_le_bytes())?;
        writer.write_all(&block_align.to_le_bytes())?;
        writer.write_all(&bits_per_sample.to_le_bytes())?;

        // data chunk
        writer.write_all(b"data")?;
        writer.write_all(&data_bytes.to_le_bytes())?;
        for &s in &self.samples {
            writer.write_all(&s.to_le_bytes())?;
        }

        // optional smpl chunk for sample-accurate BGM loops
        if let Some(lp) = self.info.loop_points {
            let sample_period_ns = (1_000_000_000u64 / u64::from(sample_rate)) as u32;
            writer.write_all(b"smpl")?;
            writer.write_all(&60u32.to_le_bytes())?; // 36 + 1*24
            writer.write_all(&0u32.to_le_bytes())?; // manufacturer
            writer.write_all(&0u32.to_le_bytes())?; // product
            writer.write_all(&sample_period_ns.to_le_bytes())?;
            writer.write_all(&60u32.to_le_bytes())?; // MIDI unity note
            writer.write_all(&0u32.to_le_bytes())?; // pitch fraction
            writer.write_all(&0u32.to_le_bytes())?; // SMPTE format
            writer.write_all(&0u32.to_le_bytes())?; // SMPTE offset
            writer.write_all(&1u32.to_le_bytes())?; // num sample loops
            writer.write_all(&0u32.to_le_bytes())?; // sampler data
                                                    // loop struct
            writer.write_all(&0u32.to_le_bytes())?; // cue point id
            writer.write_all(&0u32.to_le_bytes())?; // type = forward loop
            writer.write_all(&(lp.start_sample as u32).to_le_bytes())?;
            writer.write_all(&(lp.end_sample as u32).to_le_bytes())?;
            writer.write_all(&0u32.to_le_bytes())?; // fraction
            writer.write_all(&0u32.to_le_bytes())?; // play count (0 = infinite)
        }

        Ok(())
    }

    /// Saves the decoded PCM audio to a `.wav` file on disk.
    pub fn save_wav(&self, path: impl AsRef<Path>) -> Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);
        self.write_wav(&mut writer)?;
        writer.flush()?;
        Ok(())
    }
}

/// Parsed Gen 1.1 (*Toradora! Portable!*) `.wav.vol` ASCII lip-sync envelope.
///
/// Format observed in all 126 `.wav.vol` files: `<duration_ms>,<binary_digits>`,
/// where each `'0'`/`'1'` digit spans ~83.3 ms (~12 Hz / 5 PSP frames at 60 fps).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct VolEnvelope {
    pub duration_ms: u32,
    pub steps: Vec<f32>,
}

impl VolEnvelope {
    pub fn parse(data: &[u8]) -> Result<Self> {
        let text = String::from_utf8_lossy(data);
        let trimmed = text.trim();
        let (dur_str, digits) = trimmed
            .split_once(',')
            .ok_or_else(|| AudioError::InvalidVol(format!("missing comma in {trimmed:?}")))?;
        let duration_ms = dur_str.trim().parse::<u32>().map_err(|_| {
            AudioError::InvalidVol(format!("invalid duration_ms: {:?}", dur_str.trim()))
        })?;
        let mut steps = Vec::with_capacity(digits.len());
        for ch in digits.trim().chars() {
            match ch {
                '0'..='9' => {
                    let val = (ch as u8 - b'0') as f32;
                    // Observed Toradora files use '0'/'1'; scale >1 digits proportionally if encountered.
                    steps.push(if val <= 1.0 {
                        val
                    } else {
                        (val / 9.0).min(1.0)
                    });
                }
                _ => {
                    return Err(AudioError::InvalidVol(format!(
                        "unexpected character {ch:?} in .vol envelope"
                    )));
                }
            }
        }
        Ok(Self { duration_ms, steps })
    }

    /// Evaluates mouth openness (`0.0..=1.0`) at `time_ms`.
    pub fn sample_at_ms(&self, time_ms: f32) -> f32 {
        if self.steps.is_empty() || self.duration_ms == 0 || time_ms < 0.0 {
            return 0.0;
        }
        let frac = time_ms / self.duration_ms as f32;
        if frac >= 1.0 {
            return 0.0;
        }
        let idx = ((frac * self.steps.len() as f32) as usize).min(self.steps.len() - 1);
        self.steps[idx]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_rms_envelope_and_writes_valid_wav_with_loop() {
        let mut samples = Vec::new();
        // 441 frames silence, 441 frames half-scale square wave
        samples.extend(std::iter::repeat_n(0i16, 441));
        samples.extend(std::iter::repeat_n(16384i16, 441));

        let decoded = DecodedAudio {
            info: AudioInfo {
                codec: AudioCodec::Adx,
                sample_rate: 44100,
                channels: 1,
                total_samples: 882,
                loop_points: Some(LoopPoints {
                    start_sample: 100,
                    end_sample: 800,
                }),
                encrypted: false,
                encryption_type: 0,
            },
            samples,
        };

        let env = decoded.rms_envelope(10.0);
        assert_eq!(env.len(), 2);
        assert!(env[0] < 0.01);
        assert!((env[1] - 0.5).abs() < 0.02);

        let mut wav = Vec::new();
        decoded.write_wav(&mut wav).unwrap();
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert!(wav.windows(4).any(|w| w == b"smpl"));
    }

    #[test]
    fn parses_toradora_vol_envelope() {
        let env = VolEnvelope::parse(b"745,111001111").unwrap();
        assert_eq!(env.duration_ms, 745);
        assert_eq!(env.steps.len(), 9);
        assert_eq!(env.sample_at_ms(50.0), 1.0);
        assert_eq!(env.sample_at_ms(300.0), 0.0);
        assert_eq!(env.sample_at_ms(900.0), 0.0);
    }
}
