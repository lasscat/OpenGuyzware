use std::collections::HashMap;
use std::sync::Arc;

use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const FMOT_MAGIC: &[u8; 4] = b"FMOT";
/// Standard playback rate of Guyzware `.fmot` clips on PSP (30 frames per second).
pub const FMOT_FPS: f32 = 30.0;

/// Animation transform channel targeted by an `.fmot` track.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub enum FmotChannel {
    PosX,
    PosY,
    PosZ,
    RotX,
    RotY,
    RotZ,
    ScaleX,
    ScaleY,
    ScaleZ,
    Other(u8),
}

impl FmotChannel {
    pub fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::PosX,
            1 => Self::PosY,
            2 => Self::PosZ,
            3 => Self::RotX,
            4 => Self::RotY,
            5 => Self::RotZ,
            6 => Self::ScaleX,
            7 => Self::ScaleY,
            8 => Self::ScaleZ,
            other => Self::Other(other),
        }
    }

    /// Converts raw fixed-point `i16` keyframe value to floating-point units:
    /// - Position (`0..=2`): `val / 1000.0` (world units)
    /// - Rotation (`3..=5`): `val / 100.0` (degrees)
    /// - Scale (`6..=8`): `val / 100.0` (multiplier)
    pub fn decode_value(self, raw: i16) -> f32 {
        match self {
            Self::PosX | Self::PosY | Self::PosZ => f32::from(raw) / 1000.0,
            Self::RotX | Self::RotY | Self::RotZ => f32::from(raw) / 100.0,
            Self::ScaleX | Self::ScaleY | Self::ScaleZ => f32::from(raw) / 100.0,
            Self::Other(_) => f32::from(raw) / 100.0,
        }
    }
}

/// Single keyframe in an `.fmot` track (`6` bytes on disk).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FmotKeyframe {
    pub frame: u16,
    pub raw_value: i16,
    pub raw_tangent: i16,
    /// Decoded floating-point value (world units for Pos, degrees for Rot, multiplier for Scale).
    pub value: f32,
}

/// Single scalar animation curve on a bone/node.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FmotTrack {
    pub channel: FmotChannel,
    pub keyframes: Vec<FmotKeyframe>,
}

impl FmotTrack {
    /// Evaluates this track at fractional frame `frame` via piecewise Hermite/linear interpolation.
    pub fn sample(&self, frame: f32) -> f32 {
        let Some(first) = self.keyframes.first() else {
            return 0.0;
        };
        if self.keyframes.len() == 1 || frame <= f32::from(first.frame) {
            return first.value;
        }
        let last = self.keyframes.last().unwrap();
        if frame >= f32::from(last.frame) {
            return last.value;
        }

        // Binary search for enclosing keyframe pair
        let idx = self
            .keyframes
            .partition_point(|k| f32::from(k.frame) <= frame)
            .saturating_sub(1);
        let k0 = &self.keyframes[idx];
        let k1 = &self.keyframes[(idx + 1).min(self.keyframes.len() - 1)];
        let span = f32::from(k1.frame) - f32::from(k0.frame);
        if span <= 1e-5 {
            return k0.value;
        }
        let t = ((frame - f32::from(k0.frame)) / span).clamp(0.0, 1.0);
        // Smoothstep-weighted interpolation when tangents are non-zero, linear otherwise
        if k0.raw_tangent == 0 && k1.raw_tangent == 0 {
            k0.value + (k1.value - k0.value) * t
        } else {
            let t2 = t * t;
            let t3 = t2 * t;
            let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
            let h10 = t3 - 2.0 * t2 + t;
            let h01 = -2.0 * t3 + 3.0 * t2;
            let h11 = t3 - t2;
            let m0 = self.channel.decode_value(k0.raw_tangent) * 0.25;
            let m1 = self.channel.decode_value(k1.raw_tangent) * 0.25;
            h00 * k0.value + h10 * m0 + h01 * k1.value + h11 * m1
        }
    }
}

/// Animated node/bone group inside an `.fmot` clip.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FmotNodeTrack {
    pub node_name: String,
    pub tracks: Vec<FmotTrack>,
}

/// Sampled TRS pose override for a single bone at a point in time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BonePoseSample {
    pub pos: [Option<f32>; 3],
    pub rot_deg: [Option<f32>; 3],
    pub scale: [Option<f32>; 3],
}

/// Parsed `.fmot` skeletal animation clip (1,478/1,478 verified in Toradora).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FmotClip {
    pub version_bytes: [u8; 4],
    pub crc32: u32,
    pub frame_count: u16,
    pub nodes: Vec<FmotNodeTrack>,
    pub total_tracks: usize,
    pub total_keyframes: usize,
}

impl FmotClip {
    /// Parses a raw or gzipped `.fmot` animation clip.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 25 {
            return Err(MotionPortraitError::InvalidFmot(format!(
                "file too short ({} bytes, need >= 25)",
                data.len()
            )));
        }
        if &data[0..4] != FMOT_MAGIC {
            return Err(MotionPortraitError::InvalidFmot(format!(
                "invalid magic {:?}",
                &data[0..4]
            )));
        }

        let version_bytes: [u8; 4] = data[4..8].try_into().unwrap();
        let crc32 = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let frame_count = u16::from_le_bytes(data[16..18].try_into().unwrap());
        let str_len = u16::from_le_bytes(data[18..20].try_into().unwrap()) as usize;
        let node_count = data[20] as usize;
        let track_count = u16::from_le_bytes(data[21..23].try_into().unwrap()) as usize;
        let key_count = u16::from_le_bytes(data[23..25].try_into().unwrap()) as usize;

        let payload_end = 25 + payload_size;
        let trailing = data.len().checked_sub(payload_end).ok_or_else(|| {
            MotionPortraitError::InvalidFmot(format!(
                "payload_size mismatch: header {payload_size}, actual {}",
                data.len().saturating_sub(25)
            ))
        })?;
        // Embedded FMOT blobs inside Gen 2.0b `.funi` bundles carry 0..=3 trailing zero padding bytes.
        if trailing > 3 || !data[payload_end..].iter().all(|&b| b == 0) {
            return Err(MotionPortraitError::InvalidFmot(format!(
                "payload_size mismatch: header {payload_size}, actual {}",
                data.len() - 25
            )));
        }
        let expected = 25 + str_len + node_count * 5 + track_count * 4 + key_count * 6;
        if expected != payload_end {
            return Err(MotionPortraitError::InvalidFmot(format!(
                "computed size {expected} != payload end {payload_end}"
            )));
        }

        let str_tbl = &data[25..25 + str_len];
        let nodes_off = 25 + str_len;
        let tracks_off = nodes_off + node_count * 5;
        let keys_off = tracks_off + track_count * 4;

        let mut nodes = Vec::with_capacity(node_count);
        for ni in 0..node_count {
            let nb = nodes_off + ni * 5;
            let name_off = u16::from_le_bytes(data[nb..nb + 2].try_into().unwrap()) as usize;
            let track_start = u16::from_le_bytes(data[nb + 2..nb + 4].try_into().unwrap()) as usize;
            let tcnt = data[nb + 4] as usize;

            if track_start + tcnt > track_count {
                return Err(MotionPortraitError::InvalidFmot(format!(
                    "node {ni} tracks {track_start}..{} out of range ({track_count})",
                    track_start + tcnt
                )));
            }

            let node_name = read_cstr(str_tbl, name_off)?;
            let mut tracks = Vec::with_capacity(tcnt);
            for ti in track_start..track_start + tcnt {
                let tb = tracks_off + ti * 4;
                let channel = FmotChannel::from_raw(data[tb]);
                let key_start =
                    u16::from_le_bytes(data[tb + 1..tb + 3].try_into().unwrap()) as usize;
                let kcnt = data[tb + 3] as usize;
                if key_start + kcnt > key_count {
                    return Err(MotionPortraitError::InvalidFmot(format!(
                        "track {ti} keys {key_start}..{} out of range ({key_count})",
                        key_start + kcnt
                    )));
                }
                let mut keyframes = Vec::with_capacity(kcnt);
                for ki in key_start..key_start + kcnt {
                    let kb = keys_off + ki * 6;
                    let frame = u16::from_le_bytes(data[kb..kb + 2].try_into().unwrap());
                    let raw_value = i16::from_le_bytes(data[kb + 2..kb + 4].try_into().unwrap());
                    let raw_tangent = i16::from_le_bytes(data[kb + 4..kb + 6].try_into().unwrap());
                    keyframes.push(FmotKeyframe {
                        frame,
                        raw_value,
                        raw_tangent,
                        value: channel.decode_value(raw_value),
                    });
                }
                tracks.push(FmotTrack { channel, keyframes });
            }

            nodes.push(FmotNodeTrack { node_name, tracks });
        }

        Ok(Self {
            version_bytes,
            crc32,
            frame_count,
            nodes,
            total_tracks: track_count,
            total_keyframes: key_count,
        })
    }

    pub fn duration_seconds(&self) -> f32 {
        (f32::from(self.frame_count) / FMOT_FPS).max(1.0 / FMOT_FPS)
    }

    /// Samples all animated bones at `time_secs` (looping when `looping == true`).
    pub fn sample_pose(&self, time_secs: f32, looping: bool) -> HashMap<String, BonePoseSample> {
        let max_f = f32::from(self.frame_count).max(1.0);
        let raw_f = (time_secs.max(0.0)) * FMOT_FPS;
        let frame = if looping {
            raw_f.rem_euclid(max_f)
        } else {
            raw_f.min(max_f)
        };

        let mut out: HashMap<String, BonePoseSample> = HashMap::with_capacity(self.nodes.len());
        for node in &self.nodes {
            let entry = out.entry(node.node_name.clone()).or_default();
            for track in &node.tracks {
                let v = track.sample(frame);
                match track.channel {
                    FmotChannel::PosX => entry.pos[0] = Some(v),
                    FmotChannel::PosY => entry.pos[1] = Some(v),
                    FmotChannel::PosZ => entry.pos[2] = Some(v),
                    FmotChannel::RotX => entry.rot_deg[0] = Some(v),
                    FmotChannel::RotY => entry.rot_deg[1] = Some(v),
                    FmotChannel::RotZ => entry.rot_deg[2] = Some(v),
                    FmotChannel::ScaleX => entry.scale[0] = Some(v),
                    FmotChannel::ScaleY => entry.scale[1] = Some(v),
                    FmotChannel::ScaleZ => entry.scale[2] = Some(v),
                    FmotChannel::Other(_) => {}
                }
            }
        }
        out
    }
}

/// Stateful `.fmot` motion player with smooth cross-fading between clips.
#[derive(Debug, Clone, Default)]
pub struct FmotPlayer {
    active_clip: Option<Arc<FmotClip>>,
    active_time: f32,
    active_looping: bool,
    prev_pose: HashMap<String, BonePoseSample>,
    blend_elapsed: f32,
    blend_duration: f32,
}

impl FmotPlayer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn play(&mut self, clip: Arc<FmotClip>, looping: bool, blend_secs: f32) {
        self.prev_pose = self.sample();
        self.active_clip = Some(clip);
        self.active_time = 0.0;
        self.active_looping = looping;
        self.blend_elapsed = 0.0;
        self.blend_duration = if self.prev_pose.is_empty() {
            0.0
        } else {
            blend_secs.max(0.0)
        };
    }

    pub fn stop(&mut self) {
        self.active_clip = None;
        self.prev_pose.clear();
        self.blend_duration = 0.0;
    }

    pub fn active_clip(&self) -> Option<&Arc<FmotClip>> {
        self.active_clip.as_ref()
    }

    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        if self.active_clip.is_some() {
            self.active_time += dt;
        }
        if self.blend_duration > 0.0 {
            self.blend_elapsed += dt;
            if self.blend_elapsed >= self.blend_duration {
                self.blend_duration = 0.0;
                self.prev_pose.clear();
            }
        }
    }

    pub fn sample(&self) -> HashMap<String, BonePoseSample> {
        let Some(ref clip) = self.active_clip else {
            return HashMap::new();
        };
        let mut curr = clip.sample_pose(self.active_time, self.active_looping);
        if self.blend_duration > 0.0 && !self.prev_pose.is_empty() {
            let alpha = (self.blend_elapsed / self.blend_duration).clamp(0.0, 1.0);
            for (name, prev) in &self.prev_pose {
                let dst = curr.entry(name.clone()).or_default();
                for i in 0..3 {
                    dst.pos[i] = blend_opt(prev.pos[i], dst.pos[i], alpha);
                    dst.rot_deg[i] = blend_opt(prev.rot_deg[i], dst.rot_deg[i], alpha);
                    dst.scale[i] = blend_opt(prev.scale[i], dst.scale[i], alpha);
                }
            }
        }
        curr
    }
}

fn blend_opt(a: Option<f32>, b: Option<f32>, t: f32) -> Option<f32> {
    match (a, b) {
        (Some(va), Some(vb)) => Some(va + (vb - va) * t),
        (Some(va), None) => Some(va * (1.0 - t)),
        (None, Some(vb)) => Some(vb * t),
        (None, None) => None,
    }
}

fn read_cstr(pool: &[u8], offset: usize) -> Result<String> {
    if offset >= pool.len() {
        return Err(MotionPortraitError::InvalidFmot(format!(
            "string offset 0x{offset:x} out of bounds ({})",
            pool.len()
        )));
    }
    let slice = &pool[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

/// Builds a synthetic `.fmot` clip rotating `"Neck"` from 0° to 30° over 30 frames (1s).
pub fn build_synthetic_fmot(node_name: &str, frame_count: u16) -> Vec<u8> {
    let mut str_tbl = Vec::new();
    str_tbl.extend_from_slice(node_name.as_bytes());
    str_tbl.push(0);

    let payload_size = str_tbl.len() + 5 + 4 + 2 * 6;
    let mut out = Vec::with_capacity(25 + payload_size);
    out.extend_from_slice(FMOT_MAGIC);
    out.extend_from_slice(&[0x22, 0x06, 0x07, 0x20]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(payload_size as u32).to_le_bytes());
    out.extend_from_slice(&frame_count.to_le_bytes());
    out.extend_from_slice(&(str_tbl.len() as u16).to_le_bytes());
    out.push(1); // 1 node
    out.extend_from_slice(&1u16.to_le_bytes()); // 1 track
    out.extend_from_slice(&2u16.to_le_bytes()); // 2 keyframes
    out.extend_from_slice(&str_tbl);
    // node (5B)
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.push(1);
    // track (4B): RotY (4), key_start=0, key_count=2
    out.push(4);
    out.extend_from_slice(&0u16.to_le_bytes());
    out.push(2);
    // key 0: frame 0, val 0 (0 deg)
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    // key 1: frame_count, val 3000 (30.0 deg)
    out.extend_from_slice(&frame_count.to_le_bytes());
    out.extend_from_slice(&3000i16.to_le_bytes());
    out.extend_from_slice(&0i16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_samples_synthetic_fmot() {
        let raw = build_synthetic_fmot("Neck", 30);
        let clip = FmotClip::parse(&raw).unwrap();
        assert_eq!(clip.frame_count, 30);
        assert_eq!(clip.nodes.len(), 1);
        let pose = clip.sample_pose(0.5, false);
        let neck = pose.get("Neck").unwrap();
        assert!((neck.rot_deg[1].unwrap() - 15.0).abs() < 0.01);
    }
}
