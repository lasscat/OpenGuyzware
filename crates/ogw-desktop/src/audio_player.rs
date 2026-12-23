use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ogw_audio::{AudioInfo, DecodedAudio, LoopPoints};
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};

/// Shared playback telemetry updated atomically from the audio callback thread.
struct PlaybackTelemetry {
    current_frame: AtomicU64,
    loop_enabled: AtomicBool,
}

/// Sample-accurate `rodio::Source` streaming decoded interleaved PCM16 audio with optional BGM looping.
pub struct LoopingPcmSource {
    samples: Arc<Vec<i16>>,
    channels: u16,
    sample_rate: u32,
    loop_points: Option<LoopPoints>,
    cursor_sample: usize,
    telemetry: Arc<PlaybackTelemetry>,
}

impl LoopingPcmSource {
    fn new(
        samples: Arc<Vec<i16>>,
        channels: u16,
        sample_rate: u32,
        loop_points: Option<LoopPoints>,
        telemetry: Arc<PlaybackTelemetry>,
    ) -> Self {
        Self {
            samples,
            channels: channels.max(1),
            sample_rate: sample_rate.max(1),
            loop_points,
            cursor_sample: 0,
            telemetry,
        }
    }
}

impl Iterator for LoopingPcmSource {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let ch = usize::from(self.channels);
        if self.samples.is_empty() {
            return None;
        }

        if let Some(lp) = self.loop_points {
            if self.telemetry.loop_enabled.load(Ordering::Relaxed) {
                let end_idx = (lp.end_sample as usize)
                    .saturating_mul(ch)
                    .min(self.samples.len());
                let start_idx = (lp.start_sample as usize).saturating_mul(ch).min(end_idx);
                if self.cursor_sample >= end_idx && end_idx > start_idx {
                    self.cursor_sample = start_idx;
                }
            }
        }

        if self.cursor_sample >= self.samples.len() {
            return None;
        }

        let s = self.samples[self.cursor_sample];
        self.cursor_sample += 1;
        if (self.cursor_sample & 255) == 0 {
            self.telemetry
                .current_frame
                .store((self.cursor_sample / ch) as u64, Ordering::Relaxed);
        }
        Some(f32::from(s) / 32768.0)
    }
}

impl Source for LoopingPcmSource {
    fn current_frame_len(&self) -> Option<usize> {
        None
    }

    fn channels(&self) -> u16 {
        self.channels
    }

    fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn total_duration(&self) -> Option<Duration> {
        if self.loop_points.is_some() && self.telemetry.loop_enabled.load(Ordering::Relaxed) {
            None
        } else {
            let frames = self.samples.len() / usize::from(self.channels);
            Some(Duration::from_secs_f64(
                frames as f64 / f64::from(self.sample_rate),
            ))
        }
    }
}

/// Native desktop audio playback controller backed by `rodio` with live lip-sync RMS tap.
pub struct AudioPlayer {
    _stream: Option<OutputStream>,
    handle: Option<OutputStreamHandle>,
    sink: Option<Sink>,
    telemetry: Arc<PlaybackTelemetry>,
    pub track_label: Option<String>,
    pub track_info: Option<AudioInfo>,
    rms_envelope: Vec<f32>,
    rms_window_ms: f32,
    pub backend_error: Option<String>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let telemetry = Arc::new(PlaybackTelemetry {
            current_frame: AtomicU64::new(0),
            loop_enabled: AtomicBool::new(true),
        });
        match OutputStream::try_default() {
            Ok((stream, handle)) => Self {
                _stream: Some(stream),
                handle: Some(handle),
                sink: None,
                telemetry,
                track_label: None,
                track_info: None,
                rms_envelope: Vec::new(),
                rms_window_ms: 33.33,
                backend_error: None,
            },
            Err(err) => Self {
                _stream: None,
                handle: None,
                sink: None,
                telemetry,
                track_label: None,
                track_info: None,
                rms_envelope: Vec::new(),
                rms_window_ms: 33.33,
                backend_error: Some(format!("Audio device unavailable: {err}")),
            },
        }
    }

    pub fn play(&mut self, label: String, decoded: DecodedAudio) -> Result<(), String> {
        self.stop();
        self.rms_envelope = decoded.rms_envelope(self.rms_window_ms);
        self.track_label = Some(label);
        self.track_info = Some(decoded.info.clone());
        self.telemetry.current_frame.store(0, Ordering::Relaxed);

        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        let source = LoopingPcmSource::new(
            Arc::new(decoded.samples),
            decoded.info.channels,
            decoded.info.sample_rate,
            decoded.info.loop_points,
            Arc::clone(&self.telemetry),
        );
        sink.append(source);
        sink.play();
        self.sink = Some(sink);
        Ok(())
    }

    pub fn toggle_pause(&self) {
        if let Some(ref sink) = self.sink {
            if sink.is_paused() {
                sink.play();
            } else {
                sink.pause();
            }
        }
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.telemetry.current_frame.store(0, Ordering::Relaxed);
    }

    pub fn is_playing(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    pub fn is_paused(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| s.is_paused() && !s.empty())
    }

    pub fn loop_enabled(&self) -> bool {
        self.telemetry.loop_enabled.load(Ordering::Relaxed)
    }

    pub fn set_loop_enabled(&self, enabled: bool) {
        self.telemetry
            .loop_enabled
            .store(enabled, Ordering::Relaxed);
    }

    pub fn playback_seconds(&self) -> f64 {
        let Some(ref info) = self.track_info else {
            return 0.0;
        };
        let frame = self.telemetry.current_frame.load(Ordering::Relaxed);
        frame as f64 / f64::from(info.sample_rate.max(1))
    }

    /// Returns the live normalized RMS lip-sync amplitude (`0.0..=1.0`) at the current playback time.
    pub fn current_rms(&self) -> f32 {
        if !self.is_playing() || self.rms_envelope.is_empty() {
            return 0.0;
        }
        let ms = self.playback_seconds() as f32 * 1000.0;
        let idx = ((ms / self.rms_window_ms) as usize).min(self.rms_envelope.len() - 1);
        self.rms_envelope[idx]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn looping_pcm_source_wraps_at_loop_points() {
        let samples = Arc::new(vec![100i16, 200, 300, 400, 500, 600]);
        let telemetry = Arc::new(PlaybackTelemetry {
            current_frame: AtomicU64::new(0),
            loop_enabled: AtomicBool::new(true),
        });
        let mut src = LoopingPcmSource::new(
            samples,
            1,
            44100,
            Some(LoopPoints {
                start_sample: 1,
                end_sample: 4,
            }),
            Arc::clone(&telemetry),
        );

        let out: Vec<i16> = (0..7)
            .map(|_| (src.next().unwrap() * 32768.0).round() as i16)
            .collect();
        // Frames: 0, 1, 2, 3, then loops back to 1, 2, 3
        assert_eq!(out, vec![100, 200, 300, 400, 200, 300, 400]);

        telemetry.loop_enabled.store(false, Ordering::Relaxed);
        let tail: Vec<i16> = src.map(|v| (v * 32768.0).round() as i16).collect();
        assert_eq!(tail, vec![500, 600]);
    }
}
