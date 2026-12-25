use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::aim::AimScene;
use crate::fmdl::FmdlModel;
use crate::fmot::{BonePoseSample, FmotClip, FmotPlayer};
use crate::fskl::FsklSkeleton;
use crate::itom::{
    ItomFaceData, MpChangeList, ZmapDepthGrid, ZMAP_GRID_COLS, ZMAP_GRID_ROWS, ZMAP_VERTS_X,
    ZMAP_VERTS_Y,
};

/// Minimal column-major 4×4 matrix (`cols[col][row]`) for pure-Rust 3D skeletal math.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mat4 {
    pub cols: [[f32; 4]; 4],
}

impl Mat4 {
    pub const IDENTITY: Self = Self {
        cols: [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0, 0.0],
            [0.0, 0.0, 0.0, 1.0],
        ],
    };

    pub fn from_basis_and_pos(basis: [[f32; 3]; 3], pos: [f32; 3]) -> Self {
        Self {
            cols: [
                [basis[0][0], basis[0][1], basis[0][2], 0.0],
                [basis[1][0], basis[1][1], basis[1][2], 0.0],
                [basis[2][0], basis[2][1], basis[2][2], 0.0],
                [pos[0], pos[1], pos[2], 1.0],
            ],
        }
    }

    pub fn from_translation(t: [f32; 3]) -> Self {
        Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [t[0], t[1], t[2], 1.0],
            ],
        }
    }

    pub fn from_scale(s: [f32; 3]) -> Self {
        Self {
            cols: [
                [s[0], 0.0, 0.0, 0.0],
                [0.0, s[1], 0.0, 0.0],
                [0.0, 0.0, s[2], 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        }
    }

    /// Builds an XYZ Euler rotation matrix from angles in degrees (`R_z * R_y * R_x`).
    pub fn from_euler_deg(rx_deg: f32, ry_deg: f32, rz_deg: f32) -> Self {
        let (sx, cx) = rx_deg.to_radians().sin_cos();
        let (sy, cy) = ry_deg.to_radians().sin_cos();
        let (sz, cz) = rz_deg.to_radians().sin_cos();

        let rx = Self {
            cols: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, cx, sx, 0.0],
                [0.0, -sx, cx, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        };
        let ry = Self {
            cols: [
                [cy, 0.0, -sy, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [sy, 0.0, cy, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        };
        let rz = Self {
            cols: [
                [cz, sz, 0.0, 0.0],
                [-sz, cz, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
                [0.0, 0.0, 0.0, 1.0],
            ],
        };
        rz.mul(&ry).mul(&rx)
    }

    pub fn mul(&self, rhs: &Self) -> Self {
        let mut out = [[0.0f32; 4]; 4];
        for (c, out_col) in out.iter_mut().enumerate() {
            for (r, slot) in out_col.iter_mut().enumerate() {
                *slot = self.cols[0][r] * rhs.cols[c][0]
                    + self.cols[1][r] * rhs.cols[c][1]
                    + self.cols[2][r] * rhs.cols[c][2]
                    + self.cols[3][r] * rhs.cols[c][3];
            }
        }
        Self { cols: out }
    }

    pub fn transform_point(&self, p: [f32; 3]) -> [f32; 3] {
        [
            self.cols[0][0] * p[0]
                + self.cols[1][0] * p[1]
                + self.cols[2][0] * p[2]
                + self.cols[3][0],
            self.cols[0][1] * p[0]
                + self.cols[1][1] * p[1]
                + self.cols[2][1] * p[2]
                + self.cols[3][1],
            self.cols[0][2] * p[0]
                + self.cols[1][2] * p[1]
                + self.cols[2][2] * p[2]
                + self.cols[3][2],
        ]
    }

    /// Computes the inverse of an affine 3×4 matrix (with optional non-uniform scale).
    pub fn inverse_affine(&self) -> Self {
        let a00 = self.cols[0][0];
        let a01 = self.cols[1][0];
        let a02 = self.cols[2][0];
        let a10 = self.cols[0][1];
        let a11 = self.cols[1][1];
        let a12 = self.cols[2][1];
        let a20 = self.cols[0][2];
        let a21 = self.cols[1][2];
        let a22 = self.cols[2][2];

        let c00 = a11 * a22 - a12 * a21;
        let c01 = -(a10 * a22 - a12 * a20);
        let c02 = a10 * a21 - a11 * a20;

        let det = a00 * c00 + a01 * c01 + a02 * c02;
        if det.abs() < 1e-8 {
            return Self::IDENTITY;
        }
        let inv_det = 1.0 / det;

        let c10 = -(a01 * a22 - a02 * a21);
        let c11 = a00 * a22 - a02 * a20;
        let c12 = -(a00 * a21 - a01 * a20);
        let c20 = a01 * a12 - a02 * a11;
        let c21 = -(a00 * a12 - a02 * a10);
        let c22 = a00 * a11 - a01 * a10;

        let r0 = [c00 * inv_det, c01 * inv_det, c02 * inv_det];
        let r1 = [c10 * inv_det, c11 * inv_det, c12 * inv_det];
        let r2 = [c20 * inv_det, c21 * inv_det, c22 * inv_det];
        let t = [self.cols[3][0], self.cols[3][1], self.cols[3][2]];

        let it0 = -(r0[0] * t[0] + r1[0] * t[1] + r2[0] * t[2]);
        let it1 = -(r0[1] * t[0] + r1[1] * t[1] + r2[1] * t[2]);
        let it2 = -(r0[2] * t[0] + r1[2] * t[1] + r2[2] * t[2]);

        Self {
            cols: [
                [r0[0], r0[1], r0[2], 0.0],
                [r1[0], r1[1], r1[2], 0.0],
                [r2[0], r2[1], r2[2], 0.0],
                [it0, it1, it2, 1.0],
            ],
        }
    }
}

/// Projected & evaluated mesh primitive ready for HiDPI `wgpu` rendering in virtual `480×272` space.
#[derive(Debug, Clone)]
pub struct RenderMesh {
    pub name: String,
    pub texture_key: String,
    /// Projected 2D screen positions `[vx, vy]` in virtual `480×272` (or logical preview) space.
    pub positions: Vec<[f32; 2]>,
    /// Per-vertex normalized depth `z` in `0.0..=1.0` (`0.0` = near, `1.0` = far) for GPU depth testing.
    pub depths: Vec<f32>,
    /// Per-vertex normalized top-down texture UV coordinates `[u, v]`.
    pub uvs: Vec<[f32; 2]>,
    /// Triangle index list (`indices.len() % 3 == 0`).
    pub indices: Vec<u16>,
    /// Draw order hint (lower draws first).
    pub draw_order: i32,
    /// Straight-alpha opacity multiplier (`0.0..=1.0`).
    pub opacity: f32,
    /// Whether this mesh should use GPU backface culling (typically `true` for closed 3D `.fmdl` meshes).
    pub cull_backface: bool,
    /// Whether this mesh participates in GPU depth testing / writing (typically `true` for 3D `.fmdl` meshes).
    pub depth_test: bool,
    pub depth_write: bool,
}

/// Single assembled `.fmdl` part attached to a 3D character rig.
#[derive(Debug, Clone)]
pub struct RigPart {
    pub part_name: String,
    pub model: Arc<FmdlModel>,
    pub texture_key: String,
    pub draw_order: i32,
    /// Precomputed inverse bind matrices keyed by bone name (from `model.nodes`).
    pub inv_bind_matrices: HashMap<String, Mat4>,
}

impl RigPart {
    pub fn new(
        part_name: String,
        model: Arc<FmdlModel>,
        texture_key: String,
        draw_order: i32,
    ) -> Self {
        let inv_bind_matrices = compute_fmdl_inverse_bind_matrices(&model);
        Self {
            part_name,
            model,
            texture_key,
            draw_order,
            inv_bind_matrices,
        }
    }
}

/// Computes exact bind-pose world matrices from `FmdlModel::nodes` and inverts each bone matrix.
pub fn compute_fmdl_inverse_bind_matrices(model: &FmdlModel) -> HashMap<String, Mat4> {
    let n = model.nodes.len();
    if n == 0 {
        return HashMap::new();
    }
    let mut world = vec![Mat4::IDENTITY; n];
    let mut visited = vec![false; n];

    fn traverse(
        idx: usize,
        parent_m: Mat4,
        model: &FmdlModel,
        world: &mut [Mat4],
        visited: &mut [bool],
    ) {
        if idx >= model.nodes.len() || visited[idx] {
            return;
        }
        visited[idx] = true;
        let nd = &model.nodes[idx];
        let local = Mat4::from_basis_and_pos(nd.basis, nd.position);
        let cur = parent_m.mul(&local);
        world[idx] = cur;
        if let Some(first) = nd.first_child {
            for c in first..first.saturating_add(nd.child_count).min(model.nodes.len()) {
                traverse(c, cur, model, world, visited);
            }
        }
    }

    traverse(0, Mat4::IDENTITY, model, &mut world, &mut visited);
    for i in 0..n {
        if !visited[i] {
            traverse(i, Mat4::IDENTITY, model, &mut world, &mut visited);
        }
    }

    let mut out = HashMap::with_capacity(n);
    for (i, nd) in model.nodes.iter().enumerate() {
        out.insert(nd.name.clone(), world[i].inverse_affine());
    }
    out
}

/// Complete loaded 2.5D MotionPortrait bundle (`MP_*.dat`: `face.dat` + `zmap.dat` + `changelist.dat` + GIM texture map).
#[derive(Debug, Clone)]
pub struct MpBundleAssets {
    pub bundle_name: String,
    pub face: Arc<ItomFaceData>,
    pub zmap: Arc<ZmapDepthGrid>,
    pub change_list: Arc<MpChangeList>,
    /// Lowercase `.gim` filename (e.g. `"face.gim"`, `"kuti011.gim"`) -> compositor texture key.
    pub texture_keys: HashMap<String, String>,
    /// When `true` (MotionPortrait v1 bundles whose `face.gim` cuts transparent eye sockets),
    /// renders the eye sclera/iris/highlight stack behind `face_zmap` so the socket masks cleanly.
    pub eyes_behind_face: bool,
}

/// Backing representation evaluated by `MotionPortraitInstance`.
#[derive(Debug, Clone)]
pub enum MotionPortraitSource {
    /// 3D skinned rig (`.fskl` + assembled `.fmdl` parts + `.fmot`/`.aim`).
    SkinnedRig3d {
        skeleton: Arc<FsklSkeleton>,
        topo_order: Vec<usize>,
        /// Precomputed inverse bind matrices from the skeleton's bind-pose world transforms.
        /// Used as fallback when an `.fmdl` part (e.g. `FMDL v2`) omits bone nodes from `model.nodes`.
        skeleton_inv_bind: HashMap<String, Mat4>,
        parts: Vec<RigPart>,
    },
    /// 2.5D depth-displaced MotionPortrait head/bust (`MP_*.dat` `ITOM` + `zmap` + `changelist`).
    MotionPortrait25d(MpBundleAssets),
}

/// Camera parameters controlling 3D/2.5D projection into the viewport rectangle.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct MpCameraParams {
    /// Target look-at position in 3D world space (default `[0.0, 0.95, 0.0]` for full/bust 3D rig).
    pub target: [f32; 3],
    /// Camera distance from target (default `3.2` for 3D rig, `2.0` for 2.5D portrait).
    pub distance: f32,
    /// Horizontal camera orbit yaw in degrees (`0.0` = front-facing).
    pub orbit_yaw_deg: f32,
    /// Vertical camera orbit pitch in degrees.
    pub orbit_pitch_deg: f32,
    /// Vertical field of view in degrees (default `36.0`).
    pub fov_y_deg: f32,
    /// Raw `OP 815` MotionPortrait camera parameters `(cam_a, cam_b, cam_c)`.
    pub mp_raw: [f32; 3],
}

impl Default for MpCameraParams {
    fn default() -> Self {
        Self {
            target: [0.0, 0.95, 0.0],
            distance: 3.1,
            orbit_yaw_deg: 0.0,
            orbit_pitch_deg: 2.0,
            fov_y_deg: 36.0,
            mp_raw: [0.8, 0.5, 2.0],
        }
    }
}

/// Real-time floating-point MotionPortrait 2.5D & Guyzware 3D rig evaluator.
///
/// Supports both Toradora's `MP_*.dat` 2.5D depth-displaced portraits (`OP 800..823`)
/// and full 158-bone `.fskl` / `.fmdl` / `.fmot` / `.aim` 3D character rigs.
pub struct MotionPortraitInstance {
    source: MotionPortraitSource,
    /// Destination viewport `[x, y, width, height]` in virtual `480×272` (or preview) space.
    pub viewport: [f32; 4],
    pub camera: MpCameraParams,

    // Head pose (OP 813) with smooth tweening
    pub head_pose: [f32; 3], // [pitch, yaw, roll]
    head_from: [f32; 3],
    head_to: [f32; 3],
    head_elapsed: f32,
    head_duration: f32,

    // Eye gaze (OP 811: [lx, ly, rx, ry]) with smooth tweening
    pub gaze: [f32; 4],
    gaze_from: [f32; 4],
    gaze_to: [f32; 4],
    gaze_elapsed: f32,
    gaze_duration: f32,

    // Blink parameters (OP 816) & procedural blink state
    pub auto_blink: bool,
    pub blink_min_ms: u32,
    pub blink_max_ms: u32,
    pub blink_rate: u32,
    blink_timer: f32,
    blink_next_interval: f32,
    blink_closed: f32, // 0.0 = open, 1.0 = closed
    manual_blink_override: Option<f32>,

    // Expression preset (OP 807) & lip-sync
    pub preset_id: usize,
    pub mouth_open: f32,
    pub sway_scale: [f32; 2], // OP 821 (e.g. [0.01, 0.01])

    // Visibility & opacity fade (OP 820, 822, 823)
    pub visible: bool,
    pub alpha: f32,
    alpha_from: f32,
    alpha_to: f32,
    alpha_elapsed: f32,
    alpha_duration: f32,

    // 3D Skeletal animation & scene control
    fmot_player: FmotPlayer,
    aim_scene: Option<Arc<AimScene>>,
    elapsed_secs: f32,
}

impl MotionPortraitInstance {
    /// Instantiates a 3D skinned character rig evaluator (`.fskl` + `.fmdl` parts).
    pub fn from_rig(skeleton: Arc<FsklSkeleton>, parts: Vec<RigPart>) -> Self {
        let topo_order = skeleton.topological_order();
        let skeleton_inv_bind = compute_fskl_inverse_bind_matrices(&skeleton, &topo_order);
        Self::new_inner(
            MotionPortraitSource::SkinnedRig3d {
                skeleton,
                topo_order,
                skeleton_inv_bind,
                parts,
            },
            [40.0, 0.0, 400.0, 272.0],
        )
    }

    /// Instantiates a 2.5D MotionPortrait head/bust evaluator (`MP_*.dat`).
    pub fn from_mp_bundle(bundle: MpBundleAssets) -> Self {
        Self::new_inner(
            MotionPortraitSource::MotionPortrait25d(bundle),
            [40.0, -88.0, 400.0, 400.0],
        )
    }

    fn new_inner(source: MotionPortraitSource, viewport: [f32; 4]) -> Self {
        Self {
            source,
            viewport,
            camera: MpCameraParams::default(),
            head_pose: [0.0; 3],
            head_from: [0.0; 3],
            head_to: [0.0; 3],
            head_elapsed: 0.0,
            head_duration: 0.0,
            gaze: [0.0; 4],
            gaze_from: [0.0; 4],
            gaze_to: [0.0; 4],
            gaze_elapsed: 0.0,
            gaze_duration: 0.0,
            auto_blink: true,
            blink_min_ms: 2000,
            blink_max_ms: 4000,
            blink_rate: 40,
            blink_timer: 0.0,
            blink_next_interval: 2.8,
            blink_closed: 0.0,
            manual_blink_override: None,
            preset_id: 0,
            mouth_open: 0.0,
            sway_scale: [0.01, 0.01],
            visible: true,
            alpha: 1.0,
            alpha_from: 1.0,
            alpha_to: 1.0,
            alpha_elapsed: 0.0,
            alpha_duration: 0.0,
            fmot_player: FmotPlayer::new(),
            aim_scene: None,
            elapsed_secs: 0.0,
        }
    }

    pub fn source(&self) -> &MotionPortraitSource {
        &self.source
    }

    pub fn set_viewport(&mut self, x: f32, y: f32, w: f32, h: f32) {
        if x.is_finite() && y.is_finite() && w > 0.0 && h > 0.0 {
            self.viewport = [x, y, w, h];
        }
    }

    pub fn set_head_pose(&mut self, pitch: f32, yaw: f32, roll: f32, duration_ms: u32) {
        let tgt = [
            if pitch.is_finite() { pitch } else { 0.0 },
            if yaw.is_finite() { yaw } else { 0.0 },
            if roll.is_finite() { roll } else { 0.0 },
        ];
        if duration_ms == 0 {
            self.head_pose = tgt;
            self.head_from = tgt;
            self.head_to = tgt;
            self.head_elapsed = 0.0;
            self.head_duration = 0.0;
        } else {
            self.head_from = self.head_pose;
            self.head_to = tgt;
            self.head_elapsed = 0.0;
            self.head_duration = duration_ms as f32 / 1000.0;
        }
    }

    pub fn set_gaze_target(&mut self, lx: f32, ly: f32, rx: f32, ry: f32, duration_ms: u32) {
        let tgt = [
            if lx.is_finite() { lx } else { 0.0 },
            if ly.is_finite() { ly } else { 0.0 },
            if rx.is_finite() { rx } else { 0.0 },
            if ry.is_finite() { ry } else { 0.0 },
        ];
        if duration_ms == 0 {
            self.gaze = tgt;
            self.gaze_from = tgt;
            self.gaze_to = tgt;
            self.gaze_elapsed = 0.0;
            self.gaze_duration = 0.0;
        } else {
            self.gaze_from = self.gaze;
            self.gaze_to = tgt;
            self.gaze_elapsed = 0.0;
            self.gaze_duration = duration_ms as f32 / 1000.0;
        }
    }

    pub fn set_camera_mp(&mut self, a: f32, b: f32, c: f32) {
        if a.is_finite() && b.is_finite() && c.is_finite() {
            self.camera.mp_raw = [a, b, c];
            if c > 0.2 {
                self.camera.distance = c;
            }
        }
    }

    pub fn set_blink_params(&mut self, min_ms: u32, max_ms: u32, rate: u32) {
        self.blink_min_ms = min_ms.max(200);
        self.blink_max_ms = max_ms.max(self.blink_min_ms);
        self.blink_rate = rate.max(1);
    }

    pub fn set_manual_blink(&mut self, closed: Option<f32>) {
        self.manual_blink_override = closed.map(|v| v.clamp(0.0, 1.0));
    }

    pub fn blink_closed(&self) -> f32 {
        self.manual_blink_override.unwrap_or(self.blink_closed)
    }

    pub fn set_preset(&mut self, preset_id: usize) {
        self.preset_id = preset_id;
    }

    pub fn set_mouth_open(&mut self, value: f32) {
        self.mouth_open = value.clamp(0.0, 1.0);
    }

    pub fn set_sway_scale(&mut self, sx: f32, sy: f32) {
        if sx.is_finite() && sy.is_finite() {
            self.sway_scale = [sx.clamp(0.0, 2.0), sy.clamp(0.0, 2.0)];
        }
    }

    pub fn set_alpha(&mut self, alpha: f32) {
        let a = alpha.clamp(0.0, 1.0);
        self.alpha = a;
        self.alpha_from = a;
        self.alpha_to = a;
        self.alpha_duration = 0.0;
    }

    pub fn fade(&mut self, fade_in: bool, duration_ms: u32) {
        let target = if fade_in { 1.0 } else { 0.0 };
        if fade_in {
            self.visible = true;
        }
        if duration_ms == 0 {
            self.set_alpha(target);
            if !fade_in {
                self.visible = false;
            }
        } else {
            self.alpha_from = self.alpha;
            self.alpha_to = target;
            self.alpha_elapsed = 0.0;
            self.alpha_duration = duration_ms as f32 / 1000.0;
        }
    }

    pub fn reset(&mut self) {
        self.set_head_pose(0.0, 0.0, 0.0, 0);
        self.set_gaze_target(0.0, 0.0, 0.0, 0.0, 0);
        self.mouth_open = 0.0;
        self.blink_closed = 0.0;
        self.manual_blink_override = None;
    }

    pub fn play_fmot(&mut self, clip: Arc<FmotClip>, looping: bool) {
        self.fmot_player.play(clip, looping, 0.2);
    }

    pub fn stop_fmot(&mut self) {
        self.fmot_player.stop();
    }

    pub fn apply_aim_scene(&mut self, scene: Arc<AimScene>) {
        if let Some(cam) = scene.primary_camera() {
            if cam.len() >= 6 {
                self.camera.orbit_pitch_deg = cam[3].clamp(-45.0, 45.0);
                self.camera.distance = cam[5].abs().clamp(1.2, 8.0);
            }
        }
        self.aim_scene = Some(scene);
    }

    pub fn aim_scene(&self) -> Option<&Arc<AimScene>> {
        self.aim_scene.as_ref()
    }

    /// Advances tweens, skeletal `.fmot` animations, automatic blinking, and idle sway by `dt_seconds`.
    pub fn update(&mut self, dt_seconds: f32) {
        let dt = dt_seconds.max(0.0);
        self.elapsed_secs += dt;

        // 1. Head pose tween
        if self.head_duration > 0.0 {
            self.head_elapsed += dt;
            let t = smoothstep((self.head_elapsed / self.head_duration).clamp(0.0, 1.0));
            for i in 0..3 {
                self.head_pose[i] = self.head_from[i] + (self.head_to[i] - self.head_from[i]) * t;
            }
            if self.head_elapsed >= self.head_duration {
                self.head_duration = 0.0;
            }
        }

        // 2. Gaze tween
        if self.gaze_duration > 0.0 {
            self.gaze_elapsed += dt;
            let t = smoothstep((self.gaze_elapsed / self.gaze_duration).clamp(0.0, 1.0));
            for i in 0..4 {
                self.gaze[i] = self.gaze_from[i] + (self.gaze_to[i] - self.gaze_from[i]) * t;
            }
            if self.gaze_elapsed >= self.gaze_duration {
                self.gaze_duration = 0.0;
            }
        }

        // 3. Opacity fade
        if self.alpha_duration > 0.0 {
            self.alpha_elapsed += dt;
            let t = (self.alpha_elapsed / self.alpha_duration).clamp(0.0, 1.0);
            self.alpha = self.alpha_from + (self.alpha_to - self.alpha_from) * t;
            if t >= 1.0 {
                self.alpha_duration = 0.0;
            }
        }

        // 4. Automatic blink cycle (`OP 816`)
        if self.auto_blink && self.manual_blink_override.is_none() {
            self.blink_timer += dt;
            let blink_dur = (8.0 / (self.blink_rate.max(10) as f32)).clamp(0.14, 0.30);
            if self.blink_timer >= self.blink_next_interval + blink_dur {
                self.blink_timer -= self.blink_next_interval + blink_dur;
                let min_s = self.blink_min_ms as f32 / 1000.0;
                let max_s = self.blink_max_ms as f32 / 1000.0;
                let h = ((self.elapsed_secs * 17.31).sin() * 43758.547)
                    .fract()
                    .abs();
                self.blink_next_interval = min_s + (max_s - min_s) * h;
            }
            let bt = self.blink_timer - self.blink_next_interval;
            if bt <= 0.0 {
                self.blink_closed = 0.0;
            } else if bt < blink_dur * 0.35 {
                self.blink_closed = bt / (blink_dur * 0.35);
            } else if bt < blink_dur * 0.50 {
                self.blink_closed = 1.0;
            } else if bt < blink_dur {
                self.blink_closed = 1.0 - (bt - blink_dur * 0.50) / (blink_dur * 0.50);
            } else {
                self.blink_closed = 0.0;
            }
        } else if let Some(ov) = self.manual_blink_override {
            self.blink_closed = ov;
        } else {
            self.blink_closed = 0.0;
        }

        // 5. Step `.fmot` player
        self.fmot_player.update(dt);
    }

    /// Evaluates the current frame and returns projected `RenderMesh` primitives ready for GPU rendering.
    pub fn evaluate_meshes(&self) -> Vec<RenderMesh> {
        if !self.visible || self.alpha <= 0.001 {
            return Vec::new();
        }
        match &self.source {
            MotionPortraitSource::SkinnedRig3d {
                skeleton,
                topo_order,
                skeleton_inv_bind,
                parts,
            } => self.evaluate_skinned_rig_3d(skeleton, topo_order, skeleton_inv_bind, parts),
            MotionPortraitSource::MotionPortrait25d(bundle) => {
                self.evaluate_motion_portrait_25d(bundle)
            }
        }
    }

    fn evaluate_skinned_rig_3d(
        &self,
        skeleton: &FsklSkeleton,
        topo_order: &[usize],
        skeleton_inv_bind: &HashMap<String, Mat4>,
        parts: &[RigPart],
    ) -> Vec<RenderMesh> {
        let fmot_pose = self.fmot_player.sample();
        let n_bones = skeleton.bones.len();
        let mut world_mats = vec![Mat4::IDENTITY; n_bones];
        let breath_y = (self.elapsed_secs * 2.1).sin() * 0.006;

        // 1. Evaluate hierarchical bone world matrices in topological order
        for &idx in topo_order {
            let bone = &skeleton.bones[idx];
            let mut pos = bone.position;
            let mut local_rot = Mat4::IDENTITY;
            let mut local_scale = Mat4::IDENTITY;

            if let Some(sample) = fmot_pose.get(&bone.name) {
                apply_fmot_sample(&mut pos, &mut local_rot, &mut local_scale, sample);
            }

            // Apply interactive head orientation & lip-sync micro-motion to Neck/Face bones
            let b_low = bone.name.to_ascii_lowercase();
            if b_low == "neck" || b_low == "face" {
                let scale = if b_low == "neck" { 0.45 } else { 0.55 };
                let head_m = Mat4::from_euler_deg(
                    self.head_pose[0] * 6.0 * scale - self.mouth_open * 3.5 * scale,
                    self.head_pose[1] * 10.0 * scale,
                    self.head_pose[2] * 5.0 * scale,
                );
                local_rot = local_rot.mul(&head_m);
            } else if b_low == "chest" || b_low == "chest_r" || b_low == "breast" {
                pos[1] += breath_y;
            }

            let base_m = Mat4::from_basis_and_pos(bone.basis, pos);
            let local_m = base_m.mul(&local_rot).mul(&local_scale);
            world_mats[idx] = match bone.parent {
                Some(pidx) if pidx < n_bones => world_mats[pidx].mul(&local_m),
                _ => local_m,
            };
        }

        // Build lookup map from bone name -> evaluated world matrix
        let mut world_by_name: HashMap<&str, Mat4> = HashMap::with_capacity(n_bones);
        for (i, b) in skeleton.bones.iter().enumerate() {
            world_by_name.insert(b.name.as_str(), world_mats[i]);
        }

        // 2. Build camera view matrix (orbit around target)
        let cam_rot = Mat4::from_euler_deg(
            -self.camera.orbit_pitch_deg,
            -self.camera.orbit_yaw_deg,
            0.0,
        );
        let [vp_x, vp_y, vp_w, vp_h] = self.viewport;
        let aspect = (vp_w / vp_h.max(1.0)).max(0.1);
        let f = 1.0 / (self.camera.fov_y_deg.to_radians() * 0.5).tan();
        let near = 0.2f32;
        let far = 20.0f32;

        // 3. Skin and project every RigPart
        let mut out = Vec::with_capacity(parts.len());
        for part in parts {
            let mut positions = Vec::new();
            let mut depths = Vec::new();
            let mut uvs = Vec::new();
            let mut indices = Vec::new();

            for batch in &part.model.batches {
                // Build 4-bone skinning palette for this PSP batch
                let mut skin_mats = [Mat4::IDENTITY; 4];
                for (slot_i, bone_opt) in batch.bone_slots.iter().enumerate() {
                    if let Some(pal_idx) = bone_opt {
                        if let Some(bname) = part.model.bone_palette.get(*pal_idx) {
                            let w_mat = world_by_name
                                .get(bname.as_str())
                                .copied()
                                .unwrap_or(Mat4::IDENTITY);
                            let inv_b = part
                                .inv_bind_matrices
                                .get(bname)
                                .or_else(|| skeleton_inv_bind.get(bname))
                                .copied()
                                .unwrap_or(Mat4::IDENTITY);
                            skin_mats[slot_i] = w_mat.mul(&inv_b);
                        }
                    }
                }

                let base_v = positions.len() as u16;
                for &vid in &batch.batch_vertices {
                    let v = &part.model.vertices[vid as usize];
                    // Compute 4-bone weights
                    let mut w = [v.weights3[0], v.weights3[1], v.weights3[2], 0.0];
                    if batch.bone_slots[3].is_some() {
                        w[3] = (1.0 - w[0] - w[1] - w[2]).max(0.0);
                    }
                    let mut sum = 0.0f32;
                    for (slot_bone, weight) in batch.bone_slots.iter().zip(w.iter_mut()) {
                        if slot_bone.is_none() {
                            *weight = 0.0;
                        } else {
                            sum += *weight;
                        }
                    }
                    if sum <= 1e-5 {
                        w = [1.0, 0.0, 0.0, 0.0];
                    } else {
                        for item in &mut w {
                            *item /= sum;
                        }
                    }

                    let mut p = [0.0f32; 3];
                    for s in 0..4 {
                        if w[s] > 1e-6 {
                            let tp = skin_mats[s].transform_point(v.position);
                            p[0] += tp[0] * w[s];
                            p[1] += tp[1] * w[s];
                            p[2] += tp[2] * w[s];
                        }
                    }

                    // Transform world point to camera space (camera at +Z looking at target)
                    let rel = [
                        p[0] - self.camera.target[0],
                        p[1] - self.camera.target[1],
                        p[2] - self.camera.target[2],
                    ];
                    let cam_p = cam_rot.transform_point(rel);
                    let cz = (self.camera.distance - cam_p[2]).max(near);
                    let ndc_x = (cam_p[0] * f / aspect) / cz;
                    let ndc_y = (cam_p[1] * f) / cz;
                    let depth = ((cz - near) / (far - near)).clamp(0.0, 1.0);

                    let sx = vp_x + (ndc_x * 0.5 + 0.5) * vp_w;
                    let sy = vp_y + (0.5 - ndc_y * 0.5) * vp_h;
                    positions.push([sx, sy]);
                    depths.push(depth);
                    uvs.push(v.uv);
                }

                for &tri_idx in &batch.triangles {
                    if let Some(global_i) = base_v.checked_add(tri_idx) {
                        indices.push(global_i);
                    }
                }
            }

            if !indices.is_empty() {
                out.push(RenderMesh {
                    name: part.part_name.clone(),
                    texture_key: part.texture_key.clone(),
                    positions,
                    depths,
                    uvs,
                    indices,
                    draw_order: part.draw_order,
                    opacity: self.alpha,
                    cull_backface: false,
                    depth_test: true,
                    depth_write: true,
                });
            }
        }

        out
    }

    fn evaluate_motion_portrait_25d(&self, bundle: &MpBundleAssets) -> Vec<RenderMesh> {
        let [vp_x, vp_y, vp_w, vp_h] = self.viewport;
        let sway_amp_x = self.sway_scale[0] * 120.0;
        let sway_amp_y = self.sway_scale[1] * 80.0;
        let idle_yaw = (self.elapsed_secs * 0.9).sin() * sway_amp_x;
        let idle_pitch = (self.elapsed_secs * 1.4).cos() * sway_amp_y;
        let breath_y = (self.elapsed_secs * 1.8).sin() * 0.004;

        // OP 813 head_pose ranges empirically in [-3..2, -3..2, -4..6] -> map smoothly to degrees
        let pitch_deg = (self.head_pose[0] * 5.0 + idle_pitch).clamp(-22.0, 22.0);
        let yaw_deg = (self.head_pose[1] * 7.5 + idle_yaw).clamp(-28.0, 28.0);
        let roll_deg = (self.head_pose[2] * 3.5).clamp(-20.0, 20.0);
        let head_rot = Mat4::from_euler_deg(pitch_deg, yaw_deg, roll_deg);

        let cam_dist = self.camera.distance.max(1.4);
        let proj_scale = cam_dist;

        let project_mp_point = |u: f32, v_top: f32, z_relief: f32, rot: &Mat4| -> ([f32; 2], f32) {
            // Map normalized (u, v_top) -> centered [-0.5..0.5], Y-up
            let lx = u - 0.5;
            let ly = (0.5 - v_top) + breath_y;
            let lz = z_relief * 0.28;
            let rp = rot.transform_point([lx, ly, lz]);
            let cz = (cam_dist - rp[2]).max(0.3);
            let px = (rp[0] * proj_scale) / cz;
            let py = (rp[1] * proj_scale) / cz;
            let sx = vp_x + (px + 0.5) * vp_w;
            let sy = vp_y + (0.5 - py) * vp_h;
            let depth = ((cz - 0.3) / 4.0).clamp(0.0, 1.0);
            ([sx, sy], depth)
        };

        let preset = bundle.change_list.get_preset(self.preset_id);
        let lookup_tex = |fname: &str| -> Option<String> {
            let low = fname.trim().to_ascii_lowercase();
            bundle
                .texture_keys
                .get(&low)
                .or_else(|| {
                    let stem = low
                        .strip_suffix(".gim.gz")
                        .or_else(|| low.strip_suffix(".gim"))
                        .unwrap_or(&low);
                    bundle.texture_keys.get(stem)
                })
                .cloned()
        };

        let mut meshes = Vec::with_capacity(14);
        let mut order = 0i32;

        // Helper: emit a rigid or gentle-parallax 2D quad layer on the portrait canvas
        let push_layer_quad = |meshes: &mut Vec<RenderMesh>,
                               name: &str,
                               tex_key: String,
                               center_yup: [f32; 2],
                               scale: [f32; 2],
                               z_offset: f32,
                               rot: &Mat4,
                               opacity: f32,
                               draw_order: i32| {
            let cx = center_yup[0];
            let cy_top = 1.0 - center_yup[1];
            let hw = scale[0] * 0.5;
            let hh = scale[1] * 0.5;
            let corners = [
                (cx - hw, cy_top - hh, 0.0, 0.0),
                (cx + hw, cy_top - hh, 1.0, 0.0),
                (cx + hw, cy_top + hh, 1.0, 1.0),
                (cx - hw, cy_top + hh, 0.0, 1.0),
            ];
            let mut positions = Vec::with_capacity(4);
            let mut depths = Vec::with_capacity(4);
            let mut uvs = Vec::with_capacity(4);
            for (cu, cv, tu, tv) in corners {
                let (p2, d) = project_mp_point(cu, cv, z_offset, rot);
                positions.push(p2);
                depths.push(d);
                uvs.push([tu, tv]);
            }
            meshes.push(RenderMesh {
                name: name.to_string(),
                texture_key: tex_key,
                positions,
                depths,
                uvs,
                indices: vec![0, 1, 2, 0, 2, 3],
                draw_order,
                opacity,
                cull_backface: false,
                depth_test: false,
                depth_write: false,
            });
        };

        // Helper: emit a full 33×33 depth-displaced zmap mesh (`face.gim` or `hair.gim`)
        let push_zmap_surface = |meshes: &mut Vec<RenderMesh>,
                                 name: &str,
                                 tex_key: String,
                                 z_slice: &[f32],
                                 z_bias: f32,
                                 rot: &Mat4,
                                 opacity: f32,
                                 draw_order: i32| {
            let mut positions = Vec::with_capacity(ZMAP_VERTS_X * ZMAP_VERTS_Y);
            let mut depths = Vec::with_capacity(ZMAP_VERTS_X * ZMAP_VERTS_Y);
            let mut uvs = Vec::with_capacity(ZMAP_VERTS_X * ZMAP_VERTS_Y);

            for r in 0..ZMAP_VERTS_Y {
                let y_up = bundle.zmap.grid_y[r];
                let v_top = 1.0 - y_up;
                for c in 0..ZMAP_VERTS_X {
                    let u = bundle.zmap.grid_x[c];
                    let z = z_slice[r * ZMAP_VERTS_X + c] + z_bias;
                    let (p2, d) = project_mp_point(u, v_top, z, rot);
                    positions.push(p2);
                    depths.push(d);
                    uvs.push([u, v_top]);
                }
            }

            let mut indices = Vec::with_capacity(ZMAP_GRID_COLS * ZMAP_GRID_ROWS * 6);
            for r in 0..ZMAP_GRID_ROWS {
                for c in 0..ZMAP_GRID_COLS {
                    let i00 = (r * ZMAP_VERTS_X + c) as u16;
                    let i10 = i00 + 1;
                    let i01 = ((r + 1) * ZMAP_VERTS_X + c) as u16;
                    let i11 = i01 + 1;
                    indices.extend_from_slice(&[i00, i10, i11, i00, i11, i01]);
                }
            }

            meshes.push(RenderMesh {
                name: name.to_string(),
                texture_key: tex_key,
                positions,
                depths,
                uvs,
                indices,
                draw_order,
                opacity,
                cull_backface: false,
                depth_test: false,
                depth_write: false,
            });
        };

        let body_rot = Mat4::from_euler_deg(pitch_deg * 0.2, yaw_deg * 0.2, roll_deg * 0.25);

        // Layer 0: Backhair (behind body & head)
        if let Some(p) = preset {
            if let Some(fname) = p.layer_files[0].first() {
                if let Some(tk) = lookup_tex(fname) {
                    let lt = bundle.face.layer_transforms.first();
                    let center = lt.map(|t| t.center).unwrap_or([0.5, 0.5]);
                    let scale = lt.map(|t| t.scale).unwrap_or([1.0, 1.0]);
                    push_layer_quad(
                        &mut meshes,
                        "backhair",
                        tk,
                        center,
                        scale,
                        -0.25,
                        &head_rot,
                        self.alpha,
                        order,
                    );
                    order += 1;
                }
            }
            // Layer 1: Body layer (shoulders / torso). Presets may list multiple alternate
            // full-body arm poses in slot 1, so draw only the primary variant and honor the
            // ITOM vertical center so the neck joins beneath the chin and extends off-screen.
            if let Some(fname) = p.layer_files[1].first() {
                if let Some(tk) = lookup_tex(fname) {
                    let lt = bundle.face.layer_transforms.get(1);
                    let center = lt.map(|t| t.center).unwrap_or([0.5, 0.5]);
                    let scale = lt.map(|t| t.scale).unwrap_or([1.0, 1.0]);
                    push_layer_quad(
                        &mut meshes,
                        fname,
                        tk,
                        center,
                        [scale[0].max(0.85), scale[1].max(0.85)],
                        -0.12,
                        &body_rot,
                        self.alpha,
                        order,
                    );
                    order += 1;
                }
            }
        }

        // Helper: emit left & right eye sclera (`*_shadow.gim`), iris (`*eye.gim`), and specular
        // reflections (`*_reflect*.gim`). Note that in MotionPortrait `*_shadow.gim` holds the
        // opaque white sclera with eyelid shading, so it MUST draw behind the iris texture.
        let blink_open = (1.0 - self.blink_closed()).clamp(0.05, 1.0);
        let push_eyes = |meshes: &mut Vec<RenderMesh>, order: &mut i32, z_bias: f32| {
            // In `ITOM` v1 bundles, `leye*.gim` / `reye*.gim` are authored in viewer-left /
            // viewer-right screen orientation (`x < 0.5` / `x > 0.5`), opposite the anatomical
            // `ITOM` contour/anchor order. `ITOM` v2 bundles author them in anatomical order
            // matching `contour[1]` (viewer-right) and `contour[2]` (viewer-left).
            let (leye_anchor, reye_anchor) = if bundle.face.version == 1 {
                (
                    (bundle.face.right_eye_center(), bundle.face.contours.get(2)),
                    (bundle.face.left_eye_center(), bundle.face.contours.get(1)),
                )
            } else {
                (
                    (bundle.face.left_eye_center(), bundle.face.contours.get(1)),
                    (bundle.face.right_eye_center(), bundle.face.contours.get(2)),
                )
            };
            let eye_specs = [
                (
                    "leye",
                    leye_anchor.0,
                    leye_anchor.1,
                    [
                        self.gaze[0].clamp(-0.15, 0.15),
                        self.gaze[1].clamp(-0.1, 0.1),
                    ],
                    [
                        "leye_shadow.gim",
                        "leye.gim",
                        "leye_reflect.gim",
                        "leye_reflect2.gim",
                    ],
                ),
                (
                    "reye",
                    reye_anchor.0,
                    reye_anchor.1,
                    [
                        self.gaze[2].clamp(-0.15, 0.15),
                        self.gaze[3].clamp(-0.1, 0.1),
                    ],
                    [
                        "reye_shadow.gim",
                        "reye.gim",
                        "reye_reflect.gim",
                        "reye_reflect2.gim",
                    ],
                ),
            ];
            for (label, center, contour_opt, g_off, files) in eye_specs {
                let z_eye = bundle.zmap.sample_face_z(center[0], 1.0 - center[1]) + z_bias;
                // Clip socket-backed eye layers to the expanded ITOM eye-socket contour (1.25×
                // covers 100% of every eye cutout while preventing padded sclera rectangles from
                // peeking past narrow cheeks/temples on `face.gim`).
                let clip_poly = if bundle.eyes_behind_face {
                    contour_opt.and_then(|ct| build_eye_clip_polygon(&ct.points, 1.25))
                } else {
                    None
                };
                // When `eyes_behind_face` is enabled, `face.gim` cuts transparent eye sockets into
                // a 512×512 canvas while eye textures are 128×128 (native 1:1 texel ratio = 0.25).
                // Keep the base eye background (`fi == 0`) unshrunk and fully opaque so background
                // pixels never bleed through the cutout socket during blinks.
                let base_scale = if bundle.eyes_behind_face { 0.25 } else { 0.14 };
                for (fi, fname) in files.iter().enumerate() {
                    if let Some(tk) = lookup_tex(fname) {
                        let gaze_scale = if fi == 0 { 0.0 } else { 0.22 };
                        let c = [
                            center[0] + g_off[0] * gaze_scale,
                            center[1] + g_off[1] * gaze_scale,
                        ];
                        let (scale, opacity) = if bundle.eyes_behind_face && fi == 0 {
                            ([base_scale, base_scale], self.alpha)
                        } else {
                            (
                                [base_scale, base_scale * blink_open],
                                self.alpha * blink_open.sqrt(),
                            )
                        };
                        if let Some(ref poly) = clip_poly {
                            let hw = scale[0] * 0.5;
                            let hh = scale[1] * 0.5;
                            let quad = [
                                ([c[0] - hw, c[1] + hh], [0.0, 0.0]),
                                ([c[0] + hw, c[1] + hh], [1.0, 0.0]),
                                ([c[0] + hw, c[1] - hh], [1.0, 1.0]),
                                ([c[0] - hw, c[1] - hh], [0.0, 1.0]),
                            ];
                            let clipped = clip_eye_quad_to_polygon(quad, poly);
                            if clipped.len() >= 3 {
                                let mut positions = Vec::with_capacity(clipped.len());
                                let mut depths = Vec::with_capacity(clipped.len());
                                let mut uvs = Vec::with_capacity(clipped.len());
                                for (p_yup, uv) in clipped {
                                    let v_top = 1.0 - p_yup[1];
                                    let z = bundle.zmap.sample_face_z(p_yup[0], v_top) + z_bias;
                                    let (p2, d) = project_mp_point(p_yup[0], v_top, z, &head_rot);
                                    positions.push(p2);
                                    depths.push(d);
                                    uvs.push(uv);
                                }
                                let mut indices = Vec::with_capacity((positions.len() - 2) * 3);
                                for k in 1..(positions.len() as u16 - 1) {
                                    indices.extend_from_slice(&[0, k, k + 1]);
                                }
                                meshes.push(RenderMesh {
                                    name: format!("{label}_{fi}"),
                                    texture_key: tk,
                                    positions,
                                    depths,
                                    uvs,
                                    indices,
                                    draw_order: *order,
                                    opacity,
                                    cull_backface: false,
                                    depth_test: false,
                                    depth_write: false,
                                });
                                *order += 1;
                            }
                        } else {
                            push_layer_quad(
                                meshes,
                                &format!("{label}_{fi}"),
                                tk,
                                c,
                                scale,
                                z_eye,
                                &head_rot,
                                opacity,
                                *order,
                            );
                            *order += 1;
                        }
                    }
                }
            }
        };

        if bundle.eyes_behind_face {
            push_eyes(&mut meshes, &mut order, -0.01);
        }

        // Base Face 33×33 3D relief surface
        if let Some(tk) = lookup_tex("face.gim") {
            push_zmap_surface(
                &mut meshes,
                "face_zmap",
                tk,
                &bundle.zmap.face_z,
                0.0,
                &head_rot,
                self.alpha,
                order,
            );
            order += 1;
        }

        if !bundle.eyes_behind_face {
            push_eyes(&mut meshes, &mut order, 0.02);
        }

        // Lip / eyelash base overlay on face mesh
        if let Some(tk) = lookup_tex("lip_eyelash.gim") {
            push_zmap_surface(
                &mut meshes,
                "lip_eyelash",
                tk,
                &bundle.zmap.face_z,
                0.03,
                &head_rot,
                self.alpha,
                order,
            );
            order += 1;
        }

        // Expression overlays from changelist preset: blush (8), mouth lip-sync (7), eyebrows (4, 6)
        if let Some(p) = preset {
            // Slot 8: Blush (`hoho.gim`)
            if let Some(fname) = p.layer_files[8].first() {
                if let Some(tk) = lookup_tex(fname) {
                    let lt = bundle.face.layer_transforms.get(8);
                    let center = lt.map(|t| t.center).unwrap_or([0.5, 0.54]);
                    let scale = lt.map(|t| t.scale).unwrap_or([0.5, 0.5]);
                    let z = bundle.zmap.sample_face_z(center[0], 1.0 - center[1]) + 0.04;
                    push_layer_quad(
                        &mut meshes,
                        "hoho",
                        tk,
                        center,
                        scale,
                        z,
                        &head_rot,
                        self.alpha,
                        order,
                    );
                    order += 1;
                }
            }

            // Slot 7: Mouth lip-sync (`kuti*1`, `kuti*2`, `kuti*3`)
            let mouth_files = &p.layer_files[7];
            if !mouth_files.is_empty() {
                let m_idx = if mouth_files.len() >= 3 {
                    if self.mouth_open >= 0.60 {
                        2
                    } else if self.mouth_open >= 0.22 {
                        1
                    } else {
                        0
                    }
                } else if mouth_files.len() == 2 && self.mouth_open >= 0.35 {
                    1
                } else {
                    0
                };
                if let Some(tk) = lookup_tex(&mouth_files[m_idx]) {
                    let lt = bundle.face.layer_transforms.get(7);
                    let center = lt.map(|t| t.center).unwrap_or(bundle.face.mouth_center());
                    let scale = lt.map(|t| t.scale).unwrap_or([0.125, 0.125]);
                    let z = bundle.zmap.sample_face_z(center[0], 1.0 - center[1]) + 0.045;
                    push_layer_quad(
                        &mut meshes,
                        "mouth",
                        tk,
                        center,
                        scale,
                        z,
                        &head_rot,
                        self.alpha,
                        order,
                    );
                    order += 1;
                }
            }

            // Slots 4 & 6: Eyebrow shadow & eyebrows (`mayu*s.gim`, `mayu*.gim`)
            for slot in [4usize, 6usize] {
                if let Some(fname) = p.layer_files[slot].first() {
                    if let Some(tk) = lookup_tex(fname) {
                        let lt = bundle.face.layer_transforms.get(slot);
                        let center = lt.map(|t| t.center).unwrap_or([0.5, 0.66]);
                        let scale = lt.map(|t| t.scale).unwrap_or([0.25, 0.25]);
                        let z = bundle.zmap.sample_face_z(center[0], 1.0 - center[1]) + 0.05;
                        push_layer_quad(
                            &mut meshes,
                            fname,
                            tk,
                            center,
                            scale,
                            z,
                            &head_rot,
                            self.alpha,
                            order,
                        );
                        order += 1;
                    }
                }
            }
        }

        // Front Hair 33×33 3D relief surface
        if let Some(tk) = lookup_tex("hair.gim") {
            push_zmap_surface(
                &mut meshes,
                "hair_zmap",
                tk,
                &bundle.zmap.hair_z,
                0.06,
                &head_rot,
                self.alpha,
                order,
            );
        }

        meshes
    }
}

/// Computes exact bind-pose world matrices from `FsklSkeleton::bones` and inverts each bone.
///
/// Essential for `FMDL v2` parts (Gen 2.0b `.funi`), whose vertex positions live in bind-pose
/// world space while `model.nodes` stores only the mesh root rather than individual bones.
pub fn compute_fskl_inverse_bind_matrices(
    skeleton: &FsklSkeleton,
    topo_order: &[usize],
) -> HashMap<String, Mat4> {
    let n = skeleton.bones.len();
    let mut world = vec![Mat4::IDENTITY; n];
    for &idx in topo_order {
        let bone = &skeleton.bones[idx];
        let local = Mat4::from_basis_and_pos(bone.basis, bone.position);
        world[idx] = match bone.parent {
            Some(pidx) if pidx < n => world[pidx].mul(&local),
            _ => local,
        };
    }
    let mut out = HashMap::with_capacity(n);
    for (i, bone) in skeleton.bones.iter().enumerate() {
        out.insert(bone.name.clone(), world[i].inverse_affine());
    }
    out
}

fn apply_fmot_sample(
    pos: &mut [f32; 3],
    rot: &mut Mat4,
    scale: &mut Mat4,
    sample: &BonePoseSample,
) {
    // `.fmot` position tracks store absolute bone-local coordinates matching `FsklBone::position`
    // rather than additive deltas (verified across `FSKL` / `FMOT` pairs in `.funi` rigs).
    for (dst, p_opt) in pos.iter_mut().zip(sample.pos.iter()) {
        if let Some(p) = p_opt {
            *dst = *p;
        }
    }
    let rx = sample.rot_deg[0].unwrap_or(0.0);
    let ry = sample.rot_deg[1].unwrap_or(0.0);
    let rz = sample.rot_deg[2].unwrap_or(0.0);
    if rx.abs() > 1e-4 || ry.abs() > 1e-4 || rz.abs() > 1e-4 {
        *rot = Mat4::from_euler_deg(rx, ry, rz);
    }
    let sx = sample.scale[0].unwrap_or(1.0);
    let sy = sample.scale[1].unwrap_or(1.0);
    let sz = sample.scale[2].unwrap_or(1.0);
    if (sx - 1.0).abs() > 1e-4 || (sy - 1.0).abs() > 1e-4 || (sz - 1.0).abs() > 1e-4 {
        *scale = Mat4::from_scale([sx.max(0.01), sy.max(0.01), sz.max(0.01)]);
    }
}

/// Builds a CCW convex clipping polygon around an eye-socket contour expanded by `expand_scale`
/// around its centroid. Returns `None` if the contour is degenerate or non-convex.
fn build_eye_clip_polygon(points: &[[f32; 2]], expand_scale: f32) -> Option<Vec<[f32; 2]>> {
    if points.len() < 3 || !points.iter().all(|p| p[0].is_finite() && p[1].is_finite()) {
        return None;
    }
    let n = points.len() as f32;
    let cx = points.iter().map(|p| p[0]).sum::<f32>() / n;
    let cy = points.iter().map(|p| p[1]).sum::<f32>() / n;
    let mut poly: Vec<[f32; 2]> = points
        .iter()
        .map(|p| {
            [
                cx + (p[0] - cx) * expand_scale,
                cy + (p[1] - cy) * expand_scale,
            ]
        })
        .collect();

    let mut area2 = 0.0f32;
    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        area2 += a[0] * b[1] - b[0] * a[1];
    }
    if area2.abs() < 1e-6 {
        return None;
    }
    if area2 < 0.0 {
        poly.reverse();
    }

    for i in 0..poly.len() {
        let a = poly[i];
        let b = poly[(i + 1) % poly.len()];
        let c = poly[(i + 2) % poly.len()];
        let cross = (b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]);
        if cross < -1e-6 {
            return None;
        }
    }
    Some(poly)
}

/// Clips a textured quad (`(pos_yup, uv)`) against a CCW convex polygon using Sutherland-Hodgman,
/// linearly interpolating UVs so every output vertex stays within the socket and `[0, 1]` UV space.
fn clip_eye_quad_to_polygon(
    quad: [([f32; 2], [f32; 2]); 4],
    clip_poly: &[[f32; 2]],
) -> Vec<([f32; 2], [f32; 2])> {
    let edge_side = |a: [f32; 2], b: [f32; 2], p: [f32; 2]| -> f32 {
        (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])
    };
    let intersect = |p0: ([f32; 2], [f32; 2]),
                     p1: ([f32; 2], [f32; 2]),
                     d0: f32,
                     d1: f32|
     -> ([f32; 2], [f32; 2]) {
        let denom = d0 - d1;
        let t = if denom.abs() > 1e-8 {
            (d0 / denom).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (
            [
                p0.0[0] + (p1.0[0] - p0.0[0]) * t,
                p0.0[1] + (p1.0[1] - p0.0[1]) * t,
            ],
            [
                p0.1[0] + (p1.1[0] - p0.1[0]) * t,
                p0.1[1] + (p1.1[1] - p0.1[1]) * t,
            ],
        )
    };

    let mut output: Vec<([f32; 2], [f32; 2])> = quad.to_vec();
    for i in 0..clip_poly.len() {
        let a = clip_poly[i];
        let b = clip_poly[(i + 1) % clip_poly.len()];
        let input = std::mem::take(&mut output);
        if input.is_empty() {
            break;
        }
        let mut prev = *input.last().unwrap();
        let mut prev_side = edge_side(a, b, prev.0);
        let mut prev_in = prev_side >= -1e-6;
        for curr in input {
            let curr_side = edge_side(a, b, curr.0);
            let curr_in = curr_side >= -1e-6;
            if curr_in {
                if !prev_in {
                    output.push(intersect(prev, curr, prev_side, curr_side));
                }
                output.push(curr);
            } else if prev_in {
                output.push(intersect(prev, curr, prev_side, curr_side));
            }
            prev = curr;
            prev_side = curr_side;
            prev_in = curr_in;
        }
    }
    output
}

fn smoothstep(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::aim::build_synthetic_aim;
    use crate::fmdl::build_synthetic_fmdl;
    use crate::fmot::build_synthetic_fmot;
    use crate::fskl::build_synthetic_fskl;
    use crate::itom::{build_synthetic_itom, build_synthetic_zmap};

    #[test]
    fn evaluates_3d_skinned_rig_with_fmot_and_head_pose() {
        let skl = Arc::new(FsklSkeleton::parse(&build_synthetic_fskl()).unwrap());
        let mdl = Arc::new(FmdlModel::parse(&build_synthetic_fmdl("Tra_face_00", "Face")).unwrap());
        let clip = Arc::new(FmotClip::parse(&build_synthetic_fmot("Neck", 30)).unwrap());
        let aim = Arc::new(AimScene::parse(&build_synthetic_aim()).unwrap());

        let part = RigPart::new("face".into(), mdl, "Tra_face_00".into(), 0);
        let mut inst = MotionPortraitInstance::from_rig(skl, vec![part]);
        inst.apply_aim_scene(aim);
        inst.play_fmot(clip, true);
        inst.set_head_pose(-1.0, 1.5, 0.5, 200);
        inst.set_mouth_open(0.75);

        let before = inst.evaluate_meshes();
        assert_eq!(before.len(), 1);
        assert_eq!(before[0].indices.len(), 6);
        assert!(before[0].depths.iter().all(|&d| (0.0..=1.0).contains(&d)));

        inst.update(0.35);
        let after = inst.evaluate_meshes();
        assert_eq!(after.len(), 1);
        assert_ne!(before[0].positions[0], after[0].positions[0]);
    }

    #[test]
    fn evaluates_25d_mp_bundle_with_zmap_gaze_blink_and_lipsync() {
        let face = Arc::new(ItomFaceData::parse(&build_synthetic_itom()).unwrap());
        let zmap = Arc::new(ZmapDepthGrid::parse(&build_synthetic_zmap()).unwrap());
        let cl_txt = "backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\nmayu01s.gim,,,,\r\n,,,,\r\nmayu01.gim,,,,\r\nkuti011.gim,kuti012.gim,kuti013.gim,,\r\nhoho.gim,,,,\r\n";
        let change_list = Arc::new(MpChangeList::parse(cl_txt.as_bytes()).unwrap());

        let mut texture_keys = HashMap::new();
        for f in [
            "face.gim",
            "hair.gim",
            "leye.gim",
            "reye.gim",
            "lip_eyelash.gim",
            "backhair.gim",
            "body01.gim",
            "mayu01.gim",
            "mayu01s.gim",
            "kuti011.gim",
            "kuti012.gim",
            "kuti013.gim",
            "hoho.gim",
        ] {
            texture_keys.insert(f.to_string(), format!("mp/{f}"));
        }

        let mut inst = MotionPortraitInstance::from_mp_bundle(MpBundleAssets {
            bundle_name: "MP_TAIGA03".into(),
            face,
            zmap,
            change_list,
            texture_keys,
            eyes_behind_face: false,
        });
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        inst.set_head_pose(-1.5, 1.0, 2.0, 300);
        inst.set_gaze_target(0.05, -0.02, 0.05, -0.02, 200);
        inst.set_mouth_open(0.8);
        inst.update(0.35);

        let meshes = inst.evaluate_meshes();
        assert!(meshes.len() >= 10);
        // Verify mouth switched to open sprite `kuti013.gim`
        let mouth = meshes.iter().find(|m| m.name == "mouth").unwrap();
        assert_eq!(mouth.texture_key, "mp/kuti013.gim");
        // Verify face zmap produced 32x32*2 = 2048 triangles (6144 indices)
        let face_mesh = meshes.iter().find(|m| m.name == "face_zmap").unwrap();
        assert_eq!(face_mesh.indices.len(), 32 * 32 * 6);
    }

    #[test]
    fn skins_fmdl_without_bone_nodes_using_skeleton_inverse_bind_pose() {
        // Synthetic model with only a root node (no bone nodes, matching FMDL v2 inside `.funi`)
        let skl = Arc::new(FsklSkeleton::parse(&build_synthetic_fskl()).unwrap());
        let mut mdl = FmdlModel::parse(&build_synthetic_fmdl("tex", "Face")).unwrap();
        mdl.nodes.clear(); // Simulate mesh-only node list missing "Face"
        let part = RigPart::new("face".into(), Arc::new(mdl), "tex".into(), 0);
        assert!(!part.inv_bind_matrices.contains_key("Face"));

        // Evaluate at bind pose (no motion, no head rotation):
        // world(Face) * skl_inv_bind(Face) == IDENTITY, so output matches direct projection of bind verts
        let mut inst_missing_nodes = MotionPortraitInstance::from_rig(Arc::clone(&skl), vec![part]);
        inst_missing_nodes.camera.orbit_pitch_deg = 0.0;
        inst_missing_nodes.camera.orbit_yaw_deg = 0.0;
        let mesh_missing = inst_missing_nodes.evaluate_meshes();

        let mdl_with_nodes =
            Arc::new(FmdlModel::parse(&build_synthetic_fmdl("tex", "Face")).unwrap());
        let part_with_nodes = RigPart::new("face".into(), mdl_with_nodes, "tex".into(), 0);
        let mut inst_with_nodes = MotionPortraitInstance::from_rig(skl, vec![part_with_nodes]);
        inst_with_nodes.camera.orbit_pitch_deg = 0.0;
        inst_with_nodes.camera.orbit_yaw_deg = 0.0;
        let mesh_with = inst_with_nodes.evaluate_meshes();

        assert_eq!(mesh_missing.len(), 1);
        for (a, b) in mesh_missing[0]
            .positions
            .iter()
            .zip(mesh_with[0].positions.iter())
        {
            assert!((a[0] - b[0]).abs() < 1e-3);
            assert!((a[1] - b[1]).abs() < 1e-3);
        }
    }

    #[test]
    fn draws_eye_sclera_before_iris_and_masks_behind_face_when_requested() {
        let face = Arc::new(ItomFaceData::parse(&build_synthetic_itom()).unwrap());
        let zmap = Arc::new(ZmapDepthGrid::parse(&build_synthetic_zmap()).unwrap());
        let change_list = Arc::new(MpChangeList::default());
        let mut texture_keys = HashMap::new();
        for f in [
            "face.gim",
            "leye_shadow.gim",
            "leye.gim",
            "leye_reflect.gim",
        ] {
            texture_keys.insert(f.to_string(), format!("mp/{f}"));
        }
        let inst = MotionPortraitInstance::from_mp_bundle(MpBundleAssets {
            bundle_name: "MPV1_TEST".into(),
            face,
            zmap,
            change_list,
            texture_keys,
            eyes_behind_face: true,
        });
        let meshes = inst.evaluate_meshes();
        let idx = |key: &str| {
            meshes
                .iter()
                .position(|m| m.texture_key == key)
                .unwrap_or_else(|| panic!("missing mesh {key}"))
        };
        let sclera = idx("mp/leye_shadow.gim");
        let iris = idx("mp/leye.gim");
        let reflect = idx("mp/leye_reflect.gim");
        let face_i = idx("mp/face.gim");
        assert!(sclera < iris, "sclera must draw behind iris");
        assert!(iris < reflect, "iris must draw behind catchlight");
        assert!(
            reflect < face_i,
            "v1 eye stack must draw behind face cutout"
        );
        // Native 128/512 scale and unshrunk base eye backing even when closed/blinking
        let mut v1_raw = vec![0u8; crate::itom::ITOM_V1_FILE_SIZE];
        v1_raw[0..4].copy_from_slice(crate::itom::ITOM_MAGIC);
        v1_raw[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
        for (i, v) in [0.616f32, 0.511, 0.426, 0.512].iter().enumerate() {
            let o = 0x1278 + i * 4;
            v1_raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        let mut blinking = MotionPortraitInstance::from_mp_bundle(MpBundleAssets {
            bundle_name: "MPV1_TEST".into(),
            face: Arc::new(ItomFaceData::parse(&v1_raw).unwrap()),
            zmap: Arc::new(ZmapDepthGrid::parse(&build_synthetic_zmap()).unwrap()),
            change_list: Arc::new(MpChangeList::default()),
            texture_keys: [
                ("face.gim", "mp/face.gim"),
                ("leye_shadow.gim", "mp/leye_shadow.gim"),
                ("leye.gim", "mp/leye.gim"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
            eyes_behind_face: true,
        });
        blinking.set_manual_blink(Some(1.0));
        let bm = blinking.evaluate_meshes();
        let bs = bm
            .iter()
            .find(|m| m.texture_key == "mp/leye_shadow.gim")
            .unwrap();
        let bi = bm.iter().find(|m| m.texture_key == "mp/leye.gim").unwrap();
        let bs_w = (bs.positions[1][0] - bs.positions[0][0]).abs();
        let bs_h = (bs.positions[2][1] - bs.positions[0][1]).abs();
        assert!(
            bs_h / bs_w.max(1e-4) > 0.9,
            "base eye backing stays unshrunk"
        );
        assert!((bs.opacity - 1.0).abs() < 1e-4);
        assert!(bi.opacity < 0.35, "pupil fades/shrinks on blink");
        // Verify viewer-left `leye` maps to the smaller X eye anchor for ITOM v1
        let mid_x = (bs.positions[0][0] + bs.positions[1][0]) * 0.5;
        let vp_mid = blinking.viewport[0] + blinking.viewport[2] * 0.5;
        assert!(mid_x < vp_mid, "v1 leye must sit on viewer-left side");
    }

    #[test]
    fn itom_v2_eyes_behind_face_keeps_anatomical_anchors_and_body_center_y() {
        let mut face = ItomFaceData::parse(&build_synthetic_itom()).unwrap();
        // Match realistic Gen 1.1 body layer vertical offset (below canvas center 0.5)
        face.layer_transforms[1].center = [0.494, 0.277];
        let zmap = Arc::new(ZmapDepthGrid::parse(&build_synthetic_zmap()).unwrap());
        let cl_txt = "backhair.gim,,,,\r\nbody04.gim,body05.gim,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n,,,,\r\n";
        let change_list = Arc::new(MpChangeList::parse(cl_txt.as_bytes()).unwrap());
        let texture_keys = [
            ("face.gim", "mp/face.gim"),
            ("backhair.gim", "mp/backhair.gim"),
            ("body04.gim", "mp/body04.gim"),
            ("body05.gim", "mp/body05.gim"),
            ("leye_shadow.gim", "mp/leye_shadow.gim"),
            ("leye.gim", "mp/leye.gim"),
            ("reye_shadow.gim", "mp/reye_shadow.gim"),
            ("reye.gim", "mp/reye.gim"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();

        let mut inst = MotionPortraitInstance::from_mp_bundle(MpBundleAssets {
            bundle_name: "MPV2_TEST".into(),
            face: Arc::new(face),
            zmap,
            change_list,
            texture_keys,
            eyes_behind_face: true,
        });
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        inst.camera.orbit_pitch_deg = 0.0;
        inst.camera.orbit_yaw_deg = 0.0;
        inst.set_sway_scale(0.0, 0.0);
        let meshes = inst.evaluate_meshes();

        let idx = |key: &str| {
            meshes
                .iter()
                .position(|m| m.texture_key == key)
                .unwrap_or_else(|| panic!("missing mesh {key}"))
        };
        let leye_s = idx("mp/leye_shadow.gim");
        let leye_i = idx("mp/leye.gim");
        let reye_s = idx("mp/reye_shadow.gim");
        let face_i = idx("mp/face.gim");
        assert!(leye_s < leye_i && leye_i < face_i);
        assert!(reye_s < face_i);

        // ITOM v2 uses unswapped anatomical anchors: leye on viewer-right, reye on viewer-left
        let vp_mid_x = inst.viewport[0] + inst.viewport[2] * 0.5;
        let leye_mid_x = (meshes[leye_s].positions[0][0] + meshes[leye_s].positions[1][0]) * 0.5;
        let reye_mid_x = (meshes[reye_s].positions[0][0] + meshes[reye_s].positions[1][0]) * 0.5;
        assert!(
            leye_mid_x > vp_mid_x,
            "v2 leye must sit on viewer-right (contour[1])"
        );
        assert!(
            reye_mid_x < vp_mid_x,
            "v2 reye must sit on viewer-left (contour[2])"
        );

        // Native 128/512 scale = 0.25 of 400px viewport (~100px wide)
        let leye_w = (meshes[leye_s].positions[1][0] - meshes[leye_s].positions[0][0]).abs();
        assert!(
            (leye_w - 100.0).abs() < 8.0,
            "expected native ~100px eye quad width, got {leye_w}"
        );

        // Only the primary body variant draws in slot 1 (no stacked alternate pose)
        assert!(meshes.iter().any(|m| m.texture_key == "mp/body04.gim"));
        assert!(!meshes.iter().any(|m| m.texture_key == "mp/body05.gim"));

        // Body center Y honors ITOM layer_transforms[1].center[1] = 0.277 (well below 0.5)
        let body = meshes
            .iter()
            .find(|m| m.texture_key == "mp/body04.gim")
            .unwrap();
        let body_mid_y = (body.positions[0][1] + body.positions[2][1]) * 0.5;
        let canvas_mid_y = inst.viewport[1] + inst.viewport[3] * 0.5;
        assert!(
            body_mid_y > canvas_mid_y + 70.0,
            "body must sit at ITOM center_y=0.277 (mid_y={body_mid_y}, canvas_mid={canvas_mid_y})"
        );
    }

    #[test]
    fn clips_eyes_behind_face_to_expanded_socket_contour() {
        let mut face = ItomFaceData::parse(&build_synthetic_itom()).unwrap();
        // Realistic CW 6-vertex socket contour matching ITOM v2 eye polygons
        face.contours[1].points = vec![
            [0.540, 0.600],
            [0.557, 0.624],
            [0.597, 0.628],
            [0.618, 0.603],
            [0.596, 0.562],
            [0.555, 0.564],
        ];
        // Also test CCW contour on contour[2]
        face.contours[2].points = vec![
            [0.444, 0.600],
            [0.427, 0.564],
            [0.386, 0.562],
            [0.369, 0.603],
            [0.389, 0.628],
            [0.428, 0.624],
        ];
        let mut inst = MotionPortraitInstance::from_mp_bundle(MpBundleAssets {
            bundle_name: "MPV2_CLIP".into(),
            face: Arc::new(face),
            zmap: Arc::new(ZmapDepthGrid::parse(&build_synthetic_zmap()).unwrap()),
            change_list: Arc::new(MpChangeList::default()),
            texture_keys: [
                ("face.gim", "mp/face.gim"),
                ("leye_shadow.gim", "mp/leye_shadow.gim"),
                ("reye_shadow.gim", "mp/reye_shadow.gim"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
            eyes_behind_face: true,
        });
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        inst.camera.orbit_pitch_deg = 0.0;
        inst.camera.orbit_yaw_deg = 0.0;
        inst.set_sway_scale(0.0, 0.0);
        let meshes = inst.evaluate_meshes();
        for key in ["mp/leye_shadow.gim", "mp/reye_shadow.gim"] {
            let m = meshes.iter().find(|m| m.texture_key == key).unwrap();
            assert!(m.positions.len() >= 5, "{key} should be clipped polygon");
            assert_eq!(m.indices.len() % 3, 0);
            let xs: Vec<f32> = m.positions.iter().map(|p| p[0]).collect();
            let width = xs.iter().copied().fold(f32::MIN, f32::max)
                - xs.iter().copied().fold(f32::MAX, f32::min);
            // Expanded contour width is ~0.098 (~40px), much narrower than unclipped 0.25 (~100px)
            assert!(
                width < 60.0,
                "{key} must be clipped well inside cheek boundary (got {width}px)"
            );
            assert!(
                m.uvs
                    .iter()
                    .all(|uv| (0.0..=1.0).contains(&uv[0]) && (0.0..=1.0).contains(&uv[1])),
                "{key} clipped UVs must stay within [0, 1]"
            );
        }
    }

    #[test]
    fn fmot_position_tracks_override_local_pos_without_doubling() {
        let mut pos = [0.153, -0.183, 0.0];
        let mut rot = Mat4::IDENTITY;
        let mut scale = Mat4::IDENTITY;
        let sample = BonePoseSample {
            pos: [Some(0.153), Some(-0.183), None],
            rot_deg: [None; 3],
            scale: [None; 3],
        };
        apply_fmot_sample(&mut pos, &mut rot, &mut scale, &sample);
        assert!((pos[0] - 0.153).abs() < 1e-5);
        assert!((pos[1] + 0.183).abs() < 1e-5);
    }
}
