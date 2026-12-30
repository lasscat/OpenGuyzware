use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use ogw_audio::{AudioInfo, DecodedAudio, LoopPoints};
use ogw_engine::AudioOutputBackend;
use rodio::{OutputStream, OutputStreamHandle, Sink, Source};

const MAX_CONCURRENT_SE_SINKS: usize = 16;

/// Smooth ease-in/out gain ramp used for BGM fade-in, fade-out, crossfade, and SE fade-out.
#[derive(Debug, Clone, Copy, PartialEq)]
struct GainRamp {
    current: f32,
    start: f32,
    target: f32,
    elapsed: f32,
    duration: f32,
    active: bool,
}

impl GainRamp {
    fn immediate(value: f32) -> Self {
        let v = value.clamp(0.0, 1.0);
        Self {
            current: v,
            start: v,
            target: v,
            elapsed: 0.0,
            duration: 0.0,
            active: false,
        }
    }

    fn fade(from: f32, to: f32, duration_ms: u32) -> Self {
        let f = from.clamp(0.0, 1.0);
        let t = to.clamp(0.0, 1.0);
        if duration_ms == 0 || (f - t).abs() <= f32::EPSILON {
            return Self::immediate(t);
        }
        Self {
            current: f,
            start: f,
            target: t,
            elapsed: 0.0,
            duration: (duration_ms as f32) / 1000.0,
            active: true,
        }
    }

    fn advance(&mut self, dt_seconds: f32) -> f32 {
        if !self.active {
            return self.current;
        }
        let dt = dt_seconds.max(0.0);
        self.elapsed = (self.elapsed + dt).min(self.duration);
        let u = (self.elapsed / self.duration).clamp(0.0, 1.0);
        // Cubic smoothstep for pop-free musical gain transitions.
        let eased = u * u * (3.0 - 2.0 * u);
        self.current = (self.start + (self.target - self.start) * eased).clamp(0.0, 1.0);
        if self.elapsed >= self.duration {
            self.current = self.target;
            self.active = false;
        }
        self.current
    }

    fn value(&self) -> f32 {
        self.current
    }

    fn is_finished(&self) -> bool {
        !self.active
    }
}

struct FadingOutBgmSink {
    sink: Sink,
    base_vol: f32,
    fade: GainRamp,
}

struct SeSink {
    sink: Sink,
    base_vol: f32,
    fade: GainRamp,
    stop_when_faded: bool,
}

fn pick_se_eviction_index<T>(
    items: &[T],
    is_fading: impl Fn(&T) -> bool,
    gain: impl Fn(&T) -> f32,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    items
        .iter()
        .enumerate()
        .filter(|(_, item)| is_fading(item))
        .min_by(|(_, a), (_, b)| gain(a).total_cmp(&gain(b)))
        .map(|(i, _)| i)
        .or(Some(0))
}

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
    bgm_fades: [GainRamp; 2],
    bgm_stop_on_fade_complete: [bool; 2],
    fading_out_bgm_sinks: Vec<FadingOutBgmSink>,
    se_sinks: Vec<SeSink>,
    voice_sink: Option<Sink>,
    voice_telemetry: Arc<PlaybackTelemetry>,
    voice_info: Option<AudioInfo>,
    voice_base_volume: f32,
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
                bgm_fades: [GainRamp::immediate(1.0), GainRamp::immediate(1.0)],
                bgm_stop_on_fade_complete: [false, false],
                fading_out_bgm_sinks: Vec::new(),
                se_sinks: Vec::new(),
                voice_sink: None,
                voice_telemetry,
                voice_info: None,
                voice_base_volume: 1.0,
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
                bgm_fades: [GainRamp::immediate(1.0), GainRamp::immediate(1.0)],
                bgm_stop_on_fade_complete: [false, false],
                fading_out_bgm_sinks: Vec::new(),
                se_sinks: Vec::new(),
                voice_sink: None,
                voice_telemetry,
                voice_info: None,
                voice_base_volume: 1.0,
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
                let gain = self.bgm_base_volumes[i]
                    * self.bgm_fades[i].value()
                    * self.bgm_volume
                    * self.master_volume;
                sink.set_volume(gain.clamp(0.0, 1.5));
            }
        }
        for fading in &self.fading_out_bgm_sinks {
            let gain = fading.base_vol * fading.fade.value() * self.bgm_volume * self.master_volume;
            fading.sink.set_volume(gain.clamp(0.0, 1.5));
        }
        for se in &self.se_sinks {
            let gain = se.base_vol * se.fade.value() * self.se_volume * self.master_volume;
            se.sink.set_volume(gain.clamp(0.0, 1.5));
        }
        if let Some(ref sink) = self.voice_sink {
            sink.set_volume(
                (self.voice_base_volume * self.voice_volume * self.master_volume).clamp(0.0, 1.5),
            );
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
        self.play_bgm_faded(channel, decoded, volume, 0)
    }

    /// Plays a looping BGM track with a smooth fade-in (and crossfades out any active track on the same channel).
    pub fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        fade_in_ms: u32,
    ) -> Result<(), String> {
        let idx = usize::from(channel.min(1));
        if fade_in_ms > 0 {
            if let Some(old_sink) = self.bgm_sinks[idx].take() {
                if !old_sink.empty() {
                    let from_gain = self.bgm_fades[idx].value();
                    self.fading_out_bgm_sinks.push(FadingOutBgmSink {
                        sink: old_sink,
                        base_vol: self.bgm_base_volumes[idx],
                        fade: GainRamp::fade(from_gain, 0.0, fade_in_ms),
                    });
                } else {
                    old_sink.stop();
                }
            }
        } else {
            self.stop_bgm(channel);
        }

        let handle = self.handle.as_ref().ok_or_else(|| {
            self.backend_error
                .clone()
                .unwrap_or_else(|| "No audio output".into())
        })?;
        let sink = Sink::try_new(handle).map_err(|e| e.to_string())?;
        self.bgm_base_volumes[idx] = volume.clamp(0.0, 1.5);
        self.bgm_fades[idx] = GainRamp::fade(0.0, 1.0, fade_in_ms);
        self.bgm_stop_on_fade_complete[idx] = false;
        let init_gain = self.bgm_base_volumes[idx]
            * self.bgm_fades[idx].value()
            * self.bgm_volume
            * self.master_volume;
        sink.set_volume(init_gain.clamp(0.0, 1.5));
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
        self.bgm_fades[idx] = GainRamp::immediate(1.0);
        self.bgm_stop_on_fade_complete[idx] = false;
        self.bgm_telemetry[idx]
            .current_frame
            .store(0, Ordering::Relaxed);
    }

    /// Smoothly fades out the BGM track on `channel` and stops it when the ramp reaches zero.
    pub fn stop_bgm_faded(&mut self, channel: u8, fade_out_ms: u32) {
        let idx = usize::from(channel.min(1));
        if fade_out_ms == 0 || self.bgm_sinks[idx].as_ref().is_none_or(|s| s.empty()) {
            self.stop_bgm(channel);
            return;
        }
        let from_gain = self.bgm_fades[idx].value();
        self.bgm_fades[idx] = GainRamp::fade(from_gain, 0.0, fade_out_ms);
        self.bgm_stop_on_fade_complete[idx] = true;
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

    /// Returns `true` when any BGM or SE fade ramp is currently active.
    pub fn has_active_fade(&self) -> bool {
        self.bgm_fades.iter().any(|f| f.active)
            || !self.fading_out_bgm_sinks.is_empty()
            || self.se_sinks.iter().any(|s| s.fade.active)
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

    /// Plays a one-shot sound effect (allowing concurrent overlapping SE clips up to a safe cap).
    pub fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        // Reap finished SE sinks
        self.se_sinks.retain(|s| !s.sink.empty());
        while self.se_sinks.len() >= MAX_CONCURRENT_SE_SINKS {
            if let Some(evict_idx) =
                pick_se_eviction_index(&self.se_sinks, |s| s.stop_when_faded, |s| s.fade.value())
            {
                let old = self.se_sinks.remove(evict_idx);
                old.sink.stop();
            } else {
                break;
            }
        }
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
        self.se_sinks.push(SeSink {
            sink,
            base_vol,
            fade: GainRamp::immediate(1.0),
            stop_when_faded: false,
        });
        Ok(())
    }

    pub fn stop_all_se(&mut self) {
        for se in self.se_sinks.drain(..) {
            se.sink.stop();
        }
    }

    /// Fades out all currently playing sound effects and reaps them once silent.
    pub fn stop_all_se_faded(&mut self, fade_out_ms: u32) {
        if fade_out_ms == 0 {
            self.stop_all_se();
            return;
        }
        for se in &mut self.se_sinks {
            let from_gain = se.fade.value();
            se.fade = GainRamp::fade(from_gain, 0.0, fade_out_ms);
            se.stop_when_faded = true;
        }
    }

    /// Plays a character dialogue voice clip on the dedicated Voice channel with live RMS lip-sync tap.
    pub fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        self.play_voice_with_volume(decoded, 1.0)
    }

    /// Plays a character dialogue voice clip scaled by a per-clip volume multiplier.
    pub fn play_voice_with_volume(
        &mut self,
        decoded: DecodedAudio,
        volume: f32,
    ) -> Result<(), String> {
        self.stop_voice();
        self.voice_base_volume = volume.clamp(0.0, 1.5);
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
        sink.set_volume(
            (self.voice_base_volume * self.voice_volume * self.master_volume).clamp(0.0, 1.5),
        );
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

    /// Advances all active BGM/SE fade ramps and reaps completed outgoing sinks.
    pub fn tick_audio(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        for i in 0..2 {
            let was_active = self.bgm_fades[i].active;
            let gain = self.bgm_fades[i].advance(dt);
            if let Some(ref sink) = self.bgm_sinks[i] {
                if self.bgm_stop_on_fade_complete[i] && self.bgm_fades[i].is_finished() {
                    self.stop_bgm(i as u8);
                } else if was_active {
                    let effective =
                        (self.bgm_base_volumes[i] * gain * self.bgm_volume * self.master_volume)
                            .clamp(0.0, 1.5);
                    sink.set_volume(effective);
                }
            }
        }

        let mut i = 0;
        while i < self.fading_out_bgm_sinks.len() {
            let fading = &mut self.fading_out_bgm_sinks[i];
            let was_active = fading.fade.active;
            let gain = fading.fade.advance(dt);
            if fading.sink.empty() || fading.fade.is_finished() {
                let done = self.fading_out_bgm_sinks.swap_remove(i);
                done.sink.stop();
            } else {
                if was_active {
                    let effective = (fading.base_vol * gain * self.bgm_volume * self.master_volume)
                        .clamp(0.0, 1.5);
                    fading.sink.set_volume(effective);
                }
                i += 1;
            }
        }

        let mut j = 0;
        while j < self.se_sinks.len() {
            let se = &mut self.se_sinks[j];
            let was_active = se.fade.active;
            let gain = se.fade.advance(dt);
            if se.sink.empty() || (se.stop_when_faded && se.fade.is_finished()) {
                let done = self.se_sinks.remove(j);
                done.sink.stop();
            } else {
                if was_active {
                    let effective =
                        (se.base_vol * gain * self.se_volume * self.master_volume).clamp(0.0, 1.5);
                    se.sink.set_volume(effective);
                }
                j += 1;
            }
        }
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

    /// Stops all VN playback channels (BGM ch0/ch1, fading BGM, SE, Voice, Movie).
    pub fn stop_vn_all(&mut self) {
        self.stop_bgm(0);
        self.stop_bgm(1);
        for fading in self.fading_out_bgm_sinks.drain(..) {
            fading.sink.stop();
        }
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

    fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        fade_in_ms: u32,
    ) -> Result<(), String> {
        AudioPlayer::play_bgm_faded(self, channel, decoded, volume, fade_in_ms)
    }

    fn stop_bgm_faded(&mut self, channel: u8, fade_out_ms: u32) {
        AudioPlayer::stop_bgm_faded(self, channel, fade_out_ms);
    }

    fn stop_all_se_faded(&mut self, fade_out_ms: u32) {
        AudioPlayer::stop_all_se_faded(self, fade_out_ms);
    }

    fn play_voice_with_volume(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        AudioPlayer::play_voice_with_volume(self, decoded, volume)
    }

    fn tick_audio(&mut self, dt_seconds: f32) {
        AudioPlayer::tick_audio(self, dt_seconds);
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

    #[test]
    fn gain_ramp_fade_in_out_and_zero_duration() {
        let mut fade_in = GainRamp::fade(0.0, 1.0, 1000);
        assert_eq!(fade_in.value(), 0.0);
        assert!(!fade_in.is_finished());
        let mid = fade_in.advance(0.5);
        assert!((mid - 0.5).abs() < 1e-4);
        assert!(fade_in.advance(0.25) > mid);
        assert_eq!(fade_in.advance(0.5), 1.0);
        assert!(fade_in.is_finished());

        let mut fade_out = GainRamp::fade(0.8, 0.0, 400);
        assert!((fade_out.value() - 0.8).abs() < 1e-4);
        assert!(fade_out.advance(-1.0) <= 0.8);
        assert_eq!(fade_out.advance(0.4), 0.0);
        assert!(fade_out.is_finished());

        let snap = GainRamp::fade(0.0, 1.0, 0);
        assert_eq!(snap.value(), 1.0);
        assert!(snap.is_finished());
    }

    #[test]
    fn se_eviction_prefers_quietest_fading_sink_then_oldest() {
        let items = vec![(false, 1.0f32), (true, 0.6f32), (true, 0.1f32)];
        assert_eq!(pick_se_eviction_index(&items, |x| x.0, |x| x.1), Some(2));
        let active_only = vec![(false, 1.0f32), (false, 0.4f32)];
        assert_eq!(
            pick_se_eviction_index(&active_only, |x| x.0, |x| x.1),
            Some(0)
        );
        assert_eq!(
            pick_se_eviction_index::<(bool, f32)>(&[], |x| x.0, |x| x.1),
            None
        );
    }

    #[test]
    fn has_active_fade_tracks_bgm_fade_ramps() {
        let mut audio = AudioPlayer::new();
        assert!(!audio.has_active_fade());
        audio.bgm_fades[0] = GainRamp::fade(0.0, 1.0, 500);
        assert!(audio.has_active_fade());
        audio.tick_audio(0.25);
        assert!(audio.has_active_fade());
        audio.tick_audio(0.30);
        assert!(!audio.has_active_fade());
    }
}
