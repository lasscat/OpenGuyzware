use super::GEN3_CAMERA_ASPECT;
use crate::assets::Gen3PhyreModelBundle;
use crate::assets::Gen3PhyreMotionBundle;
use crate::assets::Gen3PhyrePartRole;
use crate::portrait::smoothstep01;
use crate::profile::PSP_VIRTUAL_HEIGHT;
use crate::profile::PSP_VIRTUAL_WIDTH;
use ogw_gfx::blend_pose_layer;
use ogw_gfx::blend_poses;
use ogw_gfx::DecodedGim;
use ogw_gfx::Mat4;
use ogw_gfx::PhyreAnimEase;
use ogw_gfx::PhyreAnimationSet;
use ogw_gfx::PhyreCamera;
use ogw_gfx::PhyreCameraParams;
use ogw_gfx::PhyreTransform;
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::sync::Arc;

/// Evaluated FK world matrices for one multi-part Gen 3.0 PhyreEngine actor rig.
#[derive(Debug, Clone, Default)]
pub struct EvaluatedGen3ActorRig {
    pub body_world: Option<Vec<Mat4>>,
    pub head_world: Option<Mat4>,
    pub hair_world: Option<Vec<Mat4>>,
    pub face_world: Option<Vec<Mat4>>,
    pub accessory_roots: Vec<Mat4>,
}

/// Center-anchored 2D Chat-ADV panel state (`script_chat_bg` slot 99 / `script_character` slot 0)
/// stored in native `1280×720` coordinates with explicit virtual `480×272` projection helper.
#[derive(Debug, Clone)]
pub struct Gen3ChatPanelState {
    pub slot: u16,
    pub visible: bool,
    pub image_id: i32,
    pub center_x_1280: f32,
    pub center_y_1280: f32,
    pub native_w: f32,
    pub native_h: f32,
    pub scale_pct: f32,
    pub alpha: f32,
    pub texture_path: Option<String>,
    pub texture: Option<Arc<Vec<DecodedGim>>>,
}

impl Gen3ChatPanelState {
    /// Returns the panel rectangle `[x, y, w, h]` in native `1280×720` virtual coordinates,
    /// centered at `(center_x_1280, center_y_1280)`.
    pub fn rect_1280(&self) -> [f32; 4] {
        let s = (self.scale_pct / 100.0).max(0.01);
        let w = self.native_w * s;
        let h = self.native_h * s;
        [
            self.center_x_1280 - w * 0.5,
            self.center_y_1280 - h * 0.5,
            w,
            h,
        ]
    }

    /// Returns the panel rectangle `[x, y, w, h]` mapped into compositor `480×272` virtual coordinates.
    pub fn rect_virtual(&self) -> [f32; 4] {
        let [x, y, w, h] = self.rect_1280();
        let sx = PSP_VIRTUAL_WIDTH as f32 / 1280.0;
        let sy = PSP_VIRTUAL_HEIGHT as f32 / 720.0;
        [x * sx, y * sy, w * sx, h * sy]
    }
}

/// Maps a Gen 3.0 `OP 1009` Japanese stage name or `ENV_FREE_PHOTO_SESSION` / `free_photo_bg_image`
/// alias to its canonical `RESOURCE.DAT/stage.dat/<stem>.dat` container stem.
pub fn gen3_stage_bundle_for_name(name: &str) -> Option<&'static str> {
    let trimmed = name.trim();
    match trimmed {
        "山" => return Some("stage007_mountain"),
        "洋館" => return Some("stage006_gosic"),
        "神社" => return Some("stage012_temple"),
        "教会" => return Some("stage014_church"),
        "教室" => return Some("stage001_classroom"),
        "花見" => return Some("stage013_cherry"),
        _ => {}
    }
    let norm = trimmed
        .to_ascii_lowercase()
        .trim_end_matches(".phyre")
        .trim_end_matches(".dds")
        .trim_end_matches(".dae")
        .trim_end_matches(".dat")
        .to_string();
    match norm.as_str() {
        "stage001_classroom" => Some("stage001_classroom"),
        "stage001_classroom_e" => Some("stage001_classroom_e"),
        "stage002_myroom" => Some("stage002_myroom"),
        "stage002_myroom_n" => Some("stage002_myroom_n"),
        "stage003_park" => Some("stage003_park"),
        "stage003_park_e" => Some("stage003_park_e"),
        "stage004_city" => Some("stage004_city"),
        "stage004_city_n" | "stage004_city_n_w" => Some("stage004_city_n"),
        "stage005_sea" => Some("stage005_sea"),
        "stage005_sea_e" => Some("stage005_sea_e"),
        "stage005_sea_w" => Some("stage005_sea_w"),
        "stage005_sea_we" | "stage005_sea_e_w" => Some("stage005_sea_we"),
        "stage006_gosic" => Some("stage006_gosic"),
        "stage006_gosic_n" => Some("stage006_gosic_n"),
        "stage007_mountain" | "stage007_maunten" => Some("stage007_mountain"),
        "stage008_pool" => Some("stage008_pool"),
        "stage009_akiba" => Some("stage009_akiba"),
        "stage010_stage1" => Some("stage010_stage1"),
        "stage011_stage2" => Some("stage011_stage2"),
        "stage012_temple" | "stage14_temple" => Some("stage012_temple"),
        "stage013_cherry" | "stage15_cherry" => Some("stage013_cherry"),
        "stage013_cherry_l" | "stage15_cherry_l" => Some("stage013_cherry_l"),
        "stage014_church" | "stage16_church" => Some("stage014_church"),
        "stage015_studio" | "stage17_studio" => Some("stage015_studio"),
        "stage015_studio_q" | "stage17_studio_q" => Some("stage015_studio_q"),
        "stage016_photostudio" | "stage17_photostudio" => Some("stage016_photostudio"),
        "stagexxx_2d_floor" => Some("stagexxx_2d_floor"),
        _ => None,
    }
}

/// Applies verified `OP 1007` motion name typo aliases in `BLJS-10238`.
pub fn gen3_motion_name_alias(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("KAN_A1_C_DAT") {
        "KAN_A1_C"
    } else {
        trimmed
    }
}

/// Applies verified `OP 1023` facial expression typo aliases in `BLJS-10238`.
pub fn gen3_face_expr_alias(name: &str) -> &str {
    let trimmed = name.trim();
    if trimmed.eq_ignore_ascii_case("ayase_unique") {
        "ayase_unipue"
    } else {
        trimmed
    }
}

pub(super) fn find_gen3_anim_clip<'a>(
    anim_set: &'a PhyreAnimationSet,
    stem: &str,
    part_suffix: &str,
) -> Option<&'a ogw_gfx::PhyreAnimationClip> {
    if stem.trim().is_empty() {
        return None;
    }
    let candidates = [
        format!("{stem}_{part_suffix}"),
        stem.to_string(),
        format!("./ADV/exp/{stem}_{part_suffix}"),
    ];
    for c in &candidates {
        if let Some(found) = anim_set.find_clip(c) {
            return Some(found);
        }
    }
    let low_stem = stem.to_ascii_lowercase();
    let low_suffix = part_suffix.to_ascii_lowercase();
    let low_part = format!("{low_stem}_{low_suffix}");
    if let Some(exact) = anim_set.clips.iter().find(|c| {
        let sn = c.short_name().to_ascii_lowercase();
        sn == low_part || sn == low_stem
    }) {
        return Some(exact);
    }
    // Fallback for costume-suffixed clips (e.g. `AYA_C2` -> `./ADV/exp/AYA_C2_clo_a_body`)
    // when no exact match exists. Pick the shortest matching basename deterministically.
    let prefix = format!("{low_stem}_");
    let suffix = format!("_{low_suffix}");
    anim_set
        .clips
        .iter()
        .filter(|c| {
            let sn = c.short_name().to_ascii_lowercase();
            sn.starts_with(&prefix) && sn.ends_with(&suffix)
        })
        .min_by_key(|c| c.short_name().len())
}

fn find_gen3_face_clip<'a>(
    anim_set: &'a PhyreAnimationSet,
    expr_name: &str,
    layer_suffix: &str,
) -> Option<&'a ogw_gfx::PhyreAnimationClip> {
    let base = gen3_face_expr_alias(expr_name);
    let mut base_candidates = vec![base.to_string()];
    let pairs = [
        ("normal", "nomal"),
        ("nomal", "normal"),
        ("laugh", "laght"),
        ("laght", "laugh"),
        ("serious", "seriou"),
        ("seriou", "serious"),
        ("unique", "unipue"),
        ("unipue", "unique"),
    ];
    for (from, to) in pairs {
        if base.contains(from) {
            base_candidates.push(base.replace(from, to));
        }
    }
    for b in base_candidates {
        let target = format!("{b}{layer_suffix}");
        if let Some(clip) = anim_set.find_clip(&target) {
            return Some(clip);
        }
    }
    None
}

/// Cached resolved idle clip identifiers stored per actor key on [`Gen3SubsystemState`]
/// so `BEHAVE -> IDLE` transitions preserve exact CSV-resolved clips without altering
/// [`Gen3ActorState`]'s public struct layout.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Gen3IdleClipCache {
    pub clip_stem: Option<String>,
    pub body_clip: Option<String>,
    pub hair_clip: Option<String>,
}

/// Single active Gen 3.0 PS3 PhyreEngine 3D actor tracked via `OP 1003..1028`.
#[derive(Debug, Clone)]
pub struct Gen3ActorState {
    pub name: String,
    pub visible: bool,
    pub x_offset: f32,
    pub yaw_rad: f32,
    pub scale: f32,
    pub motion_id: Option<i32>,
    pub motion_name: Option<String>,
    pub motion_is_behave: bool,
    pub idle_motion_name: Option<String>,
    pub motion_bundle_name: Option<String>,
    pub motion_bundle: Option<Arc<Gen3PhyreMotionBundle>>,
    pub active_body_clip: Option<String>,
    pub active_hair_clip: Option<String>,
    pub clip_time_secs: f32,
    pub prev_body_pose: Option<Vec<PhyreTransform>>,
    pub prev_hair_pose: Option<Vec<PhyreTransform>>,
    pub blend_elapsed_secs: f32,
    pub blend_duration_secs: f32,
    pub blend_ease: PhyreAnimEase,
    pub expression: Option<String>,
    pub face_clip_name: Option<String>,
    pub face_clip_time_secs: f32,
    pub blink_timer_secs: f32,
    pub costume_var: Option<String>,
    pub costume_labels: Vec<String>,
    pub bundle_name: Option<String>,
    pub bundle: Option<Arc<Gen3PhyreModelBundle>>,
    pub accessories: Vec<Arc<Gen3PhyreModelBundle>>,
    pub fallback_sprite_slot: Option<u16>,
}

impl Gen3ActorState {
    /// Advances real-time `.ags.phyre` skeletal playback, cross-fade blending, blink, and
    /// `BEHAVE -> IDLE` return transitions.
    pub fn advance_animation(&mut self, dt: f32, mouth_open: f32) {
        self.advance_animation_with_idle(dt, mouth_open, None);
    }

    pub(crate) fn advance_animation_with_idle(
        &mut self,
        dt: f32,
        _mouth_open: f32,
        idle_cache: Option<&Gen3IdleClipCache>,
    ) {
        if !self.visible || dt <= 0.0 {
            return;
        }
        self.clip_time_secs += dt;
        self.face_clip_time_secs += dt;
        self.blink_timer_secs = (self.blink_timer_secs + dt) % 4.2;

        if self.blend_duration_secs > 0.0 && self.blend_elapsed_secs < self.blend_duration_secs {
            self.blend_elapsed_secs = (self.blend_elapsed_secs + dt).min(self.blend_duration_secs);
            if self.blend_elapsed_secs >= self.blend_duration_secs {
                self.prev_body_pose = None;
                self.prev_hair_pose = None;
            }
        }

        if self.motion_is_behave {
            let clip_dur = self
                .motion_bundle
                .as_ref()
                .and_then(|mb| mb.body_anim.as_ref())
                .and_then(|a| {
                    self.active_body_clip
                        .as_deref()
                        .and_then(|n| a.find_clip(n))
                })
                .map(|c| c.duration());
            if let Some(dur) = clip_dur {
                if dur > 0.0 && self.clip_time_secs >= dur {
                    let (next_body, next_hair) = if let Some(ref mb) = self.motion_bundle {
                        let body = mb.body_anim.as_ref().and_then(|body_set| {
                            idle_cache
                                .and_then(|c| c.body_clip.as_deref())
                                .and_then(|n| body_set.find_clip(n))
                                .or_else(|| {
                                    idle_cache.and_then(|c| c.clip_stem.as_deref()).and_then(
                                        |stem| find_gen3_anim_clip(body_set, stem, "body"),
                                    )
                                })
                                .or_else(|| {
                                    self.idle_motion_name.as_deref().and_then(|stem| {
                                        find_gen3_anim_clip(body_set, stem, "body")
                                    })
                                })
                                .map(|c| c.name.clone())
                        });
                        let hair = mb.hair_anim.as_ref().and_then(|hair_set| {
                            idle_cache
                                .and_then(|c| c.hair_clip.as_deref())
                                .and_then(|n| hair_set.find_clip(n))
                                .or_else(|| {
                                    idle_cache.and_then(|c| c.clip_stem.as_deref()).and_then(
                                        |stem| find_gen3_anim_clip(hair_set, stem, "hair"),
                                    )
                                })
                                .or_else(|| {
                                    self.idle_motion_name.as_deref().and_then(|stem| {
                                        find_gen3_anim_clip(hair_set, stem, "hair")
                                    })
                                })
                                .map(|c| c.name.clone())
                        });
                        (body, hair)
                    } else {
                        (None, None)
                    };

                    if next_body.is_some() || next_hair.is_some() {
                        let prev_body = self.sample_current_body_pose();
                        let prev_hair = self.sample_current_hair_pose();
                        self.prev_body_pose = prev_body;
                        self.prev_hair_pose = prev_hair;
                        self.blend_elapsed_secs = 0.0;
                        self.blend_duration_secs = 0.25;
                        self.blend_ease = PhyreAnimEase::EaseInOut;
                        if let Some(idle_name) = self
                            .idle_motion_name
                            .clone()
                            .or_else(|| idle_cache.and_then(|c| c.clip_stem.clone()))
                        {
                            self.motion_name = Some(idle_name);
                        }
                        self.motion_is_behave = false;
                        self.motion_id = Some(0);
                        self.clip_time_secs = 0.0;
                        if let Some(b) = next_body {
                            self.active_body_clip = Some(b);
                        }
                        if let Some(h) = next_hair {
                            self.active_hair_clip = Some(h);
                        }
                    } else {
                        // Never snap into an unrigged T/A-pose when no idle clip can be resolved:
                        // hold the final frame of the current clip instead.
                        self.clip_time_secs = dur;
                    }
                }
            }
        }
    }

    /// Snapshots the currently evaluated body and hair poses and begins a smooth cross-fade
    /// transition into the next animation clip.
    pub fn begin_pose_crossfade(&mut self, duration_secs: f32, ease: PhyreAnimEase) {
        self.prev_body_pose = self.sample_current_body_pose();
        self.prev_hair_pose = self.sample_current_hair_pose();
        self.blend_elapsed_secs = 0.0;
        self.blend_duration_secs = duration_secs.max(0.0);
        self.blend_ease = ease;
    }

    fn blend_progress(&self) -> f32 {
        if self.blend_duration_secs <= 1e-6 || self.blend_elapsed_secs >= self.blend_duration_secs {
            1.0
        } else {
            (self.blend_elapsed_secs / self.blend_duration_secs).clamp(0.0, 1.0)
        }
    }

    pub(super) fn sample_current_body_pose(&self) -> Option<Vec<PhyreTransform>> {
        let bundle = self.bundle.as_ref()?;
        let body_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Body)?;
        let skel = body_part.mesh.skeleton.as_ref()?;
        let default_trs = skel.default_trs();
        let mut pose = if let (Some(mb), Some(clip_name)) = (
            self.motion_bundle.as_ref(),
            self.active_body_clip.as_deref(),
        ) {
            if let Some(clip) = mb.body_anim.as_ref().and_then(|a| a.find_clip(clip_name)) {
                clip.evaluate_pose(&default_trs, self.clip_time_secs, !self.motion_is_behave)
            } else {
                default_trs
            }
        } else {
            default_trs
        };
        if let Some(ref prev) = self.prev_body_pose {
            let t = self.blend_progress();
            if t < 1.0 {
                pose = blend_poses(prev, &pose, t, self.blend_ease);
            }
        }
        Some(pose)
    }

    pub(super) fn sample_current_hair_pose(&self) -> Option<Vec<PhyreTransform>> {
        let bundle = self.bundle.as_ref()?;
        let hair_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Hair)?;
        let skel = hair_part.mesh.skeleton.as_ref()?;
        let default_trs = skel.default_trs();
        let mut pose = if let (Some(mb), Some(clip_name)) = (
            self.motion_bundle.as_ref(),
            self.active_hair_clip.as_deref(),
        ) {
            if let Some(clip) = mb.hair_anim.as_ref().and_then(|a| a.find_clip(clip_name)) {
                clip.evaluate_pose(&default_trs, self.clip_time_secs, !self.motion_is_behave)
            } else {
                default_trs
            }
        } else {
            default_trs
        };
        if let Some(ref prev) = self.prev_hair_pose {
            let t = self.blend_progress();
            if t < 1.0 {
                pose = blend_poses(prev, &pose, t, self.blend_ease);
            }
        }
        Some(pose)
    }

    /// Evaluates hierarchical FK poses across `body`, `hair` (attached to `body::head`),
    /// `face` (attached to `body::head`, layering `base` + blink `_eye` + lip-sync `_mouth`),
    /// and any `+<bone>` accessories.
    pub fn evaluate_rig_poses(&self, mouth_open: f32) -> EvaluatedGen3ActorRig {
        let mut out = EvaluatedGen3ActorRig::default();
        let Some(ref bundle) = self.bundle else {
            return out;
        };
        let body_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Body);
        let hair_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Hair);
        let face_part = bundle
            .parts
            .iter()
            .find(|p| p.role == Gen3PhyrePartRole::Face);

        if let Some(bp) = body_part {
            if let Some(ref skel) = bp.mesh.skeleton {
                let pose = self.sample_current_body_pose();
                let wm = skel.compute_world_matrices(pose.as_deref(), None);
                out.head_world = skel.find_bone_world_matrix(&wm, "head");
                out.body_world = Some(wm);
            }
        }

        if let Some(hp) = hair_part {
            if let Some(ref skel) = hp.mesh.skeleton {
                let pose = self.sample_current_hair_pose();
                let wm = skel.compute_world_matrices(pose.as_deref(), out.head_world.as_ref());
                out.hair_world = Some(wm);
            }
        }

        if let Some(fp) = face_part {
            if let Some(ref skel) = fp.mesh.skeleton {
                let default_trs = skel.default_trs();
                let mut pose = default_trs.clone();
                if let (Some(mb), Some(expr)) =
                    (self.motion_bundle.as_ref(), self.face_clip_name.as_deref())
                {
                    if let Some(ref face_set) = mb.face_anim {
                        if let Some(base_clip) = find_gen3_face_clip(face_set, expr, "") {
                            base_clip.apply_to_pose(&mut pose, self.face_clip_time_secs, false);
                        }
                        // Periodic natural eye blink (~every 4.2 s, 0.22 s pulse) layered over base.
                        if self.blink_timer_secs < 0.22 {
                            let blink_w = (self.blink_timer_secs / 0.11).sin().clamp(0.0, 1.0);
                            if let Some(eye_clip) = find_gen3_face_clip(face_set, expr, "_eye") {
                                let mut eye_pose = pose.clone();
                                let mask = eye_clip.apply_to_pose_with_mask(
                                    &mut eye_pose,
                                    blink_w * eye_clip.duration(),
                                    false,
                                    false,
                                );
                                blend_pose_layer(&mut pose, &eye_pose, &mask, blink_w);
                            }
                        }
                        // Voice-driven lip-sync layered over base using `_mouth`.
                        let m_w = mouth_open.clamp(0.0, 1.0);
                        if m_w > 0.01 {
                            if let Some(mouth_clip) = find_gen3_face_clip(face_set, expr, "_mouth")
                            {
                                let mut mouth_pose = pose.clone();
                                let mask = mouth_clip.apply_to_pose_with_mask(
                                    &mut mouth_pose,
                                    m_w * mouth_clip.duration(),
                                    false,
                                    false,
                                );
                                blend_pose_layer(&mut pose, &mouth_pose, &mask, m_w);
                            }
                        }
                    }
                }
                let wm = skel.compute_world_matrices(Some(&pose), out.head_world.as_ref());
                out.face_world = Some(wm);
            }
        }

        // Resolve attachment matrices for accessory bundles (`+<bone>`).
        for acc in &self.accessories {
            let mut root = ogw_gfx::mat4_identity();
            for part in &acc.parts {
                if let Gen3PhyrePartRole::Accessory { ref attach_bone } = part.role {
                    if let (Some(hp), Some(hwm)) = (hair_part, out.hair_world.as_ref()) {
                        if let Some(m) = hp
                            .mesh
                            .skeleton
                            .as_ref()
                            .and_then(|s| s.find_bone_world_matrix(hwm, attach_bone))
                        {
                            root = m;
                            break;
                        }
                    }
                    if let (Some(bp), Some(bwm)) = (body_part, out.body_world.as_ref()) {
                        if let Some(m) = bp
                            .mesh
                            .skeleton
                            .as_ref()
                            .and_then(|s| s.find_bone_world_matrix(bwm, attach_bone))
                        {
                            root = m;
                            break;
                        }
                    }
                }
            }
            out.accessory_roots.push(root);
        }

        out
    }
}

/// Serializable in-game Gen 3.0 Calendar / SNS progression hub state preserved across scripts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Gen3ProgressionState {
    pub hub_active: bool,
    pub year: u16,
    pub month: u8,
    pub day: u8,
    pub completed_scripts: BTreeSet<String>,
    /// Maps SNS thread ID -> chosen reply (`0` = Good/Like, `1` = Stick/Tsukkomi, `2` = Pass).
    pub replied_sns_threads: BTreeMap<String, u8>,
    pub tutorial_seen: bool,
}

/// Complete Gen 3.0 PS3 (*Oreimo Happy End*) scene subsystem state.
#[derive(Debug, Clone)]
pub struct Gen3SubsystemState {
    pub actors: BTreeMap<String, Gen3ActorState>,
    pub(crate) idle_clips: BTreeMap<String, Gen3IdleClipCache>,
    pub slot_sprites: BTreeMap<u16, usize>,
    pub slot_speaker_names: BTreeMap<u16, String>,
    pub camera: PhyreCameraParams,
    pub camera_start_eye: [f32; 3],
    pub camera_target_eye: [f32; 3],
    pub camera_tween_elapsed: f32,
    pub camera_tween_duration: f32,
    pub camera_shake_offset: [f32; 3],
    pub camera_shake_start: [f32; 3],
    pub camera_shake_target: [f32; 3],
    pub camera_shake_elapsed: f32,
    pub camera_shake_duration: f32,
    pub stage_name: Option<String>,
    pub stage_bundle_name: Option<String>,
    pub stage_bundle: Option<Arc<Gen3PhyreModelBundle>>,
    pub chat_mode: bool,
    pub chat_bg_slot: Option<Gen3ChatPanelState>,
    pub chat_portrait_slot: Option<Gen3ChatPanelState>,
    pub window_face_path: Option<String>,
    pub window_face_texture: Option<Arc<Vec<DecodedGim>>>,
    pub unlocked_scenes: BTreeSet<String>,
    pub active_route_id: Option<i32>,
    pub last_fade_rule: Option<(i32, i32, u32, i32)>,
    pub bg_offset: [f32; 3],
    pub progression: Gen3ProgressionState,
}

impl Default for Gen3SubsystemState {
    fn default() -> Self {
        let default_eye = [0.0, 1.22, 8.0];
        Self {
            actors: BTreeMap::new(),
            idle_clips: BTreeMap::new(),
            slot_sprites: BTreeMap::new(),
            slot_speaker_names: BTreeMap::new(),
            camera: PhyreCameraParams {
                eye: default_eye,
                target: [0.0, 1.22, 0.0],
                fov_y_deg: 7.5,
                aspect: GEN3_CAMERA_ASPECT,
            },
            camera_start_eye: default_eye,
            camera_target_eye: default_eye,
            camera_tween_elapsed: 0.0,
            camera_tween_duration: 0.0,
            camera_shake_offset: [0.0; 3],
            camera_shake_start: [0.0; 3],
            camera_shake_target: [0.0; 3],
            camera_shake_elapsed: 0.0,
            camera_shake_duration: 0.0,
            stage_name: None,
            stage_bundle_name: None,
            stage_bundle: None,
            chat_mode: false,
            chat_bg_slot: None,
            chat_portrait_slot: None,
            window_face_path: None,
            window_face_texture: None,
            unlocked_scenes: BTreeSet::new(),
            active_route_id: None,
            last_fade_rule: None,
            bg_offset: [0.0; 3],
            progression: Gen3ProgressionState::default(),
        }
    }
}

impl Gen3SubsystemState {
    /// Returns the effective [`PhyreCamera`] with any active `OP 1705 subcmd=4` shake offset applied.
    pub fn effective_camera(&self) -> PhyreCamera {
        let mut cam = PhyreCamera::from(&self.camera);
        cam.eye = [
            cam.eye[0] + self.camera_shake_offset[0],
            cam.eye[1] + self.camera_shake_offset[1],
            cam.eye[2] + self.camera_shake_offset[2],
        ];
        cam.target = [
            cam.target[0] + self.camera_shake_offset[0],
            cam.target[1] + self.camera_shake_offset[1],
            cam.target[2] + self.camera_shake_offset[2],
        ];
        cam
    }

    /// Returns `true` when any Gen 3.0 camera tween, shake decay, or visible 3D actor rig is active.
    pub fn has_active_animation(&self) -> bool {
        let tweening = self.camera_tween_duration > 0.0
            && self.camera_tween_elapsed < self.camera_tween_duration;
        let shaking = (self.camera_shake_duration > 0.0
            && self.camera_shake_elapsed < self.camera_shake_duration)
            || self.camera_shake_offset.iter().any(|v| v.abs() > 1e-4)
            || self.camera_shake_target.iter().any(|v| v.abs() > 1e-4);
        tweening
            || shaking
            || self
                .actors
                .values()
                .any(|a| a.visible && a.bundle.is_some())
    }

    /// Advances smooth `OP 1705` camera eye & shake tweens.
    pub fn update_camera(&mut self, dt: f32) {
        if dt <= 0.0 {
            return;
        }
        if self.camera_tween_duration > 0.0
            && self.camera_tween_elapsed < self.camera_tween_duration
        {
            self.camera_tween_elapsed =
                (self.camera_tween_elapsed + dt).min(self.camera_tween_duration);
            let t = PhyreAnimEase::EaseInOut
                .eval(self.camera_tween_elapsed / self.camera_tween_duration);
            self.camera.eye = ogw_gfx::vec3_lerp(self.camera_start_eye, self.camera_target_eye, t);
            self.camera.target = [self.camera.eye[0], self.camera.eye[1], 0.0];
        }
        if self.camera_shake_duration > 0.0
            && self.camera_shake_elapsed < self.camera_shake_duration
        {
            self.camera_shake_elapsed =
                (self.camera_shake_elapsed + dt).min(self.camera_shake_duration);
            let t = smoothstep01(self.camera_shake_elapsed / self.camera_shake_duration);
            self.camera_shake_offset =
                ogw_gfx::vec3_lerp(self.camera_shake_start, self.camera_shake_target, t);
        } else if self.camera_shake_offset.iter().any(|v| v.abs() > 1e-4)
            || self.camera_shake_target.iter().any(|v| v.abs() > 1e-4)
        {
            // Smoothly decay completed shake impulses back to zero so offsets never accumulate permanently.
            let decay = (-dt * 8.0).exp();
            for i in 0..3 {
                self.camera_shake_offset[i] *= decay;
                self.camera_shake_target[i] *= decay;
                if self.camera_shake_offset[i].abs() <= 1e-4 {
                    self.camera_shake_offset[i] = 0.0;
                }
                if self.camera_shake_target[i].abs() <= 1e-4 {
                    self.camera_shake_target[i] = 0.0;
                }
            }
            if self.camera_shake_offset == [0.0; 3] && self.camera_shake_target == [0.0; 3] {
                self.camera_shake_duration = 0.0;
            }
        }
    }

    /// Advances skeletal playback and `BEHAVE -> IDLE` transitions for all active actors,
    /// using cached resolved idle clips so transitions never drop to T/A-pose.
    pub fn advance_animations(&mut self, dt: f32, mouth_open: f32) {
        let idle_clips = &self.idle_clips;
        for (key, actor) in &mut self.actors {
            actor.advance_animation_with_idle(dt, mouth_open, idle_clips.get(key));
        }
    }

    /// Clears transient per-script Gen 3.0 scene state while preserving unlocked scenes,
    /// active route ID, and in-game Calendar / SNS progression state.
    pub fn reset_transient_for_script(&mut self) {
        let unlocked = std::mem::take(&mut self.unlocked_scenes);
        let route_id = self.active_route_id;
        let progression = std::mem::take(&mut self.progression);
        *self = Self::default();
        self.unlocked_scenes = unlocked;
        self.active_route_id = route_id;
        self.progression = progression;
    }
}
