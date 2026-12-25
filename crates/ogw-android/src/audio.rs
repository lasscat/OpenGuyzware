use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use ogw_audio::{DecodedAudio, LoopPoints};
use ogw_engine::AudioOutputBackend;

const DEFAULT_OUTPUT_RATE: u32 = 44_100;

struct TrackChannel {
    samples: Vec<i16>,
    channels: usize,
    sample_rate: u32,
    loop_points: Option<LoopPoints>,
    loop_enabled: bool,
    paused: bool,
    volume: f32,
    /// Dynamic fade multiplier (`0.0..=1.0`) stepped via [`Self::advance_fade`].
    fade_gain: f32,
    fade_start_gain: f32,
    fade_target_gain: f32,
    fade_elapsed_secs: f32,
    fade_duration_secs: f32,
    stop_after_fade: bool,
    /// Fractional source frame cursor for clean linear resampling to device output rate.
    frame_pos: f64,
    finished: bool,
}

impl TrackChannel {
    fn new(decoded: DecodedAudio, volume: f32, looping: bool) -> Self {
        Self {
            samples: decoded.samples,
            channels: usize::from(decoded.info.channels.max(1)),
            sample_rate: decoded.info.sample_rate.max(1),
            loop_points: decoded.info.loop_points,
            loop_enabled: looping,
            paused: false,
            volume,
            fade_gain: 1.0,
            fade_start_gain: 1.0,
            fade_target_gain: 1.0,
            fade_elapsed_secs: 0.0,
            fade_duration_secs: 0.0,
            stop_after_fade: false,
            frame_pos: 0.0,
            finished: false,
        }
    }

    fn start_fade(
        &mut self,
        from_gain: Option<f32>,
        target_gain: f32,
        duration_ms: u32,
        stop_after: bool,
    ) {
        let start = from_gain.unwrap_or(self.fade_gain).clamp(0.0, 1.0);
        let target = target_gain.clamp(0.0, 1.0);
        if duration_ms == 0 {
            self.fade_gain = target;
            self.fade_start_gain = target;
            self.fade_target_gain = target;
            self.fade_elapsed_secs = 0.0;
            self.fade_duration_secs = 0.0;
            self.stop_after_fade = false;
            if stop_after {
                self.finished = true;
            }
            return;
        }
        self.fade_gain = start;
        self.fade_start_gain = start;
        self.fade_target_gain = target;
        self.fade_elapsed_secs = 0.0;
        self.fade_duration_secs = duration_ms as f32 / 1000.0;
        self.stop_after_fade = stop_after;
    }

    fn advance_fade(&mut self, dt_seconds: f32) {
        if self.finished || self.fade_duration_secs <= 0.0 {
            return;
        }
        self.fade_elapsed_secs += dt_seconds.max(0.0);
        let t = (self.fade_elapsed_secs / self.fade_duration_secs).clamp(0.0, 1.0);
        self.fade_gain = self.fade_start_gain + (self.fade_target_gain - self.fade_start_gain) * t;
        if t >= 1.0 {
            self.fade_duration_secs = 0.0;
            self.fade_gain = self.fade_target_gain;
            if self.stop_after_fade {
                self.stop_after_fade = false;
                self.finished = true;
            }
        }
    }

    fn total_frames(&self) -> usize {
        self.samples.len() / self.channels
    }

    fn duration_seconds(&self) -> f64 {
        self.total_frames() as f64 / f64::from(self.sample_rate.max(1))
    }

    fn elapsed_seconds(&self) -> f64 {
        self.frame_pos / f64::from(self.sample_rate.max(1))
    }

    fn frame_stereo(&self, frame_idx: usize) -> (f32, f32) {
        let base = frame_idx * self.channels;
        let l = f32::from(self.samples[base]) / 32768.0;
        let r = if self.channels >= 2 && base + 1 < self.samples.len() {
            f32::from(self.samples[base + 1]) / 32768.0
        } else {
            l
        };
        (l, r)
    }

    fn sample_stereo(&mut self, output_rate: u32) -> Option<(f32, f32)> {
        if self.paused {
            return Some((0.0, 0.0));
        }
        let total = self.total_frames();
        if self.finished || total == 0 {
            self.finished = true;
            return None;
        }

        let (loop_start, loop_end) = if self.loop_enabled {
            if let Some(lp) = self.loop_points {
                let end = (lp.end_sample as usize).min(total);
                let start = (lp.start_sample as usize).min(end);
                if end > start {
                    if self.frame_pos >= end as f64 {
                        let span = (end - start) as f64;
                        self.frame_pos = start as f64 + (self.frame_pos - end as f64) % span;
                    }
                    (start, end)
                } else {
                    (0, total)
                }
            } else {
                if self.frame_pos >= total as f64 {
                    self.frame_pos %= total as f64;
                }
                (0, total)
            }
        } else {
            (0, total)
        };

        let idx = self.frame_pos as usize;
        if idx >= total {
            self.finished = true;
            return None;
        }

        // Linear interpolation between frame `idx` and `next_idx`
        let frac = (self.frame_pos - idx as f64) as f32;
        let next_idx = if idx + 1 < loop_end {
            idx + 1
        } else if self.loop_enabled {
            loop_start
        } else {
            idx
        };

        let (l0, r0) = self.frame_stereo(idx);
        let (l1, r1) = self.frame_stereo(next_idx.min(total - 1));
        let gain = self.volume * self.fade_gain;
        let l = (l0 + (l1 - l0) * frac) * gain;
        let r = (r0 + (r1 - r0) * frac) * gain;

        let step = f64::from(self.sample_rate) / f64::from(output_rate.max(1));
        self.frame_pos += step;
        Some((l, r))
    }
}

struct MixerInner {
    output_sample_rate: u32,
    master_volume: f32,
    bgm_volume: f32,
    se_volume: f32,
    voice_volume: f32,
    bgm_loop_flags: [bool; 2],
    bgm: [Option<TrackChannel>; 2],
    /// Crossfading / fading-out BGM tails drained automatically once fade completes.
    fading_out_bgm: Vec<TrackChannel>,
    se: Vec<TrackChannel>,
    voice: Option<TrackChannel>,
}

/// Multi-channel pure-Rust PCM software mixer (2 looping BGM channels with fade/crossfade +
/// concurrent SE with fade-out + Voice with per-clip gain and live RMS lip-sync tap) driving
/// Android NDK AAudio callbacks and host unit tests.
#[derive(Clone)]
pub struct AndroidAudioMixer {
    inner: Arc<Mutex<MixerInner>>,
    paused: Arc<AtomicBool>,
    voice_playing: Arc<AtomicBool>,
    voice_rms_bits: Arc<AtomicU32>,
}

impl Default for AndroidAudioMixer {
    fn default() -> Self {
        Self::new(DEFAULT_OUTPUT_RATE)
    }
}

impl AndroidAudioMixer {
    pub fn new(output_sample_rate: u32) -> Self {
        Self {
            inner: Arc::new(Mutex::new(MixerInner {
                output_sample_rate: output_sample_rate.max(8_000),
                master_volume: 0.85,
                bgm_volume: 0.80,
                se_volume: 0.90,
                voice_volume: 1.0,
                bgm_loop_flags: [true, true],
                bgm: [None, None],
                fading_out_bgm: Vec::new(),
                se: Vec::new(),
                voice: None,
            })),
            paused: Arc::new(AtomicBool::new(false)),
            voice_playing: Arc::new(AtomicBool::new(false)),
            voice_rms_bits: Arc::new(AtomicU32::new(0.0f32.to_bits())),
        }
    }

    pub fn set_output_sample_rate(&self, rate: u32) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.output_sample_rate = rate.max(8_000);
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        if paused {
            self.voice_rms_bits
                .store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    /// Mixes the next `out.len() / 2` stereo `f32` frames into `out`, updating live voice RMS.
    pub fn mix_interleaved_f32(&self, out: &mut [f32]) {
        if self.paused.load(Ordering::Relaxed) {
            out.fill(0.0);
            return;
        }
        let Ok(mut guard) = self.inner.lock() else {
            out.fill(0.0);
            return;
        };

        let rate = guard.output_sample_rate;
        let master = guard.master_volume;
        let bgm_vol = guard.bgm_volume;
        let se_vol = guard.se_volume;
        let voice_vol = guard.voice_volume;
        let frames = out.len() / 2;
        let mut voice_sq_sum = 0.0f64;
        let mut voice_samples = 0usize;

        for f in 0..frames {
            let mut l = 0.0f32;
            let mut r = 0.0f32;

            for bgm in &mut guard.bgm {
                if let Some(ch) = bgm.as_mut() {
                    if let Some((bl, br)) = ch.sample_stereo(rate) {
                        l += bl * bgm_vol;
                        r += br * bgm_vol;
                    }
                }
            }

            for bgm in &mut guard.fading_out_bgm {
                if let Some((bl, br)) = bgm.sample_stereo(rate) {
                    l += bl * bgm_vol;
                    r += br * bgm_vol;
                }
            }

            for se in &mut guard.se {
                if let Some((sl, sr)) = se.sample_stereo(rate) {
                    l += sl * se_vol;
                    r += sr * se_vol;
                }
            }

            if let Some(ref mut v) = guard.voice {
                if let Some((vl, vr)) = v.sample_stereo(rate) {
                    l += vl * voice_vol;
                    r += vr * voice_vol;
                    let mono = 0.5 * (f64::from(vl) + f64::from(vr));
                    voice_sq_sum += mono * mono;
                    voice_samples += 1;
                }
            }

            out[f * 2] = (l * master).clamp(-1.0, 1.0);
            out[f * 2 + 1] = (r * master).clamp(-1.0, 1.0);
        }

        // Reap finished channels
        for bgm in &mut guard.bgm {
            if bgm.as_ref().is_some_and(|c| c.finished) {
                *bgm = None;
            }
        }
        guard.fading_out_bgm.retain(|c| !c.finished);
        guard.se.retain(|c| !c.finished);
        if guard.voice.as_ref().is_some_and(|c| c.finished) {
            guard.voice = None;
        }

        let active_voice = guard.voice.is_some();
        self.voice_playing.store(active_voice, Ordering::Relaxed);
        let rms = if voice_samples > 0 {
            ((voice_sq_sum / voice_samples as f64).sqrt() as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        self.voice_rms_bits.store(rms.to_bits(), Ordering::Relaxed);
    }
}

impl AudioOutputBackend for AndroidAudioMixer {
    fn play_bgm(&mut self, channel: u8, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        self.play_bgm_faded(channel, decoded, volume, 0)
    }

    fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        fade_in_ms: u32,
    ) -> Result<(), String> {
        let idx = usize::from(channel.min(1));
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        let looping = guard.bgm_loop_flags[idx];
        let mut next = TrackChannel::new(decoded, volume.clamp(0.0, 1.5), looping);
        if fade_in_ms > 0 {
            // Crossfade any existing active BGM track out smoothly over the same window
            if let Some(mut prev) = guard.bgm[idx].take() {
                if !prev.finished {
                    prev.start_fade(None, 0.0, fade_in_ms, true);
                    guard.fading_out_bgm.push(prev);
                }
            }
            next.start_fade(Some(0.0), 1.0, fade_in_ms, false);
        }
        guard.bgm[idx] = Some(next);
        Ok(())
    }

    fn stop_bgm(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if let Ok(mut guard) = self.inner.lock() {
            guard.bgm[idx] = None;
        }
    }

    fn stop_bgm_faded(&mut self, channel: u8, fade_out_ms: u32) {
        if fade_out_ms == 0 {
            self.stop_bgm(channel);
            return;
        }
        let idx = usize::from(channel.min(1));
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(ref mut ch) = guard.bgm[idx] {
                ch.start_fade(None, 0.0, fade_out_ms, true);
            }
        }
    }

    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        guard.se.retain(|c| !c.finished);
        guard
            .se
            .push(TrackChannel::new(decoded, volume.clamp(0.0, 1.5), false));
        Ok(())
    }

    fn stop_all_se(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.se.clear();
        }
    }

    fn stop_all_se_faded(&mut self, fade_out_ms: u32) {
        if fade_out_ms == 0 {
            self.stop_all_se();
            return;
        }
        if let Ok(mut guard) = self.inner.lock() {
            for se in &mut guard.se {
                se.start_fade(None, 0.0, fade_out_ms, true);
            }
        }
    }

    fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        self.play_voice_with_volume(decoded, 1.0)
    }

    fn play_voice_with_volume(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        guard.voice = Some(TrackChannel::new(decoded, volume.clamp(0.0, 1.5), false));
        self.voice_playing.store(true, Ordering::Relaxed);
        Ok(())
    }

    fn stop_voice(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.voice = None;
        }
        self.voice_playing.store(false, Ordering::Relaxed);
        self.voice_rms_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
    }

    fn stop_vn_all(&mut self) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.bgm = [None, None];
            guard.fading_out_bgm.clear();
            guard.se.clear();
            guard.voice = None;
        }
        self.voice_playing.store(false, Ordering::Relaxed);
        self.voice_rms_bits
            .store(0.0f32.to_bits(), Ordering::Relaxed);
    }

    fn tick_audio(&mut self, dt_seconds: f32) {
        if self.paused.load(Ordering::Relaxed) || dt_seconds <= 0.0 {
            return;
        }
        let Ok(mut guard) = self.inner.lock() else {
            return;
        };
        for bgm in &mut guard.bgm {
            if let Some(ch) = bgm.as_mut() {
                ch.advance_fade(dt_seconds);
            }
            if bgm.as_ref().is_some_and(|c| c.finished) {
                *bgm = None;
            }
        }
        for bgm in &mut guard.fading_out_bgm {
            bgm.advance_fade(dt_seconds);
        }
        guard.fading_out_bgm.retain(|c| !c.finished);

        for se in &mut guard.se {
            se.advance_fade(dt_seconds);
        }
        guard.se.retain(|c| !c.finished);

        if let Some(ref mut v) = guard.voice {
            v.advance_fade(dt_seconds);
        }
        if guard.voice.as_ref().is_some_and(|c| c.finished) {
            guard.voice = None;
            self.voice_playing.store(false, Ordering::Relaxed);
            self.voice_rms_bits
                .store(0.0f32.to_bits(), Ordering::Relaxed);
        }
    }

    fn current_voice_rms(&self) -> f32 {
        f32::from_bits(self.voice_rms_bits.load(Ordering::Relaxed))
    }

    fn is_voice_playing(&self) -> bool {
        self.voice_playing.load(Ordering::Relaxed)
    }

    fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        if let Ok(mut guard) = self.inner.lock() {
            guard.master_volume = master.clamp(0.0, 1.0);
            guard.bgm_volume = bgm.clamp(0.0, 1.0);
            guard.se_volume = se.clamp(0.0, 1.0);
            guard.voice_volume = voice.clamp(0.0, 1.0);
        }
    }

    fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        let idx = usize::from(channel.min(1));
        if let Ok(mut guard) = self.inner.lock() {
            guard.bgm_loop_flags[idx] = looping;
            if let Some(ref mut ch) = guard.bgm[idx] {
                ch.loop_enabled = looping;
            }
        }
    }

    fn is_bgm_looping(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.inner
            .lock()
            .map(|g| g.bgm_loop_flags[idx])
            .unwrap_or(true)
    }

    fn is_bgm_playing(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.bgm[idx].as_ref().map(|c| !c.finished && !c.paused))
            .unwrap_or(false)
    }

    fn is_bgm_paused(&self, channel: u8) -> bool {
        let idx = usize::from(channel.min(1));
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.bgm[idx].as_ref().map(|c| !c.finished && c.paused))
            .unwrap_or(false)
    }

    fn toggle_bgm_pause(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(ref mut ch) = guard.bgm[idx] {
                ch.paused = !ch.paused;
            }
        }
    }

    fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        let idx = usize::from(channel.min(1));
        let guard = self.inner.lock().ok()?;
        let ch = guard.bgm[idx].as_ref()?;
        Some((ch.elapsed_seconds(), ch.duration_seconds()))
    }
}

/// Platform audio bridge wiring [`AndroidAudioMixer`] to Android NDK **AAudio** on Android
/// (and acting as a clean testable software mixer on non-Android host targets).
pub struct AndroidAudioBridge {
    mixer: AndroidAudioMixer,
    #[cfg(target_os = "android")]
    stream: Option<ndk::audio::AudioStream>,
}

impl Default for AndroidAudioBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidAudioBridge {
    pub fn new() -> Self {
        #[allow(unused_mut)]
        let mut bridge = Self {
            mixer: AndroidAudioMixer::new(DEFAULT_OUTPUT_RATE),
            #[cfg(target_os = "android")]
            stream: None,
        };
        #[cfg(target_os = "android")]
        bridge.start_aaudio();
        bridge
    }

    pub fn mixer(&self) -> &AndroidAudioMixer {
        &self.mixer
    }

    pub fn pause(&mut self) {
        self.mixer.set_paused(true);
        #[cfg(target_os = "android")]
        if let Some(ref stream) = self.stream {
            let _ = stream.request_pause();
        }
    }

    pub fn resume(&mut self) {
        self.mixer.set_paused(false);
        #[cfg(target_os = "android")]
        {
            if self.stream.is_none() {
                self.start_aaudio();
            }
            if let Some(ref stream) = self.stream {
                let _ = stream.request_start();
            }
        }
    }

    pub fn is_paused(&self) -> bool {
        self.mixer.is_paused()
    }

    #[cfg(target_os = "android")]
    fn start_aaudio(&mut self) {
        use ndk::audio::{
            AudioCallbackResult, AudioDirection, AudioFormat, AudioPerformanceMode,
            AudioSharingMode, AudioStreamBuilder,
        };

        let mixer = self.mixer.clone();
        let Ok(builder) = AudioStreamBuilder::new() else {
            return;
        };
        let builder = builder
            .direction(AudioDirection::Output)
            .sharing_mode(AudioSharingMode::Shared)
            .performance_mode(AudioPerformanceMode::LowLatency)
            .format(AudioFormat::PCM_Float)
            .channel_count(2)
            .sample_rate(DEFAULT_OUTPUT_RATE as i32)
            .data_callback(Box::new(move |_stream, audio_data, num_frames| {
                let samples = (num_frames.max(0) as usize) * 2;
                let slice =
                    unsafe { std::slice::from_raw_parts_mut(audio_data.cast::<f32>(), samples) };
                mixer.mix_interleaved_f32(slice);
                AudioCallbackResult::Continue
            }));

        if let Ok(stream) = builder.open_stream() {
            let actual_rate = stream.sample_rate();
            if actual_rate > 0 {
                self.mixer.set_output_sample_rate(actual_rate as u32);
            }
            let _ = stream.request_start();
            self.stream = Some(stream);
        }
    }
}

impl AudioOutputBackend for AndroidAudioBridge {
    fn play_bgm(&mut self, channel: u8, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        self.mixer.play_bgm(channel, decoded, volume)
    }

    fn play_bgm_faded(
        &mut self,
        channel: u8,
        decoded: DecodedAudio,
        volume: f32,
        fade_in_ms: u32,
    ) -> Result<(), String> {
        self.mixer
            .play_bgm_faded(channel, decoded, volume, fade_in_ms)
    }

    fn stop_bgm(&mut self, channel: u8) {
        self.mixer.stop_bgm(channel);
    }

    fn stop_bgm_faded(&mut self, channel: u8, fade_out_ms: u32) {
        self.mixer.stop_bgm_faded(channel, fade_out_ms);
    }

    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        self.mixer.play_se(decoded, volume)
    }

    fn stop_all_se(&mut self) {
        self.mixer.stop_all_se();
    }

    fn stop_all_se_faded(&mut self, fade_out_ms: u32) {
        self.mixer.stop_all_se_faded(fade_out_ms);
    }

    fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        self.mixer.play_voice(decoded)
    }

    fn play_voice_with_volume(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        self.mixer.play_voice_with_volume(decoded, volume)
    }

    fn stop_voice(&mut self) {
        self.mixer.stop_voice();
    }

    fn stop_vn_all(&mut self) {
        self.mixer.stop_vn_all();
    }

    fn tick_audio(&mut self, dt_seconds: f32) {
        self.mixer.tick_audio(dt_seconds);
    }

    fn current_voice_rms(&self) -> f32 {
        self.mixer.current_voice_rms()
    }

    fn is_voice_playing(&self) -> bool {
        self.mixer.is_voice_playing()
    }

    fn set_channel_volumes(&mut self, master: f32, bgm: f32, se: f32, voice: f32) {
        self.mixer.set_channel_volumes(master, bgm, se, voice);
    }

    fn set_bgm_looping(&mut self, channel: u8, looping: bool) {
        self.mixer.set_bgm_looping(channel, looping);
    }

    fn is_bgm_looping(&self, channel: u8) -> bool {
        self.mixer.is_bgm_looping(channel)
    }

    fn is_bgm_playing(&self, channel: u8) -> bool {
        self.mixer.is_bgm_playing(channel)
    }

    fn is_bgm_paused(&self, channel: u8) -> bool {
        self.mixer.is_bgm_paused(channel)
    }

    fn toggle_bgm_pause(&mut self, channel: u8) {
        self.mixer.toggle_bgm_pause(channel);
    }

    fn bgm_playback_progress(&self, channel: u8) -> Option<(f64, f64)> {
        self.mixer.bgm_playback_progress(channel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_audio::{AudioCodec, AudioInfo};

    fn synthetic_audio(
        samples: Vec<i16>,
        sample_rate: u32,
        channels: u16,
        lp: Option<LoopPoints>,
    ) -> DecodedAudio {
        let total_samples = (samples.len() / usize::from(channels)) as u64;
        DecodedAudio {
            info: AudioInfo {
                codec: AudioCodec::Adx,
                sample_rate,
                channels,
                total_samples,
                loop_points: lp,
                encrypted: false,
                encryption_type: 0,
            },
            samples,
        }
    }

    #[test]
    fn mixes_bgm_se_voice_with_live_rms_and_pause_silence() {
        let mut bridge = AndroidAudioBridge::new();

        // Play looping BGM + Voice clip
        let bgm = synthetic_audio(
            vec![4000i16; 8],
            44_100,
            1,
            Some(LoopPoints {
                start_sample: 2,
                end_sample: 6,
            }),
        );
        let voice = synthetic_audio(vec![16384i16; 64], 44_100, 1, None);
        bridge.play_bgm(0, bgm, 0.5).unwrap();
        bridge.play_voice(voice).unwrap();
        assert!(bridge.is_voice_playing());

        let mut buf = vec![0.0f32; 32]; // 16 stereo frames
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf.iter().all(|&s| s > 0.1));
        assert!(bridge.current_voice_rms() > 0.4);

        // Pausing outputs silence and zeros lip-sync RMS
        bridge.pause();
        assert!(bridge.is_paused());
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf.iter().all(|&s| s == 0.0));
        assert_eq!(bridge.current_voice_rms(), 0.0);

        // Resuming continues cleanly
        bridge.resume();
        assert!(!bridge.is_paused());
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf.iter().any(|&s| s > 0.1));
    }

    #[test]
    fn linear_interpolation_smooths_fractional_resampling() {
        let audio = synthetic_audio(vec![0i16, 10_000, 20_000, 30_000], 22_050, 1, None);
        let mut ch = TrackChannel::new(audio, 1.0, false);
        let (l0, _) = ch.sample_stereo(44_100).unwrap();
        let (l1, _) = ch.sample_stereo(44_100).unwrap();
        assert!(l0.abs() < 1e-5);
        // At frame_pos = 0.5, linear interpolation produces midpoint ~5000 / 32768
        let expected = 5_000.0 / 32_768.0;
        assert!(
            (l1 - expected).abs() < 1e-3,
            "got {l1}, expected {expected}"
        );
    }

    #[test]
    fn supports_bgm_fade_in_crossfade_fade_out_se_fade_and_voice_volume() {
        let mut bridge = AndroidAudioBridge::new();
        let bgm1 = synthetic_audio(vec![16_384i16; 128], 44_100, 1, None);
        bridge.play_bgm_faded(0, bgm1, 1.0, 1_000).unwrap();

        let mut buf = vec![0.0f32; 4];
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf[0].abs() < 1e-5, "fade-in must start at silence");

        // Halfway through 1000ms fade-in
        bridge.tick_audio(0.5);
        bridge.mixer().mix_interleaved_f32(&mut buf);
        let mid_gain = buf[0];
        assert!(mid_gain > 0.1 && mid_gain < 0.35, "mid fade={mid_gain}");

        // Crossfade into bgm2 (negative amplitude distinguishes incoming track from outgoing)
        let bgm2 = synthetic_audio(vec![-16_384i16; 128], 44_100, 1, None);
        bridge.play_bgm_faded(0, bgm2, 1.0, 1_000).unwrap();
        bridge.tick_audio(1.0); // finishes crossfade, old track reaped
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(
            buf[0] < -0.25,
            "crossfade target should dominate: {}",
            buf[0]
        );

        // Fade out BGM completely
        bridge.stop_bgm_faded(0, 500);
        assert!(bridge.is_bgm_playing(0));
        bridge.tick_audio(0.5);
        assert!(!bridge.is_bgm_playing(0));

        // SE fade-out
        let se = synthetic_audio(vec![16_384i16; 128], 44_100, 1, None);
        bridge.play_se(se, 1.0).unwrap();
        bridge.stop_all_se_faded(200);
        bridge.tick_audio(0.1);
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf[0] > 0.05);
        bridge.tick_audio(0.2);
        bridge.mixer().mix_interleaved_f32(&mut buf);
        assert!(buf[0].abs() < 1e-5);

        // Per-clip voice volume scaling
        let voice = synthetic_audio(vec![16_384i16; 64], 44_100, 1, None);
        bridge.play_voice_with_volume(voice, 0.25).unwrap();
        bridge.mixer().mix_interleaved_f32(&mut buf);
        let scaled_rms = bridge.current_voice_rms();
        assert!(scaled_rms > 0.1 && scaled_rms < 0.16, "rms={scaled_rms}");
    }
}
