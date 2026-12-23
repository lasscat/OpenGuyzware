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
    /// Fractional source frame cursor for clean resampling to device output rate.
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
            frame_pos: 0.0,
            finished: false,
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

    fn sample_stereo(&mut self, output_rate: u32) -> Option<(f32, f32)> {
        if self.paused {
            return Some((0.0, 0.0));
        }
        let total = self.total_frames();
        if self.finished || total == 0 {
            self.finished = true;
            return None;
        }

        if self.loop_enabled {
            if let Some(lp) = self.loop_points {
                let end = (lp.end_sample as usize).min(total);
                let start = (lp.start_sample as usize).min(end);
                if end > start && self.frame_pos >= end as f64 {
                    self.frame_pos = start as f64 + (self.frame_pos - end as f64);
                }
            } else if self.frame_pos >= total as f64 {
                self.frame_pos = 0.0;
            }
        }

        let idx = self.frame_pos as usize;
        if idx >= total {
            self.finished = true;
            return None;
        }

        let base = idx * self.channels;
        let l = f32::from(self.samples[base]) / 32768.0 * self.volume;
        let r = if self.channels >= 2 && base + 1 < self.samples.len() {
            f32::from(self.samples[base + 1]) / 32768.0 * self.volume
        } else {
            l
        };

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
    se: Vec<TrackChannel>,
    voice: Option<TrackChannel>,
}

/// Multi-channel pure-Rust PCM software mixer (2 looping BGM channels + concurrent SE + Voice
/// with live RMS lip-sync tap) driving Android NDK AAudio callbacks and host unit tests.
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
        let idx = usize::from(channel.min(1));
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        let looping = guard.bgm_loop_flags[idx];
        guard.bgm[idx] = Some(TrackChannel::new(decoded, volume.clamp(0.0, 1.5), looping));
        Ok(())
    }

    fn stop_bgm(&mut self, channel: u8) {
        let idx = usize::from(channel.min(1));
        if let Ok(mut guard) = self.inner.lock() {
            guard.bgm[idx] = None;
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

    fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        let mut guard = self.inner.lock().map_err(|e| e.to_string())?;
        guard.voice = Some(TrackChannel::new(decoded, 1.0, false));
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
        self.stop_bgm(0);
        self.stop_bgm(1);
        self.stop_all_se();
        self.stop_voice();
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

    fn stop_bgm(&mut self, channel: u8) {
        self.mixer.stop_bgm(channel);
    }

    fn play_se(&mut self, decoded: DecodedAudio, volume: f32) -> Result<(), String> {
        self.mixer.play_se(decoded, volume)
    }

    fn stop_all_se(&mut self) {
        self.mixer.stop_all_se();
    }

    fn play_voice(&mut self, decoded: DecodedAudio) -> Result<(), String> {
        self.mixer.play_voice(decoded)
    }

    fn stop_voice(&mut self) {
        self.mixer.stop_voice();
    }

    fn stop_vn_all(&mut self) {
        self.mixer.stop_vn_all();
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

    fn synthetic_audio(samples: Vec<i16>, channels: u16, lp: Option<LoopPoints>) -> DecodedAudio {
        let total_samples = (samples.len() / usize::from(channels)) as u64;
        DecodedAudio {
            info: AudioInfo {
                codec: AudioCodec::Adx,
                sample_rate: 44_100,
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
            1,
            Some(LoopPoints {
                start_sample: 2,
                end_sample: 6,
            }),
        );
        let voice = synthetic_audio(vec![16384i16; 64], 1, None);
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
}
