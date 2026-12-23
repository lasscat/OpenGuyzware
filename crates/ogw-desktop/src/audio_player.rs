use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ogw_audio::{AudioInfo, DecodedAudio, LoopPoints};
use ogw_engine::AudioOutputBackend;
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

/// Native desktop single-track audio preview player (used by Asset Explorer) plus
/// multi-channel VN mixer (BGM ch0 + BGM ch1 + SE + Voice with live lip-sync RMS tap).
pub struct AudioPlayer {
    _stream: Option<OutputStream>,
    handle: Option<OutputStreamHandle>,
    // Explorer preview channel
    sink: Option<Sink>,
    telemetry: Arc<PlaybackTelemetry>,
    pub track_label: Option<String>,
    pub track_info: Option<AudioInfo>,
    rms_envelope: Vec<f32>,
    rms_window_ms: f32,
    pub backend_error: Option<String>,

    // Multi-channel VN mixer channels
    bgm_sinks: [Option<Sink>; 2],
    bgm_telemetry: [Arc<PlaybackTelemetry>; 2],
    bgm_info: [Option<AudioInfo>; 2],
    bgm_base_volumes: [f32; 2],
    se_sinks: Vec<(Sink, f32)>,
    voice_sink: Option<Sink>,
    voice_telemetry: Arc<PlaybackTelemetry>,
    voice_info: Option<AudioInfo>,
    voice_rms_envelope: Vec<f32>,
    movie_sink: Option<Sink>,
    movie_telemetry: Arc<PlaybackTelemetry>,
    movie_sample_rate: u32,
    pub master_volume: f32,
    pub bgm_volume: f32,
    pub se_volume: f32,
    pub voice_volume: f32,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let mk_tel = |looping: bool| {
            Arc::new(PlaybackTelemetry {
                current_frame: AtomicU64::new(0),
                loop_enabled: AtomicBool::new(looping),
            })
        };
        let telemetry = mk_tel(true);
        let bgm_telemetry = [mk_tel(true), mk_tel(true)];
        let voice_telemetry = mk_tel(false);
        let movie_telemetry = mk_tel(false);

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
                bgm_sinks: [None, None],
                bgm_telemetry,
                bgm_info: [None, None],
                bgm_base_volumes: [1.0, 1.0],
                se_sinks: Vec::new(),
                voice_sink: None,
                voice_telemetry,
                voice_info: None,
                voice_rms_envelope: Vec::new(),
                movie_sink: None,
                movie_telemetry,
                movie_sample_rate: 44_100,
                master_volume: 0.85,
                bgm_volume: 0.80,
                se_volume: 0.90,
                voice_volume: 1.0,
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
                bgm_sinks: [None, None],
                bgm_telemetry,
                bgm_info: [None, None],
                bgm_base_volumes: [1.0, 1.0],
                se_sinks: Vec::new(),
                voice_sink: None,
                voice_telemetry,
                voice_info: None,
                voice_rms_envelope: Vec::new(),
                movie_sink: None,
                movie_telemetry,
                movie_sample_rate: 44_100,
                master_volume: 0.85,
                bgm_volume: 0.80,
                se_volume: 0.90,
                voice_volume: 1.0,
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
        sink.set_volume(self.master_volume);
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

    /// Updates master/BGM/SE/Voice channel multipliers live across all active sinks.
    pub fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        self.master_volume = master.clamp(0.0, 1.0);
        self.bgm_volume = bgm.clamp(0.0, 1.0);
        self.se_volume = se.clamp(0.0, 1.0);
        self.voice_volume = voice.clamp(0.0, 1.0);

        if let Some(ref sink) = self.sink {
            sink.set_volume(self.master_volume);
        }
        for i in 0..2 {
            if let Some(ref sink) = self.bgm_sinks[i] {
                sink.set_volume(
                    (self.bgm_base_volumes[i] * self.bgm_volume * self.master_volume)
                        .clamp(0.0, 1.5),
                );
            }
        }
        for (sink, base_vol) in &self.se_sinks {
            sink.set_volume((*base_vol * self.se_volume * self.master_volume).clamp(0.0, 1.5));
        }
        if let Some(ref sink) = self.voice_sink {
            sink.set_volume((self.voice_volume * self.master_volume).clamp(0.0, 1.5));
        }
        if let Some(ref sink) = self.movie_sink {
            sink.set_volume((self.master_volume * self.bgm_volume).clamp(0.0, 1.5));
        }
    }

    /// Plays a looping BGM track on channel 0 or 1 in Playable VN Mode.
    pub fn play_bgm(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
    ) -> Result<(), String> {
        let idx = usize::from(channel.min(1));
        self.stop_bgm(channel);
        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        self.bgm_base_volumes[idx] = volume.clamp(0.0, 1.5);
        sink.set_volume(
            (self.bgm_base_volumes[idx] * self.bgm_volume * self.master_volume).clamp(0.0, 1.5),
        );
        self.bgm_info[idx] = Some(decoded.info.clone());
        self.bgm_telemetry[idx]
            .current_frame
            .store(0, Ordering::Relaxed);
        let source = LoopingPcmSource::new(
            Arc::new(decoded.samples),
            decoded.info.channels,
            decoded.info.sample_rate,
            decoded.info.loop_points,
            Arc::clone(&self.bgm_telemetry[idx]),
        );
        sink.append(source);
        sink.play();
        self.bgm_sinks[idx] = Some(sink);
        Ok(())
    }

    pub fn stop_bgm(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if let Some(sink) = self.bgm_sinks[idx].take() {
            sink.stop();
        }
        self.bgm_info[idx] = None;
        self.bgm_telemetry[idx]
            .current_frame
            .store(0, Ordering::Relaxed);
    }

    pub fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        let idx = usize::from(channel.min(1));
        self.bgm_telemetry[idx]
            .loop_enabled
            .store(looping, Ordering::Relaxed);
    }

    pub fn is_bgm_looping(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_telemetry[idx].loop_enabled.load(Ordering::Relaxed)
    }

    pub fn is_bgm_playing(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_sinks[idx]
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    pub fn is_bgm_paused(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.bgm_sinks[idx]
            .as_ref()
            .is_some_and(|s| s.is_paused() && !s.empty())
    }

    pub fn toggle_bgm_pause(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if let Some(ref sink) = self.bgm_sinks[idx] {
            if sink.is_paused() {
                sink.play();
            } else {
                sink.pause();
            }
        }
    }

    pub fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        let idx = usize::from(channel.min(1));
        let info = self.bgm_info[idx].as_ref()?;
        let frame = self.bgm_telemetry[idx]
            .current_frame
            .load(Ordering::Relaxed);
        let elapsed = frame as f64 / f64::from(info.sample_rate.max(1));
        Some((elapsed, info.duration_seconds()))
    }

    /// Plays a one-shot sound effect (allowing concurrent overlapping SE clips).
    pub fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        // Reap finished SE sinks
        self.se_sinks.retain(|(s, _)| !s.empty());
        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        let base_vol = volume.clamp(0.0, 1.5);
        sink.set_volume((base_vol * self.se_volume * self.master_volume).clamp(0.0, 1.5));
        let tel = Arc::new(PlaybackTelemetry {
            current_frame: AtomicU64::new(0),
            loop_enabled: AtomicBool::new(false),
        });
        let source = LoopingPcmSource::new(
            Arc::new(decoded.samples),
            decoded.info.channels,
            decoded.info.sample_rate,
            None,
            tel,
        );
        sink.append(source);
        sink.play();
        self.se_sinks.push((sink, base_vol));
        Ok(())
    }

    pub fn stop_all_se(&mut self) {
        for (sink, _) in self.se_sinks.drain(..) {
            sink.stop();
        }
    }

    /// Plays a character dialogue voice clip on the dedicated Voice channel with live RMS lip-sync tap.
    pub fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        self.stop_voice();
        self.voice_rms_envelope = decoded.rms_envelope(self.rms_window_ms);
        self.voice_info = Some(decoded.info.clone());
        self.voice_telemetry
            .current_frame
            .store(0, Ordering::Relaxed);
        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        sink.set_volume((self.voice_volume * self.master_volume).clamp(0.0, 1.5));
        let source = LoopingPcmSource::new(
            Arc::new(decoded.samples),
            decoded.info.channels,
            decoded.info.sample_rate,
            None,
            Arc::clone(&self.voice_telemetry),
        );
        sink.append(source);
        sink.play();
        self.voice_sink = Some(sink);
        Ok(())
    }

    pub fn stop_voice(&mut self) {
        if let Some(sink) = self.voice_sink.take() {
            sink.stop();
        }
        self.voice_telemetry
            .current_frame
            .store(0, Ordering::Relaxed);
    }

    /// Plays decoded PCM16 cutscene audio for an active `.pmf` movie, scaled by
    /// `UserSettings` (`master_volume * bgm_volume`) with a sample-accurate A/V sync clock.
    pub fn play_movie_pcm(
        &mut self,
        samples: Vec<i16>,
        channels: u16,
        sample_rate: u32,
    ) -> Result<(), String> {
        self.stop_movie_audio();
        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        sink.set_volume((self.master_volume * self.bgm_volume).clamp(0.0, 1.5));
        self.movie_sample_rate = sample_rate.max(1);
        self.movie_telemetry
            .current_frame
            .store(0, Ordering::Relaxed);
        let source = LoopingPcmSource::new(
            Arc::new(samples),
            channels,
            sample_rate,
            None,
            Arc::clone(&self.movie_telemetry),
        );
        sink.append(source);
        sink.play();
        self.movie_sink = Some(sink);
        Ok(())
    }

    pub fn set_movie_paused(&self, paused: bool) {
        if let Some(ref sink) = self.movie_sink {
            if paused {
                sink.pause();
            } else {
                sink.play();
            }
        }
    }

    /// Returns the sample-accurate elapsed seconds of the active `.pmf` cutscene audio track.
    pub fn movie_playback_seconds(&self) -> Option<f64> {
        let sink = self.movie_sink.as_ref()?;
        if sink.empty() {
            return None;
        }
        let frame = self.movie_telemetry.current_frame.load(Ordering::Relaxed);
        Some(frame as f64 / f64::from(self.movie_sample_rate.max(1)))
    }

    pub fn stop_movie_audio(&mut self) {
        if let Some(sink) = self.movie_sink.take() {
            sink.stop();
        }
        self.movie_telemetry
            .current_frame
            .store(0, Ordering::Relaxed);
    }

    /// Stops all VN playback channels (BGM ch0/ch1, SE, Voice, Movie).
    pub fn stop_vn_all(&mut self) {
        self.stop_bgm(0);
        self.stop_bgm(1);
        self.stop_all_se();
        self.stop_voice();
        self.stop_movie_audio();
    }

    /// Stops every active audio channel (Explorer preview + VN mixer).
    pub fn stop_all(&mut self) {
        self.stop();
        self.stop_vn_all();
    }

    pub fn is_playing(&self) -> bool {
        self.sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    pub fn is_voice_playing(&self) -> bool {
        self.voice_sink
            .as_ref()
            .is_some_and(|s| !s.is_paused() && !s.empty())
    }

    /// Returns the live normalized RMS lip-sync amplitude (`0.0..=1.0`) for the active VN voice clip.
    pub fn current_voice_rms(&self) -> f32 {
        if !self.is_voice_playing() || self.voice_rms_envelope.is_empty() {
            return 0.0;
        }
        let Some(ref info) = self.voice_info else {
            return 0.0;
        };
        let frame = self.voice_telemetry.current_frame.load(Ordering::Relaxed);
        let ms = (frame as f64 / f64::from(info.sample_rate.max(1))) as f32 * 1000.0;
        let idx = ((ms / self.rms_window_ms) as usize).min(self.voice_rms_envelope.len() - 1);
        self.voice_rms_envelope[idx]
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

    /// Returns the live normalized RMS lip-sync amplitude (`0.0..=1.0`) at the current Explorer preview time.
    pub fn current_rms(&self) -> f32 {
        if !self.is_playing() || self.rms_envelope.is_empty() {
            return 0.0;
        }
        let ms = self.playback_seconds() as f32 * 1000.0;
        let idx = ((ms / self.rms_window_ms) as usize).min(self.rms_envelope.len() - 1);
        self.rms_envelope[idx]
    }
}

impl AudioOutputBackend for AudioPlayer {
    fn play_bgm(&mut self, channel: u8, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        AudioPlayer::play_bgm(self, channel, decoded, volume)
    }

    fn stop_bgm(&mut self, channel: u8) {
        AudioPlayer::stop_bgm(self, channel);
    }

    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        AudioPlayer::play_se(self, decoded, volume)
    }

    fn stop_all_se(&mut self) {
        AudioPlayer::stop_all_se(self);
    }

    fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        AudioPlayer::play_voice(self, decoded)
    }

    fn stop_voice(&mut self) {
        AudioPlayer::stop_voice(self);
    }

    fn stop_vn_all(&mut self) {
        AudioPlayer::stop_vn_all(self);
    }

    fn current_voice_rms(&self) -> f32 {
        AudioPlayer::current_voice_rms(self)
    }

    fn is_voice_playing(&self) -> bool {
        AudioPlayer::is_voice_playing(self)
    }

    fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        AudioPlayer::set_channel_volumes(self, master, bgm, se, voice);
    }

    fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        AudioPlayer::set_bgm_looping(self, channel, looping);
    }

    fn is_bgm_looping(&self, channel: u8) -> bool {
        AudioPlayer::is_bgm_looping(self, channel)
    }

    fn is_bgm_playing(&self, channel: u8) -> bool {
        AudioPlayer::is_bgm_playing(self, channel)
    }

    fn is_bgm_paused(&self, channel: u8) -> bool {
        AudioPlayer::is_bgm_paused(self, channel)
    }

    fn toggle_bgm_pause(&mut self, channel: u8) {
        AudioPlayer::toggle_bgm_pause(self, channel);
    }

    fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        AudioPlayer::bgm_playback_progress(self, channel)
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
        assert_eq!(out, vec![100, 200, 300, 400, 200, 300, 400]);

        telemetry.loop_enabled.store(false, Ordering::Relaxed);
        let tail: Vec<i16> = src.map(|v| (v * 32768.0).round() as i16).collect();
        assert_eq!(tail, vec![500, 600]);
    }
}
