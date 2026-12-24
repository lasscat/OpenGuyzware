use std::collections::HashMap;
use std::io::Read;
use std::sync::Arc;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Live2dError, Result};

/// Single parameter keyframe track inside a Live2D 1.x `.mtn` ASCII motion file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MotionCurve {
    pub param_id: String,
    pub values: Vec<f32>,
    pub fade_in_ms: Option<u32>,
    pub fade_out_ms: Option<u32>,
}

impl MotionCurve {
    /// Samples this curve at `time_secs` using linear sub-frame interpolation at `fps`.
    pub fn sample(&self, time_secs: f32, fps: f32, looping: bool) -> f32 {
        if self.values.is_empty() {
            return 0.0;
        }
        if self.values.len() == 1 || fps <= 0.0 {
            return self.values[0];
        }
        let max_idx = self.values.len() - 1;
        let frame_f = (time_secs.max(0.0) * fps).max(0.0);
        let pos = if looping {
            let span = self.values.len() as f32;
            frame_f.rem_euclid(span)
        } else {
            frame_f.min(max_idx as f32)
        };
        let i0 = (pos.floor() as usize).min(max_idx);
        let frac = pos - (i0 as f32);
        let i1 = if i0 + 1 < self.values.len() {
            i0 + 1
        } else if looping {
            0
        } else {
            max_idx
        };
        let v0 = self.values[i0];
        let v1 = self.values[i1];
        v0 + (v1 - v0) * frac
    }
}

/// Parsed Live2D 1.x `.mtn` ASCII motion curve clip.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MotionClip {
    pub fps: f32,
    pub fade_in_ms: u32,
    pub fade_out_ms: u32,
    pub curves: Vec<MotionCurve>,
    pub max_frames: usize,
}

impl MotionClip {
    /// Parses a `.mtn` motion file (raw ASCII/UTF-8 or gzip-compressed).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let owned;
        let bytes: &[u8] = if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
            let mut dec = GzDecoder::new(data);
            let mut buf = Vec::new();
            dec.read_to_end(&mut buf)?;
            owned = buf;
            &owned
        } else {
            data
        };

        let text_owned;
        let text: &str = match std::str::from_utf8(bytes) {
            Ok(s) => s,
            Err(utf8_err) => {
                // Legacy Japanese Live2D 1.x `.mtn` exports can carry Shift-JIS bytes
                // (e.g., Haganai `CG040_mtn02.mtn`: `VISIBLE:PARTS_HOHO_\x82\x83=1`).
                let (decoded, _, had_errors) = encoding_rs::SHIFT_JIS.decode(bytes);
                if had_errors {
                    return Err(Live2dError::InvalidMotion(format!(
                        "invalid UTF-8 ({utf8_err}) and invalid Shift-JIS"
                    )));
                }
                text_owned = decoded.into_owned();
                &text_owned
            }
        };

        let mut fps: f32 = 30.0;
        let mut fade_in_ms: u32 = 500;
        let mut fade_out_ms: u32 = 500;
        let mut per_param_fade_in: HashMap<String, u32> = HashMap::new();
        let mut per_param_fade_out: HashMap<String, u32> = HashMap::new();
        let mut curves: Vec<MotionCurve> = Vec::new();
        let mut max_frames: usize = 0;

        for (line_no, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim().trim_start_matches('\u{FEFF}');
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((raw_key, raw_val)) = line.split_once('=') else {
                continue;
            };
            let key = raw_key.trim();
            let val = raw_val.trim();

            if let Some(directive) = key.strip_prefix('$') {
                let dlow = directive.to_ascii_lowercase();
                if dlow == "fps" {
                    let parsed = val.parse::<f32>().map_err(|_| {
                        Live2dError::InvalidMotion(format!(
                            "line {}: invalid $fps value {val:?}",
                            line_no + 1
                        ))
                    })?;
                    if !parsed.is_finite() || parsed <= 0.0 {
                        return Err(Live2dError::InvalidMotion(format!(
                            "line {}: non-positive $fps {parsed}",
                            line_no + 1
                        )));
                    }
                    fps = parsed;
                } else if dlow == "fadein" {
                    if let Ok(ms) = val.parse::<u32>() {
                        fade_in_ms = ms;
                    }
                } else if dlow == "fadeout" {
                    if let Ok(ms) = val.parse::<u32>() {
                        fade_out_ms = ms;
                    }
                } else if let Some(param) = directive
                    .strip_prefix("fadein:")
                    .or_else(|| directive.strip_prefix("FADEIN:"))
                {
                    if let Ok(ms) = val.parse::<u32>() {
                        per_param_fade_in.insert(param.trim().to_string(), ms);
                    }
                } else if let Some(param) = directive
                    .strip_prefix("fadeout:")
                    .or_else(|| directive.strip_prefix("FADEOUT:"))
                {
                    if let Ok(ms) = val.parse::<u32>() {
                        per_param_fade_out.insert(param.trim().to_string(), ms);
                    }
                }
                continue;
            }

            if key.is_empty() {
                continue;
            }

            let mut values = Vec::new();
            for token in val.split(',') {
                let tok = token.trim();
                if tok.is_empty() {
                    continue;
                }
                let f = tok.parse::<f32>().map_err(|_| {
                    Live2dError::InvalidMotion(format!(
                        "line {}: invalid float {tok:?} for parameter {key:?}",
                        line_no + 1
                    ))
                })?;
                if !f.is_finite() {
                    return Err(Live2dError::InvalidMotion(format!(
                        "line {}: non-finite float for parameter {key:?}",
                        line_no + 1
                    )));
                }
                values.push(f);
            }
            if !values.is_empty() {
                max_frames = max_frames.max(values.len());
                curves.push(MotionCurve {
                    param_id: key.to_string(),
                    values,
                    fade_in_ms: None,
                    fade_out_ms: None,
                });
            }
        }

        if curves.is_empty() {
            return Err(Live2dError::InvalidMotion(
                "motion file contains no parameter curves".into(),
            ));
        }

        for curve in &mut curves {
            curve.fade_in_ms = per_param_fade_in.get(&curve.param_id).copied();
            curve.fade_out_ms = per_param_fade_out.get(&curve.param_id).copied();
        }

        Ok(Self {
            fps,
            fade_in_ms,
            fade_out_ms,
            curves,
            max_frames,
        })
    }

    /// Total duration of this motion clip in seconds.
    pub fn duration_secs(&self) -> f32 {
        if self.max_frames <= 1 || self.fps <= 0.0 {
            0.0
        } else {
            (self.max_frames - 1) as f32 / self.fps
        }
    }

    /// Looks up a curve by exact parameter ID.
    pub fn curve(&self, param_id: &str) -> Option<&MotionCurve> {
        self.curves.iter().find(|c| c.param_id == param_id)
    }

    /// Samples all parameter curves at `time_secs` into `(param_id, value)` pairs.
    pub fn sample_all(&self, time_secs: f32, looping: bool) -> Vec<(&str, f32)> {
        self.curves
            .iter()
            .map(|c| (c.param_id.as_str(), c.sample(time_secs, self.fps, looping)))
            .collect()
    }
}

#[derive(Debug, Clone)]
struct ActiveMotion {
    clip: Arc<MotionClip>,
    elapsed_secs: f32,
    looping: bool,
    fade_in_secs: f32,
    fade_out_secs: f32,
}

/// Manages Live2D `.mtn` motion playback, looping idle fallback, and smooth cross-fade blending.
#[derive(Debug, Clone, Default)]
pub struct MotionPlayer {
    idle: Option<Arc<MotionClip>>,
    idle_elapsed: f32,
    active: Option<ActiveMotion>,
    crossfade_from: HashMap<String, f32>,
    crossfade_elapsed: f32,
    crossfade_duration: f32,
}

impl MotionPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    /// Sets the looping background idle motion played when no one-shot motion is active.
    pub fn set_idle_motion(&mut self, clip: Arc<MotionClip>) {
        self.idle = Some(clip);
        self.idle_elapsed = 0.0;
    }

    pub fn idle_motion(&self) -> Option<&Arc<MotionClip>> {
        self.idle.as_ref()
    }

    pub fn active_motion(&self) -> Option<&Arc<MotionClip>> {
        self.active.as_ref().map(|a| &a.clip)
    }

    pub fn is_playing_active(&self) -> bool {
        self.active.is_some()
    }

    pub fn active_elapsed_secs(&self) -> f32 {
        self.active
            .as_ref()
            .map_or(self.idle_elapsed, |a| a.elapsed_secs)
    }

    /// Starts playing `clip` with smooth cross-fading from the current parameter snapshot.
    pub fn play_motion(
        &mut self,
        clip: Arc<MotionClip>,
        looping: bool,
        current_snapshot: HashMap<String, f32>,
        fade_in_override_ms: Option<u32>,
    ) {
        let fade_in_ms = fade_in_override_ms.unwrap_or(clip.fade_in_ms).min(1500);
        let fade_in_secs = fade_in_ms as f32 / 1000.0;
        let fade_out_secs = (clip.fade_out_ms.min(1000)) as f32 / 1000.0;

        self.crossfade_from = current_snapshot;
        self.crossfade_elapsed = 0.0;
        self.crossfade_duration = fade_in_secs.max(0.05);

        self.active = Some(ActiveMotion {
            clip,
            elapsed_secs: 0.0,
            looping,
            fade_in_secs,
            fade_out_secs,
        });
    }

    /// Stops any active one-shot motion (cross-fading smoothly back to the idle motion if set).
    pub fn stop_active(&mut self, current_snapshot: HashMap<String, f32>, fade_secs: f32) {
        if self.active.take().is_some() {
            self.crossfade_from = current_snapshot;
            self.crossfade_elapsed = 0.0;
            self.crossfade_duration = fade_secs.max(0.0);
        }
    }

    /// Advances playback clocks by `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        if self.idle.is_some() {
            self.idle_elapsed += dt;
        }
        if self.crossfade_duration > 0.0 {
            self.crossfade_elapsed += dt;
            if self.crossfade_elapsed >= self.crossfade_duration {
                self.crossfade_duration = 0.0;
                self.crossfade_from.clear();
            }
        }
        let mut finished_snapshot = None;
        if let Some(ref mut act) = self.active {
            act.elapsed_secs += dt;
            let dur = act.clip.duration_secs();
            if !act.looping && dur > 0.0 && act.elapsed_secs >= dur + act.fade_out_secs * 0.25 {
                let snap: HashMap<String, f32> = act
                    .clip
                    .sample_all(dur, false)
                    .into_iter()
                    .map(|(k, v)| (k.to_string(), v))
                    .collect();
                finished_snapshot = Some((snap, act.fade_out_secs.max(0.2)));
            }
        }
        if let Some((snap, fade_out)) = finished_snapshot {
            self.active = None;
            self.crossfade_from = snap;
            self.crossfade_elapsed = 0.0;
            self.crossfade_duration = fade_out;
        }
    }

    /// Evaluates active / idle motion curves and blends them into `param_values` via `param_index_fn`.
    /// Returns a list of parameter indices that were explicitly driven by a motion curve this frame.
    pub fn apply<F>(&self, param_values: &mut [f32], mut param_index_fn: F) -> Vec<usize>
    where
        F: FnMut(&str) -> Option<usize>,
    {
        let mut driven = Vec::new();
        let blend_t = if self.crossfade_duration > 0.0 {
            smooth_ease((self.crossfade_elapsed / self.crossfade_duration).clamp(0.0, 1.0))
        } else {
            1.0
        };

        // 1. Base layer: idle motion (looping)
        if let Some(ref idle) = self.idle {
            for curve in &idle.curves {
                if let Some(idx) = param_index_fn(&curve.param_id) {
                    let target = curve.sample(self.idle_elapsed, idle.fps, true);
                    let blended = if blend_t < 1.0 && self.active.is_none() {
                        let prev = self
                            .crossfade_from
                            .get(&curve.param_id)
                            .copied()
                            .unwrap_or(param_values[idx]);
                        prev + (target - prev) * blend_t
                    } else {
                        target
                    };
                    param_values[idx] = blended;
                    driven.push(idx);
                }
            }
        }

        // 2. Active motion layer (cross-fades over idle / previous pose)
        if let Some(ref act) = self.active {
            let dur = act.clip.duration_secs();
            let fade_in_w = if act.fade_in_secs > 0.0 {
                smooth_ease((act.elapsed_secs / act.fade_in_secs).clamp(0.0, 1.0))
            } else {
                1.0
            };
            let fade_out_w = if !act.looping && act.fade_out_secs > 0.0 && dur > act.fade_out_secs {
                let rem = (dur - act.elapsed_secs).max(0.0);
                if rem < act.fade_out_secs {
                    smooth_ease((rem / act.fade_out_secs).clamp(0.0, 1.0))
                } else {
                    1.0
                }
            } else {
                1.0
            };
            let weight = (fade_in_w * fade_out_w).clamp(0.0, 1.0);

            for curve in &act.clip.curves {
                if let Some(idx) = param_index_fn(&curve.param_id) {
                    let target = curve.sample(act.elapsed_secs, act.clip.fps, act.looping);
                    let base = if blend_t < 1.0 {
                        self.crossfade_from
                            .get(&curve.param_id)
                            .copied()
                            .unwrap_or(param_values[idx])
                    } else {
                        param_values[idx]
                    };
                    let w = if self.idle.is_some() { weight } else { blend_t };
                    param_values[idx] = base + (target - base) * w;
                    if !driven.contains(&idx) {
                        driven.push(idx);
                    }
                }
            }
        }

        driven
    }
}

fn smooth_ease(t: f32) -> f32 {
    0.5 - 0.5 * (std::f32::consts::PI * t).cos()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_mtn_directives_curves_and_blends_smoothly() {
        let mtn_a = b"# Live2D Animator Motion Data\r\n$fps=30\r\n$fadein=200\r\n$fadeout=200\r\nPARAM_ANGLE_X=0,10,20,30\r\nPARAM_EYE_L_OPEN=1\r\n";
        let clip_a = Arc::new(MotionClip::parse(mtn_a).unwrap());
        assert_eq!(clip_a.fps, 30.0);
        assert_eq!(clip_a.fade_in_ms, 200);
        assert_eq!(clip_a.curves.len(), 2);
        assert!((clip_a.duration_secs() - 0.1).abs() < 1e-4);

        // Linear sub-frame interpolation at frame 1.5 -> 15.0
        let c = clip_a.curve("PARAM_ANGLE_X").unwrap();
        assert!((c.sample(1.5 / 30.0, 30.0, false) - 15.0).abs() < 1e-4);

        let mut player = MotionPlayer::new();
        let mut snap = HashMap::new();
        snap.insert("PARAM_ANGLE_X".to_string(), 0.0);
        player.play_motion(Arc::clone(&clip_a), true, snap, Some(200));

        let mut params = [0.0f32, 1.0];
        player.update(0.1); // halfway through 200ms fade-in
        let driven = player.apply(&mut params, |id| match id {
            "PARAM_ANGLE_X" => Some(0),
            "PARAM_EYE_L_OPEN" => Some(1),
            _ => None,
        });
        assert!(driven.len() == 2);
        assert!(params[0] > 0.0);
    }

    #[test]
    fn parses_shift_jis_non_utf8_mtn_and_still_validates_numbers() {
        // Mirrors Haganai CG040_mtn02.mtn line 79: `VISIBLE:PARTS_HOHO_\x82\x83=1`
        let sjis_mtn = b"# Live2D Animator Motion Data\r\n$fps=30\r\nVISIBLE:PARTS_HOHO_\x82\x83=1\r\nPARAM_ANGLE_X=0,1.5,3.0\r\n";
        let clip = MotionClip::parse(sjis_mtn).unwrap();
        assert_eq!(clip.curves.len(), 2);
        assert_eq!(clip.curves[0].param_id, "VISIBLE:PARTS_HOHO_\u{FF43}");
        assert_eq!(clip.curves[0].values, vec![1.0]);
        assert_eq!(clip.curves[1].values, vec![0.0, 1.5, 3.0]);

        // Bad numeric value still rejected even with Shift-JIS text
        let bad_num = b"$fps=30\r\nVISIBLE:PARTS_HOHO_\x82\x83=1\r\nPARAM_ANGLE_X=0,nope,3.0\r\n";
        assert!(MotionClip::parse(bad_num).is_err());

        // Invalid UTF-8 + invalid Shift-JIS rejected
        assert!(MotionClip::parse(b"\xFF\xFE\xFF").is_err());
    }
}
