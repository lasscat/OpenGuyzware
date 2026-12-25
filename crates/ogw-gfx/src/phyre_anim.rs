//! Sony PhyreEngine `.ags.phyre` (`PHYR` `GCM\0`) skeletal animation parser and evaluator.
//!
//! Supports `PAnimationSet`, `PAnimationClip` (clip names decoded strictly via `array_fixups`),
//! `PAnimationChannelTarget`, `PAnimationChannel`, `PAnimationConstantChannel`,
//! `PAnimationChannelTimes`, and `PAnimationSlotListIndex` with SIMD `+4` float padding stripping,
//! LSB-first `m_keyType` bitmap decoding, linear `vec3` interpolation, shortest-arc `xyzw`
//! quaternion slerp, looping/clamping, cross-fade blending, and partial/overlay pose layering.

use crate::gim::{GfxError, Result};
use crate::phyre_common::{
    decode_array_fixups, parse_phyr_container, read_cstr_at, read_f32_be, read_i32_be, read_u32_be,
    read_uleb128, vec3_lerp, write_uleb128, ArrayFixupField, PhyrContainer, PhyrInstanceList,
    PhyreTransform, HEADER_CLASS_CHILD_SIZE, INSTANCE_LIST_HEADER_SIZE, USER_FIXUP_RECORD_SIZE,
};
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};
use crate::quat_slerp;

const ANIM_CHANNEL_SIZE: usize = 52;
const ANIM_CONST_CHANNEL_SIZE: usize = 52;
const ANIM_CHANNEL_TIMES_SIZE: usize = 12;
const ANIM_CHANNEL_TARGET_SIZE: usize = 28;
const ANIM_CLIP_SIZE: usize = 32;
const ANIM_SET_SIZE: usize = 28;
const ANIM_SLOT_INDEX_SIZE: usize = 16;

/// Target transform component driven by a PhyreEngine animation channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhyreKeyType {
    Translation,
    Rotation,
    Scale,
}

/// Interpolation mode stored in `PAnimationChannelBase::m_interp`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PhyreAnimInterp {
    /// Linear `vec3` interpolation (`m_interp == 0`, Translation or Scale).
    Linear = 0,
    /// Shortest-arc quaternion `xyzw` slerp (`m_interp == 1`, Rotation).
    Slerp = 1,
}

/// Transition easing curve for pose cross-fading.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PhyreAnimEase {
    #[default]
    Linear = 0,
    EaseIn = 1,
    EaseOut = 2,
    EaseInOut = 3,
}

impl PhyreAnimEase {
    /// Maps a numeric bezier/easing mode (`0=linear, 1=ease-in, 2=ease-out, 3=ease-in-out`).
    pub fn from_mode(mode: i32) -> Self {
        match mode {
            1 => Self::EaseIn,
            2 => Self::EaseOut,
            3 => Self::EaseInOut,
            _ => Self::Linear,
        }
    }

    /// Evaluates the easing curve for `t` clamped to `[0.0, 1.0]`.
    #[inline]
    pub fn eval(self, t: f32) -> f32 {
        let u = t.clamp(0.0, 1.0);
        match self {
            Self::Linear => u,
            Self::EaseIn => u * u * u,
            Self::EaseOut => {
                let inv = 1.0 - u;
                1.0 - inv * inv * inv
            }
            Self::EaseInOut => u * u * (3.0 - 2.0 * u),
        }
    }

    /// Evaluates a 1D cubic Bezier ease curve with control points `(y1, y2)` at `t`.
    #[inline]
    pub fn eval_cubic_bezier(t: f32, y1: f32, y2: f32) -> f32 {
        let u = t.clamp(0.0, 1.0);
        let inv = 1.0 - u;
        3.0 * inv * inv * u * y1 + 3.0 * inv * u * u * y2 + u * u * u
    }
}

/// Target bone mapping from `PAnimationSet::m_targets`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhyreAnimTarget {
    /// Property name (typically `"m_currentPose"`).
    pub name: String,
    /// Target bone index in `PMesh::m_defaultPose` / `m_currentPose`.
    pub bone_index: u32,
}

/// Keyframed animation channel decoded from `PAnimationChannel` + `PAnimationChannelTimes`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreAnimChannel {
    pub target_bone_index: u32,
    pub key_type: PhyreKeyType,
    pub interp: PhyreAnimInterp,
    /// Keyframe timestamps in seconds (SIMD `+4` trailing padding already stripped).
    pub times: Vec<f32>,
    /// Keyframe values: `[x, y, z, 0.0]` for T/S, normalized `[x, y, z, w]` for R.
    pub values: Vec<[f32; 4]>,
}

impl PhyreAnimChannel {
    /// Evaluates this channel at `time_sec` (assumed already looped/clamped to the clip range).
    pub fn sample_at(&self, time_sec: f32) -> Option<[f32; 4]> {
        let k = self.times.len().min(self.values.len());
        if k == 0 {
            return None;
        }
        if k == 1 || time_sec <= self.times[0] {
            return Some(self.values[0]);
        }
        let last = k - 1;
        if time_sec >= self.times[last] {
            return Some(self.values[last]);
        }
        // Binary search for the first timestamp > time_sec.
        let hi = self.times[..k].partition_point(|&tk| tk <= time_sec);
        let k1 = hi.clamp(1, last);
        let k0 = k1 - 1;
        let t0 = self.times[k0];
        let t1 = self.times[k1];
        let span = t1 - t0;
        let alpha = if span.abs() <= 1e-8 {
            0.0
        } else {
            ((time_sec - t0) / span).clamp(0.0, 1.0)
        };
        let v0 = self.values[k0];
        let v1 = self.values[k1];
        match self.interp {
            PhyreAnimInterp::Linear => {
                let v = vec3_lerp([v0[0], v0[1], v0[2]], [v1[0], v1[1], v1[2]], alpha);
                Some([v[0], v[1], v[2], 0.0])
            }
            PhyreAnimInterp::Slerp => Some(quat_slerp(v0, v1, alpha)),
        }
    }
}

/// Constant-value channel decoded from `PAnimationConstantChannel`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreAnimConstantChannel {
    pub target_bone_index: u32,
    pub key_type: PhyreKeyType,
    pub interp: PhyreAnimInterp,
    /// `[tx, ty, tz, tx]` / `[sx, sy, sz, sx]` or unit quaternion `[qx, qy, qz, qw]`.
    pub value: [f32; 4],
}

/// Interleaved slot index entry from `PAnimationSlotListIndex`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhyreAnimSlotIndex {
    pub target_index: u32,
    pub node_centric_re_index: u32,
}

/// Single animation clip decoded from `PAnimationClip`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreAnimationClip {
    /// Full clip name fixed up via `array_fixups` (e.g. `./ADV/exp/clip_name`).
    pub name: String,
    pub start_time: f32,
    pub end_time: f32,
    pub channels: Vec<PhyreAnimChannel>,
    pub constant_channels: Vec<PhyreAnimConstantChannel>,
}

impl PhyreAnimationClip {
    /// Clip duration in seconds (`(end_time - start_time).max(0.0)`).
    #[inline]
    pub fn duration(&self) -> f32 {
        (self.end_time - self.start_time).max(0.0)
    }

    /// Returns the basename clip identifier after the last `/` or `\`.
    pub fn short_name(&self) -> &str {
        self.name
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(self.name.as_str())
    }

    /// Normalizes `time_sec` into `[start_time, end_time]` with optional looping.
    #[inline]
    pub fn wrap_time(&self, time_sec: f32, looping: bool) -> f32 {
        let dur = self.duration();
        if dur <= 1e-6 {
            return self.start_time;
        }
        if looping {
            self.start_time + time_sec.rem_euclid(dur)
        } else {
            self.start_time + time_sec.clamp(0.0, dur)
        }
    }

    /// Evaluates this clip at `time_sec` starting from `default_pose`, returning a full pose slice.
    pub fn evaluate_pose(
        &self,
        default_pose: &[PhyreTransform],
        time_sec: f32,
        looping: bool,
    ) -> Vec<PhyreTransform> {
        let mut out = default_pose.to_vec();
        self.apply_to_pose(&mut out, time_sec, looping);
        out
    }

    /// Applies both constant and animated channels of this clip over `pose` in-place.
    /// Bones/components not referenced by this clip remain untouched.
    pub fn apply_to_pose(&self, pose: &mut [PhyreTransform], time_sec: f32, looping: bool) {
        let _ = self.apply_to_pose_with_mask(pose, time_sec, looping, true);
    }

    /// Applies only animated channels of this clip over `pose` (useful for additive/overlay
    /// facial sub-clips like `_eye` / `_mouth` when non-animated bones hold neutral constants).
    pub fn apply_animated_only(&self, pose: &mut [PhyreTransform], time_sec: f32, looping: bool) {
        let _ = self.apply_to_pose_with_mask(pose, time_sec, looping, false);
    }

    /// Applies this clip over `pose` and returns a per-bone component mask recording which
    /// Translation / Rotation / Scale slots were written.
    pub fn apply_to_pose_with_mask(
        &self,
        pose: &mut [PhyreTransform],
        time_sec: f32,
        looping: bool,
        include_constant: bool,
    ) -> Vec<PhyreBoneMask> {
        let t = self.wrap_time(time_sec, looping);
        let mut mask = vec![PhyreBoneMask::default(); pose.len()];

        if include_constant {
            for cc in &self.constant_channels {
                let bi = cc.target_bone_index as usize;
                if bi < pose.len() {
                    apply_component(&mut pose[bi], cc.key_type, cc.value);
                    mask[bi].set(cc.key_type);
                }
            }
        }
        for ch in &self.channels {
            let bi = ch.target_bone_index as usize;
            if bi >= pose.len() {
                continue;
            }
            if let Some(val) = ch.sample_at(t) {
                apply_component(&mut pose[bi], ch.key_type, val);
                mask[bi].set(ch.key_type);
            }
        }
        mask
    }
}

/// Bitmask indicating which TRS components on a bone were written by a clip evaluation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PhyreBoneMask {
    pub translation: bool,
    pub rotation: bool,
    pub scale: bool,
}

impl PhyreBoneMask {
    #[inline]
    pub fn set(&mut self, key_type: PhyreKeyType) {
        match key_type {
            PhyreKeyType::Translation => self.translation = true,
            PhyreKeyType::Rotation => self.rotation = true,
            PhyreKeyType::Scale => self.scale = true,
        }
    }

    #[inline]
    pub fn any(self) -> bool {
        self.translation || self.rotation || self.scale
    }
}

/// Complete animation library decoded from a Sony PhyreEngine `.ags.phyre` file.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreAnimationSet {
    pub clips: Vec<PhyreAnimationClip>,
    pub targets: Vec<PhyreAnimTarget>,
    pub slot_indices: Vec<PhyreAnimSlotIndex>,
}

impl PhyreAnimationSet {
    /// Finds a clip by exact full name, basename (`short_name`), or ASCII case-insensitive match.
    pub fn find_clip(&self, name: &str) -> Option<&PhyreAnimationClip> {
        if let Some(c) = self.clips.iter().find(|c| c.name == name) {
            return Some(c);
        }
        if let Some(c) = self.clips.iter().find(|c| c.short_name() == name) {
            return Some(c);
        }
        let target_low = name.to_ascii_lowercase();
        self.clips
            .iter()
            .find(|c| c.short_name().to_ascii_lowercase() == target_low)
    }

    /// Evaluates the named clip at `time_sec` over `default_pose`, returning `None` if missing.
    pub fn evaluate_clip_by_name(
        &self,
        name: &str,
        default_pose: &[PhyreTransform],
        time_sec: f32,
        looping: bool,
    ) -> Option<Vec<PhyreTransform>> {
        self.find_clip(name)
            .map(|clip| clip.evaluate_pose(default_pose, time_sec, looping))
    }
}

/// Cross-fade blends two evaluated poses (`a` -> `b`) using `vec3` lerp and shortest-arc `quat_slerp`.
pub fn blend_poses(
    a: &[PhyreTransform],
    b: &[PhyreTransform],
    alpha: f32,
    ease: PhyreAnimEase,
) -> Vec<PhyreTransform> {
    let n = a.len().min(b.len());
    let mut out = vec![PhyreTransform::IDENTITY; n];
    blend_poses_into(&a[..n], &b[..n], alpha, ease, &mut out);
    out
}

/// In-place cross-fade blend of two poses into `out`.
pub fn blend_poses_into(
    a: &[PhyreTransform],
    b: &[PhyreTransform],
    alpha: f32,
    ease: PhyreAnimEase,
    out: &mut [PhyreTransform],
) {
    let w = ease.eval(alpha);
    let n = a.len().min(b.len()).min(out.len());
    for i in 0..n {
        out[i] = PhyreTransform {
            translation: vec3_lerp(a[i].translation, b[i].translation, w),
            rotation: quat_slerp(a[i].rotation, b[i].rotation, w),
            scale: vec3_lerp(a[i].scale, b[i].scale, w),
        };
    }
}

/// Layers `layer` on top of `base` using a per-bone component mask and blend weight `[0..=1]`.
pub fn blend_pose_layer(
    base: &mut [PhyreTransform],
    layer: &[PhyreTransform],
    mask: &[PhyreBoneMask],
    weight: f32,
) {
    let w = weight.clamp(0.0, 1.0);
    if w <= 0.0 {
        return;
    }
    let n = base.len().min(layer.len()).min(mask.len());
    for i in 0..n {
        let m = mask[i];
        if !m.any() {
            continue;
        }
        if m.translation {
            base[i].translation = vec3_lerp(base[i].translation, layer[i].translation, w);
        }
        if m.rotation {
            base[i].rotation = quat_slerp(base[i].rotation, layer[i].rotation, w);
        }
        if m.scale {
            base[i].scale = vec3_lerp(base[i].scale, layer[i].scale, w);
        }
    }
}

#[inline]
fn apply_component(tf: &mut PhyreTransform, key_type: PhyreKeyType, val: [f32; 4]) {
    match key_type {
        PhyreKeyType::Translation => tf.translation = [val[0], val[1], val[2]],
        PhyreKeyType::Rotation => tf.rotation = val,
        PhyreKeyType::Scale => tf.scale = [val[0], val[1], val[2]],
    }
}

/// Returns `true` if `data` appears to be a raw PhyreEngine `PHYR` (`GCM\0`) animation asset.
pub fn is_phyre_anim(data: &[u8]) -> bool {
    data.len() >= PHYR_HEADER_MIN_SIZE
        && &data[0..4] == PHYR_MAGIC
        && &data[0x0c..0x10] == PHYR_PLATFORM_GCM
        && read_u32_be(data, 0x10) > 0
        && parse_phyr_container(data)
            .map(|c| {
                c.find_list("PAnimationSet").is_some() || c.find_list("PAnimationClip").is_some()
            })
            .unwrap_or(false)
}

/// Parses a Sony PhyreEngine `.ags.phyre` (`PHYR` `GCM\0`) animation asset (raw or gzipped).
pub fn decode_phyre_anim(data: &[u8]) -> Result<PhyreAnimationSet> {
    let container = parse_phyr_container(data)?;
    let af_decoded = decode_array_fixups(container.array_fixups(), &container.lists);

    let clip_list = container
        .find_list("PAnimationClip")
        .ok_or_else(|| GfxError::InvalidGim("PHYR animation missing PAnimationClip list".into()))?;
    let ch_list = container.find_list("PAnimationChannel");
    let const_list = container.find_list("PAnimationConstantChannel");
    let times_list = container.find_list("PAnimationChannelTimes");
    let target_list = container.find_list("PAnimationChannelTarget");
    let slot_list = container.find_list("PAnimationSlotListIndex");

    // 1. Decode PAnimationChannelTimes (`m_keyCount` at +0x00, `m_timeKeys` via array_fixups +0x08).
    let decoded_times = if let Some(tlist) = times_list {
        decode_channel_times(&container, tlist, &af_decoded[tlist.index])
    } else {
        Vec::new()
    };

    // 2. Decode pointer_fixups sequentially across lists to recover exact:
    //    - PAnimationChannel::m_times indices (`0x78` stream)
    //    - PAnimationChannel::m_keyType bitmap (`0x69` stream + ufix)
    //    - PAnimationConstantChannel::m_keyType bitmap (`0x69` stream + ufix)
    let pf_anim = extract_anim_pointer_fixups(&container);

    // 3. Decode all PAnimationChannel objects.
    let all_channels = if let Some(clist) = ch_list {
        decode_anim_channels(
            &container,
            clist,
            &af_decoded[clist.index],
            &decoded_times,
            pf_anim.ch_times_indices.as_deref(),
            pf_anim.ch_key_types.as_deref(),
        )?
    } else {
        Vec::new()
    };

    // 4. Decode all PAnimationConstantChannel objects.
    let all_const_channels = if let Some(cclist) = const_list {
        decode_const_channels(&container, cclist, pf_anim.const_key_types.as_deref())
    } else {
        Vec::new()
    };

    // 5. Slice channels & constant channels sequentially per clip and resolve clip names via array_fixups.
    let clip_objs = clip_list.objects(&container.data);
    let clip_arrs = clip_list.arrays(&container.data);
    let clip_name_field = find_af_field(&af_decoded[clip_list.index], 0x1c);

    let mut ch_cursor = 0usize;
    let mut cc_cursor = 0usize;
    let mut clips = Vec::with_capacity(clip_list.count);
    for ci in 0..clip_list.count {
        let base = ci * ANIM_CLIP_SIZE;
        if base + ANIM_CLIP_SIZE > clip_objs.len() {
            break;
        }
        let ch_count = read_u32_be(clip_objs, base + 0x04) as usize;
        let cc_count = read_u32_be(clip_objs, base + 0x0c) as usize;
        let start_time = read_f32_be(clip_objs, base + 0x14);
        let end_time = read_f32_be(clip_objs, base + 0x18);

        let name = clip_name_field
            .and_then(|f| f.offset_for(ci))
            .and_then(|off| read_cstr_at(clip_arrs, off))
            .unwrap_or_else(|| format!("clip_{ci}"));

        let ch_end = ch_cursor.saturating_add(ch_count).min(all_channels.len());
        let cc_end = cc_cursor
            .saturating_add(cc_count)
            .min(all_const_channels.len());

        clips.push(PhyreAnimationClip {
            name,
            start_time,
            end_time,
            channels: all_channels[ch_cursor..ch_end].to_vec(),
            constant_channels: all_const_channels[cc_cursor..cc_end].to_vec(),
        });
        ch_cursor = ch_end;
        cc_cursor = cc_end;
    }

    // 6. Decode targets and slot indices.
    let mut targets = Vec::new();
    if let Some(tgt_list) = target_list {
        let objs = tgt_list.objects(&container.data);
        let arrs = tgt_list.arrays(&container.data);
        let name_field = find_af_field(&af_decoded[tgt_list.index], 0x14);
        targets.reserve(tgt_list.count);
        for ti in 0..tgt_list.count {
            let base = ti * ANIM_CHANNEL_TARGET_SIZE;
            if base + ANIM_CHANNEL_TARGET_SIZE > objs.len() {
                break;
            }
            let bone_index = read_u32_be(objs, base + 0x18);
            let name = name_field
                .and_then(|f| f.offset_for(ti))
                .and_then(|off| read_cstr_at(arrs, off))
                .unwrap_or_else(|| "m_currentPose".into());
            targets.push(PhyreAnimTarget { name, bone_index });
        }
    }

    let mut slot_indices = Vec::new();
    if let Some(slist) = slot_list {
        let objs = slist.objects(&container.data);
        slot_indices.reserve(slist.count);
        for si in 0..slist.count {
            let base = si * ANIM_SLOT_INDEX_SIZE;
            if base + ANIM_SLOT_INDEX_SIZE > objs.len() {
                break;
            }
            slot_indices.push(PhyreAnimSlotIndex {
                target_index: read_u32_be(objs, base + 0x08),
                node_centric_re_index: read_u32_be(objs, base + 0x0c),
            });
        }
    }

    Ok(PhyreAnimationSet {
        clips,
        targets,
        slot_indices,
    })
}

fn decode_channel_times(
    container: &PhyrContainer,
    tlist: &PhyrInstanceList,
    fields: &[ArrayFixupField],
) -> Vec<Vec<f32>> {
    let objs = tlist.objects(&container.data);
    let arrs = tlist.arrays(&container.data);
    let times_field = find_af_field(fields, 0x08).or_else(|| fields.first());
    let mut out = Vec::with_capacity(tlist.count);
    for i in 0..tlist.count {
        let base = i * ANIM_CHANNEL_TIMES_SIZE;
        if base + ANIM_CHANNEL_TIMES_SIZE > objs.len() {
            out.push(Vec::new());
            continue;
        }
        let key_count = read_u32_be(objs, base) as usize;
        let pair = times_field.and_then(|f| f.pair_for(i));
        let Some((raw_count, arr_off)) = pair else {
            out.push(Vec::new());
            continue;
        };
        let available = (raw_count as usize).min(arrs.len().saturating_sub(arr_off) / 4);
        // Strip SIMD +4 trailing padding floats when present.
        let k = key_count.min(available);
        let mut ts = Vec::with_capacity(k);
        for ki in 0..k {
            ts.push(read_f32_be(arrs, arr_off + ki * 4));
        }
        out.push(ts);
    }
    out
}

fn decode_anim_channels(
    container: &PhyrContainer,
    clist: &PhyrInstanceList,
    fields: &[ArrayFixupField],
    decoded_times: &[Vec<f32>],
    times_indices: Option<&[u32]>,
    key_types: Option<&[Option<PhyreKeyType>]>,
) -> Result<Vec<PhyreAnimChannel>> {
    let objs = clist.objects(&container.data);
    let arrs = clist.arrays(&container.data);
    let val_field = find_af_field(fields, 0x2c);

    let mut out = Vec::with_capacity(clist.count);
    for ci in 0..clist.count {
        let base = ci * ANIM_CHANNEL_SIZE;
        if base + ANIM_CHANNEL_SIZE > objs.len() {
            break;
        }
        let target_bone_index = read_u32_be(objs, base + 0x18);
        let interp_raw = read_i32_be(objs, base + 0x20);
        let raw_val_count = read_u32_be(objs, base + 0x28) as usize;
        let key_count = read_u32_be(objs, base + 0x30) as usize;

        let interp = if interp_raw == 1 {
            PhyreAnimInterp::Slerp
        } else {
            PhyreAnimInterp::Linear
        };
        let key_type = key_types
            .and_then(|kt| kt.get(ci).copied().flatten())
            .unwrap_or_else(|| infer_key_type(interp, raw_val_count, key_count));

        let times = times_indices
            .and_then(|ti| ti.get(ci))
            .and_then(|&idx| decoded_times.get(idx as usize))
            .cloned()
            .unwrap_or_default();

        let mut values = Vec::with_capacity(key_count);
        if let Some((af_count, arr_off)) = val_field.and_then(|f| f.pair_for(ci)) {
            let f_count = (af_count as usize).min(arrs.len().saturating_sub(arr_off) / 4);
            if key_type == PhyreKeyType::Rotation || interp == PhyreAnimInterp::Slerp {
                let k = key_count.min(f_count / 4);
                for ki in 0..k {
                    let o = arr_off + ki * 16;
                    let q = [
                        read_f32_be(arrs, o),
                        read_f32_be(arrs, o + 4),
                        read_f32_be(arrs, o + 8),
                        read_f32_be(arrs, o + 12),
                    ];
                    values.push(crate::phyre_common::quat_normalize(q));
                }
            } else {
                let k = key_count.min(f_count / 3);
                for ki in 0..k {
                    let o = arr_off + ki * 12;
                    values.push([
                        read_f32_be(arrs, o),
                        read_f32_be(arrs, o + 4),
                        read_f32_be(arrs, o + 8),
                        0.0,
                    ]);
                }
            }
        }

        out.push(PhyreAnimChannel {
            target_bone_index,
            key_type,
            interp,
            times,
            values,
        });
    }
    Ok(out)
}

fn decode_const_channels(
    container: &PhyrContainer,
    cclist: &PhyrInstanceList,
    key_types: Option<&[Option<PhyreKeyType>]>,
) -> Vec<PhyreAnimConstantChannel> {
    let objs = cclist.objects(&container.data);
    let mut out = Vec::with_capacity(cclist.count);
    for ci in 0..cclist.count {
        let base = ci * ANIM_CONST_CHANNEL_SIZE;
        if base + ANIM_CONST_CHANNEL_SIZE > objs.len() {
            break;
        }
        let target_bone_index = read_u32_be(objs, base + 0x18);
        let interp_raw = read_i32_be(objs, base + 0x20);
        let mut value = [
            read_f32_be(objs, base + 0x24),
            read_f32_be(objs, base + 0x28),
            read_f32_be(objs, base + 0x2c),
            read_f32_be(objs, base + 0x30),
        ];
        let interp = if interp_raw == 1 {
            PhyreAnimInterp::Slerp
        } else {
            PhyreAnimInterp::Linear
        };
        let key_type = key_types
            .and_then(|kt| kt.get(ci).copied().flatten())
            .unwrap_or(if interp == PhyreAnimInterp::Slerp {
                PhyreKeyType::Rotation
            } else {
                PhyreKeyType::Translation
            });
        if key_type == PhyreKeyType::Rotation {
            value = crate::phyre_common::quat_normalize(value);
        }
        out.push(PhyreAnimConstantChannel {
            target_bone_index,
            key_type,
            interp,
            value,
        });
    }
    out
}

fn find_af_field(fields: &[ArrayFixupField], byte_offset: usize) -> Option<&ArrayFixupField> {
    fields.iter().find(|f| f.field_offset() == byte_offset)
}

#[inline]
fn infer_key_type(interp: PhyreAnimInterp, raw_val_count: usize, key_count: usize) -> PhyreKeyType {
    if interp == PhyreAnimInterp::Slerp || raw_val_count == key_count.saturating_mul(4) + 4 {
        PhyreKeyType::Rotation
    } else {
        PhyreKeyType::Translation
    }
}

#[derive(Default)]
struct AnimPointerFixups {
    ch_times_indices: Option<Vec<u32>>,
    ch_key_types: Option<Vec<Option<PhyreKeyType>>>,
    const_key_types: Option<Vec<Option<PhyreKeyType>>>,
}

fn token_to_key_type(tok: &str) -> Option<PhyreKeyType> {
    match tok {
        "Translation" => Some(PhyreKeyType::Translation),
        "Rotation" => Some(PhyreKeyType::Rotation),
        "Scale" => Some(PhyreKeyType::Scale),
        _ => None,
    }
}

/// Scans `PAnimationChannel` and `PAnimationConstantChannel` fixup records inside `pointer_fixups`.
///
/// Verified layout:
/// - `PAnimationChannel` (`list[0]`):
///   - `0x78, field_delta, target_list (PAnimationChannelTimes), uleb_idx[ch_cnt]`
///   - `0x69, field_delta, 0x00, (mode, uf_idx, bitmap[ceil(ch_cnt/8)])*` (covers all `ch_cnt` channels!)
/// - `PAnimationConstantChannel`:
///   - `0x69, field_delta, 0x00, (mode, uf_idx, bitmap[ceil(cc_cnt/8)])*` (located cleanly by exact
///     `m_keyType` bitmap header right after `PAnimationChannelTarget` / `PAnimationClip` records).
fn extract_anim_pointer_fixups(container: &PhyrContainer) -> AnimPointerFixups {
    let pf = container.pointer_fixups();
    let mut result = AnimPointerFixups::default();
    if pf.is_empty() {
        return result;
    }

    let ch_list = container.find_list("PAnimationChannel");
    let times_list = container.find_list("PAnimationChannelTimes");
    let cc_list = container.find_list("PAnimationConstantChannel");

    let mut ch_scan_end = 0usize;
    if let (Some(cl), Some(tl)) = (ch_list, times_list) {
        if cl.count > 0 && pf[0] == 0x78 {
            let mut pos = 1usize;
            if let (Ok(_fd), Ok(target_list_id)) =
                (read_uleb128(pf, &mut pos), read_uleb128(pf, &mut pos))
            {
                if target_list_id as usize == tl.index {
                    let mut tidx = Vec::with_capacity(cl.count);
                    let mut ok = true;
                    for _ in 0..cl.count {
                        if let Ok(v) = read_uleb128(pf, &mut pos) {
                            tidx.push(v);
                        } else {
                            ok = false;
                            break;
                        }
                    }
                    if ok {
                        result.ch_times_indices = Some(tidx);
                        // Immediately following `0x78` is `0x68`/`0x69` for `m_keyType`.
                        if let Some((kts, next_pos)) =
                            parse_keytype_fixup(pf, pos, cl.count, container)
                        {
                            result.ch_key_types = Some(kts);
                            ch_scan_end = next_pos;
                        } else {
                            ch_scan_end = pos;
                        }
                    }
                }
            }
        }
    }

    // Locate PAnimationConstantChannel's `0x68`/`0x69` m_keyType group deterministically:
    // Its signature is `[0x69, 0x06, 0x00, ...]` (or direct `[0x68, 0x06, 0x00, ...]`) where the
    // union of T/R/S entries partitions ALL `cc.count` channels with zero overlap.
    // Scan forward from `ch_scan_end` so we never accidentally match another list.
    if let Some(ccl) = cc_list {
        if ccl.count > 0 {
            let mut pos = ch_scan_end;
            while pos + 5 < pf.len() {
                if pf[pos] == 0x69 || pf[pos] == 0x68 {
                    if let Some((kts, _next_pos)) =
                        parse_keytype_fixup(pf, pos, ccl.count, container)
                    {
                        // Also cross-check against m_interp for every channel to eliminate false positives!
                        let objs = ccl.objects(&container.data);
                        let exact_match = kts.iter().enumerate().all(|(ci, kt_opt)| {
                            let Some(kt) = kt_opt else {
                                return false;
                            };
                            let off = ci * ANIM_CONST_CHANNEL_SIZE + 0x20;
                            if off + 4 > objs.len() {
                                return true;
                            }
                            let interp = read_i32_be(objs, off);
                            match kt {
                                PhyreKeyType::Rotation => interp == 1,
                                PhyreKeyType::Translation | PhyreKeyType::Scale => interp == 0,
                            }
                        });
                        if exact_match {
                            result.const_key_types = Some(kts);
                            break;
                        }
                    }
                }
                pos += 1;
            }
        }
    }

    result
}

/// Attempts to parse a `0x68` (direct list) or `0x69` (compressed) user-fixup table
/// partitioning `count` channels into `{Translation, Rotation, Scale}` without overlap.
///
/// Supports:
/// - `0x68`: direct list `(uf_idx_0, ..., uf_idx_{count-1})` (ULEB128)
/// - `0x69` modes:
///   - `0x02`: explicit index list `(uf_idx, list_cnt, idx_0, ..., idx_{list_cnt-1})`
///   - `0x03`: default `uf_idx` + `exc_cnt` exception indices (0 exceptions = broadcast)
///   - `0x04`: `uf_idx` + LSB-first bitmap of `ceil(count / 8)` bytes
///   - `0x06`: strided run `(uf_idx, start_idx, stride, run_count)` (ULEB128)
///
/// For modes `0x02` and `0x03`, PhyreEngine encodes each element index as a raw `u8` when
/// `count <= 256` and as ULEB128 when `count > 256`.
fn parse_keytype_fixup(
    pf: &[u8],
    start: usize,
    count: usize,
    container: &PhyrContainer,
) -> Option<(Vec<Option<PhyreKeyType>>, usize)> {
    if start >= pf.len() || count == 0 {
        return None;
    }
    let tag = pf[start];
    if tag != 0x68 && tag != 0x69 {
        return None;
    }
    let mut pos = start + 1;
    let _field_delta = read_uleb128(pf, &mut pos).ok()?;
    let zero_hdr = read_uleb128(pf, &mut pos).ok()?;
    if zero_hdr != 0 {
        return None;
    }

    if tag == 0x68 {
        let mut out = Vec::with_capacity(count);
        for _ in 0..count {
            let uf_idx = read_uleb128(pf, &mut pos).ok()?;
            let kt = token_to_key_type(container.user_fixup_token(uf_idx)?)?;
            out.push(Some(kt));
        }
        return Some((out, pos));
    }

    let read_index = |pf: &[u8], pos: &mut usize| -> Option<usize> {
        if count <= 256 {
            let v = *pf.get(*pos)? as usize;
            *pos += 1;
            Some(v)
        } else {
            read_uleb128(pf, pos).ok().map(|v| v as usize)
        }
    };

    let bm_len = count.div_ceil(8);
    let mut out = vec![None; count];
    let mut filled = 0usize;

    for _ in 0..8 {
        if filled >= count || pos >= pf.len() {
            break;
        }
        let mode = pf[pos];
        pos += 1;
        match mode {
            0x02 => {
                // Explicit index list: `(uf_idx, list_cnt, idx_0..idx_{list_cnt-1})`.
                let uf_idx = read_uleb128(pf, &mut pos).ok()?;
                let list_cnt = read_uleb128(pf, &mut pos).ok()? as usize;
                let kt = token_to_key_type(container.user_fixup_token(uf_idx)?)?;
                for _ in 0..list_cnt {
                    let idx = read_index(pf, &mut pos)?;
                    if idx >= count || out[idx].is_some() {
                        return None;
                    }
                    out[idx] = Some(kt);
                    filled += 1;
                }
            }
            0x03 => {
                // Default fill `uf_idx` for all slots except `exc_cnt` listed exception indices.
                let uf_idx = read_uleb128(pf, &mut pos).ok()?;
                let exc_cnt = read_uleb128(pf, &mut pos).ok()? as usize;
                let kt = token_to_key_type(container.user_fixup_token(uf_idx)?)?;
                let mut skip = vec![false; count];
                for _ in 0..exc_cnt {
                    let idx = read_index(pf, &mut pos)?;
                    if idx >= count {
                        return None;
                    }
                    skip[idx] = true;
                }
                for (ci, slot) in out.iter_mut().enumerate() {
                    if !skip[ci] && slot.is_none() {
                        *slot = Some(kt);
                        filled += 1;
                    }
                }
            }
            0x04 => {
                let uf_idx = read_uleb128(pf, &mut pos).ok()?;
                let kt = token_to_key_type(container.user_fixup_token(uf_idx)?)?;
                if pos + bm_len > pf.len() {
                    return None;
                }
                let bm = &pf[pos..pos + bm_len];
                pos += bm_len;
                for (ci, slot) in out.iter_mut().enumerate() {
                    if (bm[ci >> 3] >> (ci & 7)) & 1 != 0 {
                        if slot.is_some() {
                            return None;
                        }
                        *slot = Some(kt);
                        filled += 1;
                    }
                }
            }
            0x06 => {
                // Strided run: `(uf_idx, start_idx, stride, run_count)`.
                let uf_idx = read_uleb128(pf, &mut pos).ok()?;
                let start_idx = read_uleb128(pf, &mut pos).ok()? as usize;
                let stride = read_uleb128(pf, &mut pos).ok()? as usize;
                let rcnt = read_uleb128(pf, &mut pos).ok()? as usize;
                let kt = token_to_key_type(container.user_fixup_token(uf_idx)?)?;
                let step = stride.max(1);
                let mut idx = start_idx;
                for _ in 0..rcnt {
                    if idx >= count || out[idx].is_some() {
                        return None;
                    }
                    out[idx] = Some(kt);
                    filled += 1;
                    idx = idx.saturating_add(step);
                }
            }
            _ => return None,
        }
    }

    if filled == count {
        Some((out, pos))
    } else {
        None
    }
}

/// Synthetic clip descriptor used by [`build_synthetic_phyre_anim`] for clean-room unit tests.
#[derive(Debug, Clone)]
pub struct SyntheticAnimClipDesc<'a> {
    pub name: &'a str,
    pub start_time: f32,
    pub end_time: f32,
    pub channels: &'a [PhyreAnimChannel],
    pub constant_channels: &'a [PhyreAnimConstantChannel],
}

/// Builds a valid big-endian `PHYR` (`GCM\0`) `.ags.phyre` buffer (including SIMD `+4` padding,
/// packed `array_fixups` with intentionally shuffled string-table order, and `pointer_fixups`
/// `0x78` + `0x69` bitmaps) for clean-room unit tests.
pub fn build_synthetic_phyre_anim(clips: &[SyntheticAnimClipDesc<'_>]) -> Vec<u8> {
    let class_names = [
        "PAnimationChannel",
        "PAnimationChannelTarget",
        "PAnimationChannelTimes",
        "PAnimationClip",
        "PAnimationConstantChannel",
        "PAnimationSet",
    ];
    let mut str_table = Vec::new();
    let mut name_offs = Vec::new();
    for &cn in &class_names {
        name_offs.push(str_table.len() as u32);
        str_table.extend_from_slice(cn.as_bytes());
        str_table.push(0);
    }

    let ns_total = 32u32 + (class_names.len() as u32) * 36 + str_table.len() as u32;
    let mut ns = Vec::with_capacity(ns_total as usize);
    ns.extend_from_slice(&0x0102_0304u32.to_be_bytes());
    ns.extend_from_slice(&ns_total.to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&(class_names.len() as u32).to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&(str_table.len() as u32).to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    for &noff in &name_offs {
        let mut cd = [0u8; 36];
        cd[8..12].copy_from_slice(&noff.to_be_bytes());
        ns.extend_from_slice(&cd);
    }
    ns.extend_from_slice(&str_table);

    // Flatten channels & constant channels across all clips.
    let mut flat_ch: Vec<&PhyreAnimChannel> = Vec::new();
    let mut flat_cc: Vec<&PhyreAnimConstantChannel> = Vec::new();
    for c in clips {
        flat_ch.extend(c.channels.iter());
        flat_cc.extend(c.constant_channels.iter());
    }

    // L[0]: PAnimationChannel (objects + arrays with SIMD +4 float padding)
    let mut ch_objs = Vec::with_capacity(flat_ch.len() * ANIM_CHANNEL_SIZE);
    let mut ch_arrs = Vec::new();
    let mut ch_val_pairs = Vec::with_capacity(flat_ch.len());
    let mut times_objs = Vec::with_capacity(flat_ch.len() * ANIM_CHANNEL_TIMES_SIZE);
    let mut times_arrs = Vec::new();
    let mut times_pairs = Vec::with_capacity(flat_ch.len());

    for ch in &flat_ch {
        let k = ch.times.len().min(ch.values.len());
        let val_off = ch_arrs.len();
        let is_rot = ch.key_type == PhyreKeyType::Rotation || ch.interp == PhyreAnimInterp::Slerp;
        let raw_val_cnt = if is_rot { 4 * k + 4 } else { 3 * k + 4 };
        for ki in 0..k {
            let v = ch.values[ki];
            let comps = if is_rot { 4 } else { 3 };
            for c in &v[..comps] {
                ch_arrs.extend_from_slice(&c.to_be_bytes());
            }
        }
        // Append +4 SIMD padding floats.
        for _ in 0..4 {
            ch_arrs.extend_from_slice(&0.0f32.to_be_bytes());
        }
        ch_val_pairs.push((raw_val_cnt as u32, val_off as u32));

        let mut obj = [0u8; ANIM_CHANNEL_SIZE];
        obj[0x18..0x1c].copy_from_slice(&ch.target_bone_index.to_be_bytes());
        obj[0x20..0x24].copy_from_slice(&(ch.interp as i32).to_be_bytes());
        obj[0x28..0x2c].copy_from_slice(&(raw_val_cnt as u32).to_be_bytes());
        obj[0x30..0x34].copy_from_slice(&(k as u32).to_be_bytes());
        ch_objs.extend_from_slice(&obj);

        let t_off = times_arrs.len();
        let raw_t_cnt = k + 4;
        for &tk in &ch.times[..k] {
            times_arrs.extend_from_slice(&tk.to_be_bytes());
        }
        for _ in 0..4 {
            times_arrs.extend_from_slice(&0.0f32.to_be_bytes());
        }
        times_pairs.push((raw_t_cnt as u32, t_off as u32));
        let mut tobj = [0u8; ANIM_CHANNEL_TIMES_SIZE];
        tobj[0..4].copy_from_slice(&(k as u32).to_be_bytes());
        times_objs.extend_from_slice(&tobj);
    }
    let ch_name_off = ch_arrs.len() as u32;
    ch_arrs.extend_from_slice(b"m_currentPose\0");

    // L[3]: PAnimationClip — deliberately store clip names in REVERSE order in `arrays`
    // so tests prove names come from `array_fixups`, never raw buffer order!
    let mut clip_arrs = Vec::new();
    let mut clip_name_offs = vec![0u32; clips.len()];
    for (ci, c) in clips.iter().enumerate().rev() {
        clip_name_offs[ci] = clip_arrs.len() as u32;
        clip_arrs.extend_from_slice(c.name.as_bytes());
        clip_arrs.push(0);
    }
    let mut clip_objs = Vec::with_capacity(clips.len() * ANIM_CLIP_SIZE);
    for c in clips {
        let mut obj = [0u8; ANIM_CLIP_SIZE];
        obj[0x04..0x08].copy_from_slice(&(c.channels.len() as u32).to_be_bytes());
        obj[0x0c..0x10].copy_from_slice(&(c.constant_channels.len() as u32).to_be_bytes());
        obj[0x14..0x18].copy_from_slice(&c.start_time.to_be_bytes());
        obj[0x18..0x1c].copy_from_slice(&c.end_time.to_be_bytes());
        clip_objs.extend_from_slice(&obj);
    }

    // L[4]: PAnimationConstantChannel
    let mut cc_objs = Vec::with_capacity(flat_cc.len() * ANIM_CONST_CHANNEL_SIZE);
    for cc in &flat_cc {
        let mut obj = [0u8; ANIM_CONST_CHANNEL_SIZE];
        obj[0x18..0x1c].copy_from_slice(&cc.target_bone_index.to_be_bytes());
        obj[0x20..0x24].copy_from_slice(&(cc.interp as i32).to_be_bytes());
        for i in 0..4 {
            obj[0x24 + i * 4..0x28 + i * 4].copy_from_slice(&cc.value[i].to_be_bytes());
        }
        cc_objs.extend_from_slice(&obj);
    }

    // L[5]: PAnimationSet
    let mut set_obj = [0u8; ANIM_SET_SIZE];
    set_obj[0x04..0x08].copy_from_slice(&(clips.len() as u32).to_be_bytes());

    // User fixups (1-based: 1=Translation, 2=Rotation, 3=Scale)
    let mut uf_data = Vec::new();
    let mut uf_recs = Vec::new();
    for tok in ["Translation", "Rotation", "Scale"] {
        let off = uf_data.len() as u32;
        let len = tok.len() as u32 + 1;
        uf_data.extend_from_slice(tok.as_bytes());
        uf_data.push(0);
        uf_recs.extend_from_slice(&1u32.to_be_bytes());
        uf_recs.extend_from_slice(&len.to_be_bytes());
        uf_recs.extend_from_slice(&off.to_be_bytes());
    }

    // Build pointer_fixups: 0x78 (m_times -> list 2) + 0x69 (ch m_keyType) + 0x69 (cc m_keyType)
    let mut pf = Vec::new();
    let encode_keytype_block = |out: &mut Vec<u8>, keys: &[PhyreKeyType]| {
        if keys.is_empty() {
            return;
        }
        let bm_len = keys.len().div_ceil(8);
        out.push(0x69);
        out.push(0x06); // field_delta
        out.push(0x00);
        for (uf_idx, kt) in [
            (1u32, PhyreKeyType::Translation),
            (2u32, PhyreKeyType::Rotation),
            (3u32, PhyreKeyType::Scale),
        ] {
            let mut bm = vec![0u8; bm_len];
            let mut any = false;
            for (i, &k) in keys.iter().enumerate() {
                if k == kt {
                    bm[i >> 3] |= 1 << (i & 7);
                    any = true;
                }
            }
            if any {
                out.push(0x04);
                write_uleb128(out, uf_idx);
                out.extend_from_slice(&bm);
            }
        }
    };

    if !flat_ch.is_empty() {
        pf.push(0x78);
        pf.push(0x00);
        write_uleb128(&mut pf, 2); // list 2 = PAnimationChannelTimes
        for i in 0..flat_ch.len() {
            write_uleb128(&mut pf, i as u32);
        }
        let ch_keys: Vec<_> = flat_ch.iter().map(|c| c.key_type).collect();
        encode_keytype_block(&mut pf, &ch_keys);
    }
    if !flat_cc.is_empty() {
        let cc_keys: Vec<_> = flat_cc.iter().map(|c| c.key_type).collect();
        encode_keytype_block(&mut pf, &cc_keys);
    }

    // Build array_fixups for lists 0 (ch), 2 (times), 3 (clip)
    let mut af = Vec::new();
    if !flat_ch.is_empty() {
        af.push(0x09);
        af.push(0x29); // +0x14
        af.push(0x03);
        write_uleb128(&mut af, ch_name_off);
        af.push(0x00);

        af.push(0x00);
        af.push(0x59); // +0x2c
        for (cv, ov) in &ch_val_pairs {
            write_uleb128(&mut af, *cv);
            write_uleb128(&mut af, *ov);
        }

        af.push(0x00);
        af.push(0x11); // +0x08
        for (cv, ov) in &times_pairs {
            write_uleb128(&mut af, *cv);
            write_uleb128(&mut af, *ov);
        }
    }
    if !clips.is_empty() {
        af.push(0x08);
        af.push(0x39); // +0x1c
        for &off in &clip_name_offs {
            write_uleb128(&mut af, off);
        }
    }

    struct ListSpec<'a> {
        class_id: u32,
        count: u32,
        objs: &'a [u8],
        arrs: &'a [u8],
        af_count: u32,
    }

    let lists_spec = [
        ListSpec {
            class_id: 1,
            count: flat_ch.len() as u32,
            objs: &ch_objs,
            arrs: &ch_arrs,
            af_count: (flat_ch.len() * 2) as u32,
        },
        ListSpec {
            class_id: 2,
            count: 0,
            objs: &[],
            arrs: &[],
            af_count: 0,
        },
        ListSpec {
            class_id: 3,
            count: flat_ch.len() as u32,
            objs: &times_objs,
            arrs: &times_arrs,
            af_count: flat_ch.len() as u32,
        },
        ListSpec {
            class_id: 4,
            count: clips.len() as u32,
            objs: &clip_objs,
            arrs: &clip_arrs,
            af_count: clips.len() as u32,
        },
        ListSpec {
            class_id: 5,
            count: flat_cc.len() as u32,
            objs: &cc_objs,
            arrs: &[],
            af_count: 0,
        },
        ListSpec {
            class_id: 6,
            count: 1,
            objs: &set_obj,
            arrs: &[],
            af_count: 0,
        },
    ];

    let total_data: usize = lists_spec.iter().map(|s| s.objs.len() + s.arrs.len()).sum();
    let mut hdr = vec![0u8; PHYR_HEADER_MIN_SIZE];
    hdr[0x00..0x04].copy_from_slice(PHYR_MAGIC);
    hdr[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
    hdr[0x08..0x0c].copy_from_slice(&(ns.len() as u32).to_be_bytes());
    hdr[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
    hdr[0x10..0x14].copy_from_slice(&(lists_spec.len() as u32).to_be_bytes());
    hdr[0x14..0x18].copy_from_slice(&(af.len() as u32).to_be_bytes());
    hdr[0x1c..0x20].copy_from_slice(&(pf.len() as u32).to_be_bytes());
    hdr[0x30..0x34].copy_from_slice(&3u32.to_be_bytes());
    hdr[0x34..0x38].copy_from_slice(&(uf_data.len() as u32).to_be_bytes());
    hdr[0x38..0x3c].copy_from_slice(&(total_data as u32).to_be_bytes());
    let _ = (USER_FIXUP_RECORD_SIZE, HEADER_CLASS_CHILD_SIZE);

    let mut out = hdr;
    out.extend_from_slice(&ns);
    for s in &lists_spec {
        let mut lh = [0u8; INSTANCE_LIST_HEADER_SIZE];
        lh[0x00..0x04].copy_from_slice(&s.class_id.to_be_bytes());
        lh[0x04..0x08].copy_from_slice(&s.count.to_be_bytes());
        lh[0x08..0x0c].copy_from_slice(&((s.objs.len() + s.arrs.len()) as u32).to_be_bytes());
        lh[0x0c..0x10].copy_from_slice(&(s.objs.len() as u32).to_be_bytes());
        lh[0x10..0x14].copy_from_slice(&(s.arrs.len() as u32).to_be_bytes());
        lh[0x18..0x1c].copy_from_slice(&s.af_count.to_be_bytes());
        out.extend_from_slice(&lh);
    }
    for s in &lists_spec {
        out.extend_from_slice(s.objs);
        out.extend_from_slice(s.arrs);
    }
    out.extend_from_slice(&uf_data);
    out.extend_from_slice(&uf_recs);
    out.extend_from_slice(&pf);
    out.extend_from_slice(&af);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phyre_common::{mat4_transform_point, quat_to_mat4_row};
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn row_vector_quaternion_matrix_and_trs_round_trip() {
        let s = (FRAC_PI_2 * 0.5).sin();
        let c = (FRAC_PI_2 * 0.5).cos();
        let q_z90 = [0.0, 0.0, s, c];
        let m = quat_to_mat4_row(q_z90);
        let p = mat4_transform_point(&m, [1.0, 0.0, 0.0]);
        assert!(p[0].abs() < 1e-5 && (p[1] - 1.0).abs() < 1e-5 && p[2].abs() < 1e-5);

        let tf = PhyreTransform {
            translation: [0.12, 1.26, -0.04],
            rotation: crate::phyre_common::quat_normalize([0.15, -0.22, -0.18, 0.95]),
            scale: [1.0, 1.25, 0.85],
        };
        let mat = tf.to_mat4();
        let back = PhyreTransform::from_mat4(&mat);
        for i in 0..3 {
            assert!((tf.translation[i] - back.translation[i]).abs() < 1e-5);
            assert!((tf.scale[i] - back.scale[i]).abs() < 1e-5);
        }
        let dot: f32 = (0..4).map(|i| tf.rotation[i] * back.rotation[i]).sum();
        assert!((dot.abs() - 1.0).abs() < 1e-5);
    }

    #[test]
    fn parses_synthetic_ags_with_array_fixup_clip_order_and_simd_padding() {
        let ch_t = PhyreAnimChannel {
            target_bone_index: 2,
            key_type: PhyreKeyType::Translation,
            interp: PhyreAnimInterp::Linear,
            times: vec![0.0, 1.0],
            values: vec![[0.0, 0.0, 0.0, 0.0], [2.0, 4.0, 6.0, 0.0]],
        };
        let q0 = [0.0, 0.0, 0.0, 1.0];
        let q1 = [0.0, (FRAC_PI_2 * 0.5).sin(), 0.0, (FRAC_PI_2 * 0.5).cos()];
        // Negate q1 to verify shortest-arc dot < 0 flip during slerp!
        let q1_neg = [-q1[0], -q1[1], -q1[2], -q1[3]];
        let ch_r = PhyreAnimChannel {
            target_bone_index: 2,
            key_type: PhyreKeyType::Rotation,
            interp: PhyreAnimInterp::Slerp,
            times: vec![0.0, 1.0],
            values: vec![q0, q1_neg],
        };
        let cc_s = PhyreAnimConstantChannel {
            target_bone_index: 2,
            key_type: PhyreKeyType::Scale,
            interp: PhyreAnimInterp::Linear,
            value: [1.5, 1.5, 1.5, 1.5],
        };

        let raw = build_synthetic_phyre_anim(&[
            SyntheticAnimClipDesc {
                name: "./test/clip_first",
                start_time: 0.0,
                end_time: 1.0,
                channels: &[ch_t, ch_r],
                constant_channels: &[cc_s],
            },
            SyntheticAnimClipDesc {
                name: "./test/clip_second",
                start_time: 0.0,
                end_time: 0.5,
                channels: &[],
                constant_channels: &[],
            },
        ]);

        assert!(is_phyre_anim(&raw));
        let set = decode_phyre_anim(&raw).unwrap();
        assert_eq!(set.clips.len(), 2);
        // Must match array_fixups order, NOT reversed raw buffer order!
        assert_eq!(set.clips[0].name, "./test/clip_first");
        assert_eq!(set.clips[0].short_name(), "clip_first");
        assert_eq!(set.clips[1].name, "./test/clip_second");
        assert_eq!(set.clips[0].channels.len(), 2);
        assert_eq!(set.clips[0].channels[0].key_type, PhyreKeyType::Translation);
        assert_eq!(set.clips[0].channels[1].key_type, PhyreKeyType::Rotation);
        assert_eq!(set.clips[0].channels[0].times, vec![0.0, 1.0]);
        assert_eq!(set.clips[0].constant_channels.len(), 1);
        assert_eq!(
            set.clips[0].constant_channels[0].key_type,
            PhyreKeyType::Scale
        );

        let default_pose = vec![PhyreTransform::IDENTITY; 4];
        // Sample halfway (t=0.5), and also looped (t=1.5 == t=0.5).
        let p_mid = set.clips[0].evaluate_pose(&default_pose, 0.5, false);
        let p_loop = set.clips[0].evaluate_pose(&default_pose, 1.5, true);
        assert_eq!(p_mid[2].translation, [1.0, 2.0, 3.0]);
        assert_eq!(p_loop[2].translation, [1.0, 2.0, 3.0]);
        assert_eq!(p_mid[2].scale, [1.5, 1.5, 1.5]);
        // Shortest-arc slerp from identity to 90° Y (even with negated target quat) -> 45° Y
        let half_ang = FRAC_PI_2 * 0.25;
        assert!((p_mid[2].rotation[1] - half_ang.sin()).abs() < 1e-4);
        assert!((p_mid[2].rotation[3] - half_ang.cos()).abs() < 1e-4);
        // Untargeted bone stays identity
        assert_eq!(p_mid[0], PhyreTransform::IDENTITY);

        // Clamped past end
        let p_clamped = set.clips[0].evaluate_pose(&default_pose, 5.0, false);
        assert_eq!(p_clamped[2].translation, [2.0, 4.0, 6.0]);
    }

    #[test]
    fn blends_poses_and_layers_partial_face_overrides() {
        let a = vec![
            PhyreTransform {
                translation: [0.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
            PhyreTransform {
                translation: [0.0, 1.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
        ];
        let b = vec![
            PhyreTransform {
                translation: [4.0, 0.0, 0.0],
                rotation: [0.0, 0.0, 0.0, -1.0], // equivalent to identity
                scale: [2.0, 2.0, 2.0],
            },
            PhyreTransform {
                translation: [0.0, 3.0, 0.0],
                rotation: [0.0, 0.0, 0.0, 1.0],
                scale: [1.0, 1.0, 1.0],
            },
        ];
        let mid = blend_poses(&a, &b, 0.5, PhyreAnimEase::Linear);
        assert!((mid[0].translation[0] - 2.0).abs() < 1e-5);
        assert!((mid[0].scale[0] - 1.5).abs() < 1e-5);
        assert!((mid[0].rotation[3].abs() - 1.0).abs() < 1e-5);

        let eased = blend_poses(&a, &b, 0.5, PhyreAnimEase::EaseInOut);
        assert!((eased[0].translation[0] - 2.0).abs() < 1e-5);
        let ease_in = blend_poses(&a, &b, 0.5, PhyreAnimEase::EaseIn);
        assert!((ease_in[0].translation[0] - 0.5).abs() < 1e-5); // 0.5^3 * 4 = 0.5

        // Partial override layers only animated eye/mouth bone (bone 1) onto base pose (bone 0 kept!)
        let eye_clip = PhyreAnimationClip {
            name: "expr_eye".into(),
            start_time: 0.0,
            end_time: 0.4,
            channels: vec![PhyreAnimChannel {
                target_bone_index: 1,
                key_type: PhyreKeyType::Translation,
                interp: PhyreAnimInterp::Linear,
                times: vec![0.0, 0.4],
                values: vec![[0.0, 5.0, 0.0, 0.0], [0.0, 9.0, 0.0, 0.0]],
            }],
            constant_channels: vec![PhyreAnimConstantChannel {
                target_bone_index: 0,
                key_type: PhyreKeyType::Translation,
                interp: PhyreAnimInterp::Linear,
                value: [99.0, 99.0, 99.0, 0.0],
            }],
        };
        let mut layered = a.clone();
        eye_clip.apply_animated_only(&mut layered, 0.2, false);
        assert_eq!(layered[0].translation, [0.0, 0.0, 0.0]); // constant channel skipped!
        assert!((layered[1].translation[1] - 7.0).abs() < 1e-5);

        // Masked layer blending at 0.5 weight
        let mut mask = vec![PhyreBoneMask::default(); 2];
        mask[1].translation = true;
        let mut target = a.clone();
        blend_pose_layer(&mut target, &b, &mask, 0.5);
        assert_eq!(target[0].translation, [0.0, 0.0, 0.0]);
        assert!((target[1].translation[1] - 2.0).abs() < 1e-5);
    }

    #[test]
    fn parses_keytype_fixup_0x68_and_0x69_modes_0x02_0x03_u8_and_uleb128() {
        use crate::phyre_common::{PhyrHeader, PhyrUserFixup};

        let container = PhyrContainer {
            data: Vec::new(),
            header: PhyrHeader {
                header_size: 0,
                namespace_size: 0,
                instance_list_count: 0,
                array_fixup_size: 0,
                array_fixup_count: 0,
                pointer_fixup_size: 0,
                pointer_fixup_count: 0,
                pointer_array_fixup_size: 0,
                pointer_array_fixup_count: 0,
                pointers_in_arrays_count: 0,
                user_fixup_count: 3,
                user_fixup_data_size: 0,
                total_data_size: 0,
                header_class_instance_count: 0,
                header_class_child_count: 0,
                vram_buffer_size: 0,
            },
            classes: Vec::new(),
            lists: Vec::new(),
            user_fixups: vec![
                PhyrUserFixup {
                    kind_or_type_id: 1,
                    byte_len: 9,
                    token: "Rotation".into(),
                    import_index: None,
                },
                PhyrUserFixup {
                    kind_or_type_id: 1,
                    byte_len: 6,
                    token: "Scale".into(),
                    import_index: None,
                },
                PhyrUserFixup {
                    kind_or_type_id: 1,
                    byte_len: 12,
                    token: "Translation".into(),
                    import_index: None,
                },
            ],
            pointer_array_fixups_range: (0, 0),
            pointer_fixups_range: (0, 0),
            array_fixups_range: (0, 0),
            vram_range: (0, 0),
        };

        // 1. Direct `0x68` list for small channel counts (e.g. MANA_*_hair).
        let pf_68 = [0x68u8, 0x06, 0x00, 1, 2, 1, 3, 2, 1];
        let (kt_68, end_68) = parse_keytype_fixup(&pf_68, 0, 6, &container).unwrap();
        assert_eq!(end_68, pf_68.len());
        assert_eq!(
            kt_68,
            vec![
                Some(PhyreKeyType::Rotation),
                Some(PhyreKeyType::Scale),
                Some(PhyreKeyType::Rotation),
                Some(PhyreKeyType::Translation),
                Some(PhyreKeyType::Scale),
                Some(PhyreKeyType::Rotation),
            ]
        );

        // 2. `0x69` modes `0x02` + `0x03` with `count <= 256` (raw `u8` indices >= 0x80).
        let pf_u8 = [
            0x69u8, 0x06, 0x00, // header
            0x03, 1, 3, 0x02, 0x80, 0xa7, // Rotation except {2, 128, 167}
            0x02, 2, 2, 0x80, 0xa7, // Scale list {128, 167}
            0x02, 3, 1, 0x02, // Translation list {2}
        ];
        let (kt_u8, end_u8) = parse_keytype_fixup(&pf_u8, 0, 200, &container).unwrap();
        assert_eq!(end_u8, pf_u8.len());
        assert_eq!(kt_u8[2], Some(PhyreKeyType::Translation));
        assert_eq!(kt_u8[128], Some(PhyreKeyType::Scale));
        assert_eq!(kt_u8[167], Some(PhyreKeyType::Scale));
        assert_eq!(kt_u8[0], Some(PhyreKeyType::Rotation));
        assert_eq!(kt_u8[199], Some(PhyreKeyType::Rotation));

        // 3. `0x69` mode `0x02` with `count > 256` (ULEB128 indices >= 0x80, e.g. ADV_A_AYAS_CLO_A_body).
        let mut pf_uleb = vec![
            0x69u8, 0x06, 0x00, // header
            0x03, 1, 2, 0x1c, 0x9d, 0x01, // Rotation except {28, 157}
            0x02, 3, 2, 0x1c, 0x9d, 0x01, // Translation list {28, 157}
        ];
        let (kt_uleb, end_uleb) = parse_keytype_fixup(&pf_uleb, 0, 300, &container).unwrap();
        assert_eq!(end_uleb, pf_uleb.len());
        assert_eq!(kt_uleb[28], Some(PhyreKeyType::Translation));
        assert_eq!(kt_uleb[157], Some(PhyreKeyType::Translation));
        assert_eq!(kt_uleb[158], Some(PhyreKeyType::Rotation));
        // Duplicate index inside mode `0x02` must fail cleanly.
        pf_uleb.pop();
        assert!(parse_keytype_fixup(&pf_uleb, 0, 300, &container).is_none());
    }
}
