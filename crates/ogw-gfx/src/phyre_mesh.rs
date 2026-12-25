//! Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) 3D mesh, skeleton, skinning, material,
//! and multi-part scene projection module.

use std::collections::BTreeSet;

use crate::compositor::{
    AlphaMode, DrawCommand, Mesh3dCommand, MeshCommand, MeshTransform, TextureRef, VIRTUAL_HEIGHT,
    VIRTUAL_WIDTH,
};
use crate::gim::Result;
use crate::phyre_common::{
    cross3, decode_array_fixups, dot3, mat4_from_offset_yaw_scale, mat4_identity, mat4_mul,
    mat4_transform_point, mat4_transform_vector, normalize3, parse_phyr_container, read_cstr_at,
    read_f32_be, read_i32_be, read_mat4_be, read_u16_be, read_u32_be, read_uleb128,
    ArrayFixupField, Mat4, PhyrContainer, PhyrInstanceList, PhyreTransform,
    INSTANCE_LIST_HEADER_SIZE,
};
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

const MESH_SEGMENT_MIN_SIZE: usize = 104;
const DATA_BLOCK_GCM_MIN_SIZE: usize = 80;
const PNODE_SIZE: usize = 96;
const PSKIN_BONE_REMAP_SIZE: usize = 4;

/// Bone index remap entry from `PSkinBoneRemap` (4 bytes, big-endian).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhyreSkinBoneRemap {
    /// Index into `PMesh::m_defaultPose` / `m_currentPose` / FK `world` array.
    pub hierarchy_matrix_index: u16,
    /// Index into `PMesh::m_skeletonMatrices` (Inverse Bind Matrices).
    pub skeleton_matrix_index: u16,
}

/// Scene-graph node decoded from `PNode` (96 bytes, big-endian).
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreNode {
    pub name: String,
    pub parent_index: Option<usize>,
    pub first_child_index: Option<usize>,
    pub next_index: Option<usize>,
    /// Local transform matrix in row-major, row-vector layout (`v' = v * M`).
    pub local_matrix: Mat4,
}

/// Skeletal bind pose, inverse bind matrices, names, and parent hierarchy decoded from `PMesh`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreSkeleton {
    /// Inverse Bind Matrices (`m_skeletonMatrices`, length `n_skel`).
    pub inverse_bind_matrices: Vec<Mat4>,
    /// Local bind-pose matrices (`m_defaultPose`, length `n_def`).
    pub default_pose: Vec<Mat4>,
    /// Runtime local pose buffers (`m_currentPose`, length `n_def`, initialized from file).
    pub current_pose: Vec<Mat4>,
    /// Bone names ordered via `PString` `array_fixups` (index `0` is empty `""` root sentinel).
    pub matrix_names: Vec<String>,
    /// Parent bone indices (`-1` = root), length `n_def`.
    pub matrix_parents: Vec<i32>,
}

impl PhyreSkeleton {
    /// Decomposes every bone's `default_pose` matrix into local TRS transforms.
    pub fn default_trs(&self) -> Vec<PhyreTransform> {
        self.default_pose
            .iter()
            .map(PhyreTransform::from_mat4)
            .collect()
    }

    /// Computes hierarchical world matrices (`world[i] = local[i] * world[parent[i]]`) using
    /// row-major, row-vector multiplication, optionally rooted at `root_world` (e.g. attaching
    /// `hair`/`face` to `body::world[head]` or accessories to `+<bone>`).
    pub fn compute_world_matrices(
        &self,
        local_poses: Option<&[PhyreTransform]>,
        root_world: Option<&Mat4>,
    ) -> Vec<Mat4> {
        let n = self.default_pose.len();
        let mut locals = Vec::with_capacity(n);
        for i in 0..n {
            let m = if let Some(poses) = local_poses.and_then(|p| p.get(i)) {
                poses.to_mat4()
            } else {
                self.default_pose[i]
            };
            locals.push(m);
        }
        self.compute_world_matrices_from_local_mats(&locals, root_world)
    }

    /// Computes hierarchical world matrices directly from local row-major matrices.
    pub fn compute_world_matrices_from_local_mats(
        &self,
        local_mats: &[Mat4],
        root_world: Option<&Mat4>,
    ) -> Vec<Mat4> {
        let n = self.default_pose.len().min(local_mats.len());
        let mut world = vec![mat4_identity(); n];
        let mut resolved = vec![false; n];
        let mut visiting = vec![false; n];

        fn resolve_bone(
            i: usize,
            parents: &[i32],
            locals: &[Mat4],
            root_world: Option<&Mat4>,
            world: &mut [Mat4],
            resolved: &mut [bool],
            visiting: &mut [bool],
        ) -> Mat4 {
            if resolved[i] {
                return world[i];
            }
            if visiting[i] {
                return locals[i];
            }
            visiting[i] = true;
            let p_idx = parents.get(i).copied().unwrap_or(-1);
            let m = if p_idx >= 0 && (p_idx as usize) < world.len() && (p_idx as usize) != i {
                let pm = resolve_bone(
                    p_idx as usize,
                    parents,
                    locals,
                    root_world,
                    world,
                    resolved,
                    visiting,
                );
                mat4_mul(&locals[i], &pm)
            } else if let Some(rw) = root_world {
                mat4_mul(&locals[i], rw)
            } else {
                locals[i]
            };
            visiting[i] = false;
            world[i] = m;
            resolved[i] = true;
            m
        }

        for i in 0..n {
            resolve_bone(
                i,
                &self.matrix_parents,
                local_mats,
                root_world,
                &mut world,
                &mut resolved,
                &mut visiting,
            );
        }
        world
    }

    /// Finds a bone index by name (exact match first, then ASCII case-insensitive fallback
    /// for assets like `palm_r` vs `palm_R`).
    pub fn find_bone_index(&self, name: &str) -> Option<usize> {
        if let Some(idx) = self.matrix_names.iter().position(|n| n == name) {
            return Some(idx);
        }
        let target_low = name.to_ascii_lowercase();
        self.matrix_names
            .iter()
            .position(|n| n.to_ascii_lowercase() == target_low)
    }

    /// Queries a named bone's world matrix from an evaluated FK `world_mats` slice.
    pub fn find_bone_world_matrix(&self, world_mats: &[Mat4], name: &str) -> Option<Mat4> {
        let idx = self.find_bone_index(name)?;
        world_mats.get(idx).copied()
    }
}

/// Resolved material binding linking a material slot to its exact imported texture/shader paths.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhyreMaterialBinding {
    pub material_index: u32,
    pub texture_ref: Option<String>,
    pub shader_ref: Option<String>,
}

/// Single parsed submesh (`PMeshSegment` + matched `PDataBlockGCM` streams) from a `.dae.phyre`.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreSubmesh {
    pub vertex_count: u32,
    pub index_count: u32,
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u16>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub material_index: u32,
    pub matrix_index: i32,
    pub skin_bones: Vec<PhyreSkinBoneRemap>,
    pub skin_weights: Vec<[f32; 4]>,
    pub skin_indices: Vec<[u8; 4]>,
    /// Exact imported texture subpath resolved via `material_index` -> `PMaterial` -> `PParameterBuffer`
    /// -> `PUserFixup` -> `PAssetReferenceImport`.
    pub resolved_texture_ref: Option<String>,
}

/// Parsed Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) 3D mesh asset.
#[derive(Debug, Clone, PartialEq)]
pub struct PhyreMesh {
    pub submeshes: Vec<PhyreSubmesh>,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    /// Deduplicated texture asset references (`.dds` / `.tga` / `.png` / `.gim`).
    pub texture_refs: Vec<String>,
    /// All deduplicated `PAssetReference` / `PAssetReferenceImport` asset strings.
    pub asset_refs: Vec<String>,
    /// Parsed `PMesh` skeleton (IBMs, default/current poses, names, parents) if present.
    pub skeleton: Option<PhyreSkeleton>,
    /// Parsed `PNode` scene hierarchy (names via `array_fixups`, parent/child/next links).
    pub nodes: Vec<PhyreNode>,
    /// Per-material texture/shader bindings resolved from `PMaterial` / `PParameterBuffer` / `PUserFixup`.
    pub materials: Vec<PhyreMaterialBinding>,
    /// Exact `PAssetReferenceImport` paths in `array_fixups` order.
    pub import_refs: Vec<String>,
}

impl PhyreMesh {
    /// Queries a named node's world matrix by walking `PNode` parent links (exact match first,
    /// then ASCII case-insensitive fallback).
    pub fn find_node_world_matrix(&self, name: &str) -> Option<Mat4> {
        let idx = self.nodes.iter().position(|n| n.name == name).or_else(|| {
            let low = name.to_ascii_lowercase();
            self.nodes
                .iter()
                .position(|n| n.name.to_ascii_lowercase() == low)
        })?;
        let mut m = self.nodes[idx].local_matrix;
        let mut p = self.nodes[idx].parent_index;
        let mut steps = 0usize;
        while let Some(pi) = p {
            if pi >= self.nodes.len() || steps > self.nodes.len() {
                break;
            }
            m = mat4_mul(&m, &self.nodes[pi].local_matrix);
            p = self.nodes[pi].parent_index;
            steps += 1;
        }
        Some(m)
    }

    /// Evaluates optional skeletal skinning and emits [`DrawCommand::Mesh3d`] commands for every
    /// submesh whose `texture_resolver` yields a GPU texture cache key.
    pub fn render_to_commands<F>(
        &self,
        world_mats: Option<&[Mat4]>,
        camera: &PhyreCamera,
        opts: &PhyreRenderOptions,
        mut texture_resolver: F,
    ) -> Vec<DrawCommand>
    where
        F: FnMut(&PhyreSubmesh) -> Option<String>,
    {
        let mut out = Vec::new();
        for sub in &self.submeshes {
            let Some(tex_key) = texture_resolver(sub) else {
                continue;
            };
            let (positions, normals) = match (self.skeleton.as_ref(), world_mats) {
                (Some(skel), Some(wm)) => sub.skin_vertices(skel, wm),
                _ => (sub.positions.clone(), sub.normals.clone()),
            };
            let mcs = sub.project_skinned_to_mesh3d(tex_key, &positions, &normals, camera, opts);
            for mc in mcs {
                out.push(DrawCommand::Mesh3d(mc));
            }
        }
        out
    }
}

/// Perspective camera parameters used when projecting a [`PhyreSubmesh`] into virtual `480×272`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreCameraParams {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub fov_y_deg: f32,
    pub aspect: f32,
}

impl Default for PhyreCameraParams {
    fn default() -> Self {
        Self {
            eye: [0.0, 1.0, 3.0],
            target: [0.0, 1.0, 0.0],
            fov_y_deg: 40.0,
            aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
        }
    }
}

/// Full right-handed Y-up perspective camera supporting explicit `up`, `near`, and `far` planes
/// (including telephoto VN lenses such as `fov_y_deg = 6.5°–9.0°` at `z = 8.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreCamera {
    pub eye: [f32; 3],
    pub target: [f32; 3],
    pub up: [f32; 3],
    pub fov_y_deg: f32,
    pub aspect: f32,
    pub near: f32,
    pub far: f32,
}

impl Default for PhyreCamera {
    fn default() -> Self {
        Self {
            eye: [0.0, 1.23, 8.0],
            target: [0.0, 1.23, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_y_deg: 7.5,
            aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
            near: 0.05,
            far: 500.0,
        }
    }
}

impl From<&PhyreCameraParams> for PhyreCamera {
    fn from(p: &PhyreCameraParams) -> Self {
        Self {
            eye: p.eye,
            target: p.target,
            up: [0.0, 1.0, 0.0],
            fov_y_deg: p.fov_y_deg,
            aspect: p.aspect,
            near: 0.05,
            far: 500.0,
        }
    }
}

impl PhyreCamera {
    /// Projects a world-space point into virtual `480×272` screen space together with
    /// `(view_z, ndc_depth)`.
    pub fn project_world_point(&self, world: [f32; 3]) -> ([f32; 2], f32, f32) {
        let view = LookAtBasis::from_eye_target_up(self.eye, self.target, self.up);
        let near = self.near.max(0.001);
        let far = self.far.max(near + 0.01);
        let fov_rad = self.fov_y_deg.clamp(0.5, 170.0).to_radians();
        let f = 1.0 / (fov_rad * 0.5).tan();
        let aspect = self.aspect.max(0.01);

        let rel = [
            world[0] - self.eye[0],
            world[1] - self.eye[1],
            world[2] - self.eye[2],
        ];
        let vx = dot3(rel, view.right);
        let vy = dot3(rel, view.up);
        let vz = dot3(rel, view.forward);

        let safe_z = vz.max(near);
        let ndc_x = (vx * f / aspect) / safe_z;
        let ndc_y = (vy * f) / safe_z;
        let sx = (ndc_x * 0.5 + 0.5) * VIRTUAL_WIDTH;
        let sy = (0.5 - ndc_y * 0.5) * VIRTUAL_HEIGHT;
        // Perspective-correct NDC depth in [0, 1] matching wgpu / Direct3D depth range.
        let ndc_z = (far / (far - near)) * (1.0 - near / safe_z);
        ([sx, sy], vz, ndc_z.clamp(0.0, 1.0))
    }
}

/// Lighting & shading preset applied to projected PhyreEngine 3D characters and stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PhyreLightingPreset {
    /// Clean neutral-bright key light with soft cool shadow floor and subtle cool-white rim.
    #[default]
    Studio,
    /// Golden-hour low-side key light with soft violet-rose shadow fill and warm golden rim.
    WarmSunset,
    /// Cool moonlight key light with sapphire-blue shadow fill and crisp cyan-silver rim.
    CoolNight,
    /// Unlit reference mode preserving pure texture albedo (`[1.0, 1.0, 1.0, 1.0]`, zero rim).
    Flat,
}

#[derive(Debug, Clone, Copy)]
struct PhyreLightingParams {
    key_light_dir: [f32; 3],
    shadow_color: [f32; 3],
    lit_color: [f32; 3],
    rim_color: [f32; 3],
    rim_strength: f32,
    stage_shadow: [f32; 3],
    stage_lit: [f32; 3],
}

impl PhyreLightingPreset {
    const ALL: [Self; 4] = [Self::Studio, Self::WarmSunset, Self::CoolNight, Self::Flat];

    /// Human-readable label for UI selectors and debug overlays.
    pub const fn label(&self) -> &'static str {
        match self {
            Self::Studio => "Studio",
            Self::WarmSunset => "Warm Sunset",
            Self::CoolNight => "Cool Night",
            Self::Flat => "Flat",
        }
    }

    /// Returns all available lighting presets in cycle order.
    pub const fn all() -> &'static [Self] {
        &Self::ALL
    }

    /// Advances to the next lighting preset, wrapping back to [`Self::Studio`].
    pub const fn next(&self) -> Self {
        match self {
            Self::Studio => Self::WarmSunset,
            Self::WarmSunset => Self::CoolNight,
            Self::CoolNight => Self::Flat,
            Self::Flat => Self::Studio,
        }
    }

    /// Steps back to the previous lighting preset, wrapping to [`Self::Flat`].
    pub const fn prev(&self) -> Self {
        match self {
            Self::Studio => Self::Flat,
            Self::WarmSunset => Self::Studio,
            Self::CoolNight => Self::WarmSunset,
            Self::Flat => Self::CoolNight,
        }
    }

    fn key_light_dir(self) -> [f32; 3] {
        normalize3(self.params().key_light_dir)
    }

    const fn params(self) -> PhyreLightingParams {
        match self {
            Self::Studio => PhyreLightingParams {
                key_light_dir: [0.35, 0.65, 0.67],
                shadow_color: [0.66, 0.68, 0.75],
                lit_color: [1.02, 1.01, 1.00],
                rim_color: [0.92, 0.96, 1.05],
                rim_strength: 0.18,
                stage_shadow: [0.80, 0.81, 0.85],
                stage_lit: [1.00, 1.00, 1.00],
            },
            Self::WarmSunset => PhyreLightingParams {
                key_light_dir: [0.78, 0.28, 0.56],
                shadow_color: [0.68, 0.55, 0.66],
                lit_color: [1.14, 0.94, 0.76],
                rim_color: [1.18, 0.88, 0.56],
                rim_strength: 0.24,
                stage_shadow: [0.80, 0.72, 0.78],
                stage_lit: [1.08, 0.95, 0.82],
            },
            Self::CoolNight => PhyreLightingParams {
                key_light_dir: [-0.45, 0.68, 0.58],
                shadow_color: [0.48, 0.54, 0.72],
                lit_color: [0.78, 0.88, 1.06],
                rim_color: [0.76, 0.94, 1.18],
                rim_strength: 0.26,
                stage_shadow: [0.62, 0.68, 0.82],
                stage_lit: [0.82, 0.90, 1.04],
            },
            Self::Flat => PhyreLightingParams {
                key_light_dir: [0.35, 0.65, 0.67],
                shadow_color: [1.0, 1.0, 1.0],
                lit_color: [1.0, 1.0, 1.0],
                rim_color: [0.0, 0.0, 0.0],
                rim_strength: 0.0,
                stage_shadow: [1.0, 1.0, 1.0],
                stage_lit: [1.0, 1.0, 1.0],
            },
        }
    }
}

/// Rendering options for [`PhyreSubmesh::project_skinned_to_mesh3d`] and [`PhyreMesh::render_to_commands`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreRenderOptions {
    /// World transform matrix applied to vertices & normals (`row-major, row-vector`).
    pub model_matrix: Mat4,
    /// When `true` (default for PhyreEngine PS3 textures decoded top-down), flips `v` to `1.0 - v`
    /// so OpenGL/GCM `v = 0` (bottom) maps to the bottom row of the top-down RGBA texture.
    pub flip_v: bool,
    /// When `true` (default for PhyreEngine), uses hardware `AddressMode::Repeat`.
    pub wrap_repeat: bool,
    /// Alpha handling mode (default [`AlphaMode::Opaque`] so character DXT5 mask alpha does not erase pixels).
    pub alpha_mode: AlphaMode,
    pub depth_test: bool,
    pub depth_write: bool,
    pub cull_backface: bool,
    /// Normalized directional light vector pointing toward the light source.
    pub light_dir: [f32; 3],
    /// Constant RGBA tint multiplier.
    pub tint: [f32; 4],
    /// When `true`, sorts triangles back-to-front by average view-space Z.
    pub painter_sort: bool,
    /// Mood lighting preset applied to half-Lambert, cel ramp, shadow fill, and rim tints.
    pub lighting_preset: PhyreLightingPreset,
    /// Enables soft anime cel/half-Lambert shading and view-dependent Fresnel rim highlight
    /// (enabled for [`Self::character`], disabled for stage helpers).
    pub cel_shading: bool,
}

impl Default for PhyreRenderOptions {
    fn default() -> Self {
        Self::character()
    }
}

impl PhyreRenderOptions {
    /// Recommended options for PhyreEngine character parts (`body`, `hair`, `face`, accessories):
    /// `flip_v = true`, `wrap_repeat = true`, `AlphaMode::Opaque` (ignores DXT5 lighting mask alpha),
    /// soft anime cel/half-Lambert + subtle Fresnel rim enabled with [`PhyreLightingPreset::Studio`].
    pub fn character() -> Self {
        let lighting_preset = PhyreLightingPreset::Studio;
        Self {
            model_matrix: mat4_identity(),
            flip_v: true,
            wrap_repeat: true,
            alpha_mode: AlphaMode::Opaque,
            depth_test: true,
            depth_write: true,
            cull_backface: false,
            light_dir: lighting_preset.key_light_dir(),
            tint: [1.0, 1.0, 1.0, 1.0],
            painter_sort: true,
            lighting_preset,
            cel_shading: true,
        }
    }

    /// Recommended options for opaque static stage geometry (natural gentle lighting, no character rim).
    pub fn stage_opaque() -> Self {
        let lighting_preset = PhyreLightingPreset::Studio;
        Self {
            model_matrix: mat4_identity(),
            flip_v: true,
            wrap_repeat: true,
            alpha_mode: AlphaMode::Opaque,
            depth_test: true,
            depth_write: true,
            cull_backface: false,
            light_dir: lighting_preset.key_light_dir(),
            tint: [1.0, 1.0, 1.0, 1.0],
            painter_sort: false,
            lighting_preset,
            cel_shading: false,
        }
    }

    /// Recommended options for depth-tested, non-depth-writing transparent stage overlays
    /// (natural gentle lighting, no character rim).
    pub fn stage_transparent() -> Self {
        let lighting_preset = PhyreLightingPreset::Studio;
        Self {
            model_matrix: mat4_identity(),
            flip_v: true,
            wrap_repeat: true,
            alpha_mode: AlphaMode::AlphaBlend,
            depth_test: true,
            depth_write: false,
            cull_backface: false,
            light_dir: lighting_preset.key_light_dir(),
            tint: [1.0, 1.0, 1.0, 1.0],
            painter_sort: true,
            lighting_preset,
            cel_shading: false,
        }
    }

    /// Sets [`Self::lighting_preset`] and aligns [`Self::light_dir`] to that preset's key light angle.
    pub fn with_lighting_preset(mut self, preset: PhyreLightingPreset) -> Self {
        self.lighting_preset = preset;
        self.light_dir = preset.key_light_dir();
        self
    }
}

/// One mesh + optional FK pose + rendering options entry for multi-mesh scene compositing.
pub struct PhyreScenePart<'a> {
    pub mesh: &'a PhyreMesh,
    pub world_mats: Option<&'a [Mat4]>,
    pub options: PhyreRenderOptions,
    pub resolve_texture: &'a dyn Fn(&PhyreSubmesh) -> Option<String>,
}

/// Composes multiple meshes (e.g., stage + multi-part skinned character rigs + accessories)
/// into an ordered list of [`DrawCommand`]s sharing the compositor's `Depth32Float` buffer:
/// all opaque and alpha-tested draws are emitted first, followed by depth-sorted alpha-blended draws.
pub fn compose_phyre_scene_commands(
    parts: &[PhyreScenePart<'_>],
    camera: &PhyreCamera,
) -> Vec<DrawCommand> {
    let mut opaque = Vec::new();
    let mut transparent: Vec<(f32, DrawCommand)> = Vec::new();
    let view = LookAtBasis::from_eye_target_up(camera.eye, camera.target, camera.up);

    for part in parts {
        for sub in &part.mesh.submeshes {
            let Some(tex_key) = (part.resolve_texture)(sub) else {
                continue;
            };
            let (positions, normals) = match (part.mesh.skeleton.as_ref(), part.world_mats) {
                (Some(skel), Some(wm)) => sub.skin_vertices(skel, wm),
                _ => (sub.positions.clone(), sub.normals.clone()),
            };
            let mcs =
                sub.project_skinned_to_mesh3d(tex_key, &positions, &normals, camera, &part.options);
            match part.options.alpha_mode {
                AlphaMode::Opaque | AlphaMode::AlphaTest { .. } => {
                    for mc in mcs {
                        opaque.push(DrawCommand::Mesh3d(mc));
                    }
                }
                AlphaMode::AlphaBlend => {
                    let center = [
                        (sub.bounds_min[0] + sub.bounds_max[0]) * 0.5,
                        (sub.bounds_min[1] + sub.bounds_max[1]) * 0.5,
                        (sub.bounds_min[2] + sub.bounds_max[2]) * 0.5,
                    ];
                    let wc = mat4_transform_point(&part.options.model_matrix, center);
                    let rel = [
                        wc[0] - camera.eye[0],
                        wc[1] - camera.eye[1],
                        wc[2] - camera.eye[2],
                    ];
                    let view_z = dot3(rel, view.forward);
                    for mc in mcs {
                        transparent.push((view_z, DrawCommand::Mesh3d(mc)));
                    }
                }
            }
        }
    }

    transparent.sort_by(|a, b| b.0.total_cmp(&a.0));
    opaque.extend(transparent.into_iter().map(|(_, cmd)| cmd));
    opaque
}

/// CPU helper for sampling an RGBA8888 texture with `Repeat` UV addressing (`rem_euclid(1.0)`).
pub fn sample_rgba_repeat(rgba: &[u8], width: u32, height: u32, u: f32, v: f32) -> [u8; 4] {
    if width == 0 || height == 0 || rgba.len() < (width as usize) * (height as usize) * 4 {
        return [0, 0, 0, 0];
    }
    let wu = u.rem_euclid(1.0);
    let wv = v.rem_euclid(1.0);
    let x = ((wu * width as f32).floor() as u32).min(width - 1) as usize;
    let y = ((wv * height as f32).floor() as u32).min(height - 1) as usize;
    let off = (y * width as usize + x) * 4;
    [rgba[off], rgba[off + 1], rgba[off + 2], rgba[off + 3]]
}

/// Projected 2D virtual-space vertex with depth, UV, and soft half-Lambert lighting tint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreProjectedVertex {
    pub position: [f32; 2],
    pub depth: f32,
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl PhyreSubmesh {
    /// Applies row-vector linear blend skinning (`skin[b] = ibm[skel] * world[hier]`,
    /// `p' = p * M_v`, `n' = normalize(n * M_v)`) using `world_mats` computed from FK.
    ///
    /// Falls back gracefully to a rigid transform (`world_mats[self.matrix_index]`) for
    /// static/unskinned meshes attached to a bone, or raw bind-pose geometry if unskinned.
    pub fn skin_vertices(
        &self,
        skeleton: &PhyreSkeleton,
        world_mats: &[Mat4],
    ) -> (Vec<[f32; 3]>, Vec<[f32; 3]>) {
        if self.skin_bones.is_empty()
            || self.skin_weights.len() != self.positions.len()
            || self.skin_indices.len() != self.positions.len()
        {
            if self.matrix_index >= 0 && (self.matrix_index as usize) < world_mats.len() {
                let m = &world_mats[self.matrix_index as usize];
                let pos = self
                    .positions
                    .iter()
                    .map(|&p| mat4_transform_point(m, p))
                    .collect();
                let nrm = self
                    .normals
                    .iter()
                    .map(|&n| transform_normal_safe(m, n))
                    .collect();
                return (pos, nrm);
            }
            let nrm = self.normals.iter().map(|&n| normalize3(n)).collect();
            return (self.positions.clone(), nrm);
        }

        // Build per-segment skinning matrix palette: skin[b] = ibm[skel_idx] * world[hier_idx].
        let mut palette = Vec::with_capacity(self.skin_bones.len());
        for remap in &self.skin_bones {
            let hi = remap.hierarchy_matrix_index as usize;
            let si = remap.skeleton_matrix_index as usize;
            let ibm = skeleton
                .inverse_bind_matrices
                .get(si)
                .copied()
                .unwrap_or_else(mat4_identity);
            let wm = world_mats.get(hi).copied().unwrap_or_else(mat4_identity);
            palette.push(mat4_mul(&ibm, &wm));
        }

        let n_verts = self.positions.len();
        let has_normals = self.normals.len() == n_verts;
        let mut out_pos = Vec::with_capacity(n_verts);
        let mut out_nrm = Vec::with_capacity(if has_normals { n_verts } else { 0 });

        for vi in 0..n_verts {
            let p = self.positions[vi];
            let w = self.skin_weights[vi];
            let idx = self.skin_indices[vi];

            let mut mv = [0.0f32; 16];
            let mut wsum = 0.0f32;
            for k in 0..4 {
                let wk = w[k];
                if !wk.is_finite() || wk.abs() <= 1e-8 {
                    continue;
                }
                let bi = idx[k] as usize;
                let mat = palette.get(bi).copied().unwrap_or_else(mat4_identity);
                for (dst, &src) in mv.iter_mut().zip(mat.iter()) {
                    *dst += wk * src;
                }
                wsum += wk;
            }
            if !wsum.is_finite() || wsum <= 1e-6 {
                mv = mat4_identity();
            }

            out_pos.push(mat4_transform_point(&mv, p));
            if has_normals {
                out_nrm.push(transform_normal_safe(&mv, self.normals[vi]));
            }
        }

        (out_pos, out_nrm)
    }

    /// Projects skinned (or static) world vertices using `camera` and `opts`, returning one or
    /// more [`Mesh3dCommand`]s (chunked if vertex count exceeds `u16::MAX`).
    pub fn project_skinned_to_mesh3d(
        &self,
        texture_key: impl Into<String>,
        positions: &[[f32; 3]],
        normals: &[[f32; 3]],
        camera: &PhyreCamera,
        opts: &PhyreRenderOptions,
    ) -> Vec<Mesh3dCommand> {
        if positions.is_empty() || self.indices.len() < 3 {
            return Vec::new();
        }
        let key = texture_key.into();
        let near = camera.near.max(0.001);
        let far = camera.far.max(near + 0.01);
        let view = LookAtBasis::from_eye_target_up(camera.eye, camera.target, camera.up);
        let fov_rad = camera.fov_y_deg.clamp(0.5, 170.0).to_radians();
        let f = 1.0 / (fov_rad * 0.5).tan();
        let aspect = camera.aspect.max(0.01);
        let light_dir = normalize3(opts.light_dir);

        let mut screen_pos = Vec::with_capacity(positions.len());
        let mut depths = Vec::with_capacity(positions.len());
        let mut view_z_list = Vec::with_capacity(positions.len());
        let mut uvs = Vec::with_capacity(positions.len());
        let mut vcolors = Vec::with_capacity(positions.len());

        for (vi, &p) in positions.iter().enumerate() {
            let world = mat4_transform_point(&opts.model_matrix, p);
            let rel = [
                world[0] - camera.eye[0],
                world[1] - camera.eye[1],
                world[2] - camera.eye[2],
            ];
            let vx = dot3(rel, view.right);
            let vy = dot3(rel, view.up);
            let vz = dot3(rel, view.forward);
            view_z_list.push(vz);

            let safe_z = vz.max(near);
            let ndc_x = (vx * f / aspect) / safe_z;
            let ndc_y = (vy * f) / safe_z;
            let sx = (ndc_x * 0.5 + 0.5) * VIRTUAL_WIDTH;
            let sy = (0.5 - ndc_y * 0.5) * VIRTUAL_HEIGHT;
            let ndc_z = (far / (far - near)) * (1.0 - near / safe_z);

            screen_pos.push([sx, sy]);
            depths.push(ndc_z.clamp(0.0, 1.0));

            let uv_raw = self.uvs.get(vi).copied().unwrap_or([0.0, 0.0]);
            uvs.push([
                uv_raw[0],
                if opts.flip_v {
                    1.0 - uv_raw[1]
                } else {
                    uv_raw[1]
                },
            ]);

            let vcol = if opts.lighting_preset == PhyreLightingPreset::Flat {
                [1.0, 1.0, 1.0, 1.0]
            } else if let Some(&n) = normals.get(vi) {
                let world_n = transform_normal_safe(&opts.model_matrix, n);
                let view_dir = normalize3([
                    camera.eye[0] - world[0],
                    camera.eye[1] - world[1],
                    camera.eye[2] - world[2],
                ]);
                shade_vertex_lighting(world_n, view_dir, light_dir, opts)
            } else {
                [1.0, 1.0, 1.0, 1.0]
            };
            vcolors.push(vcol);
        }

        let mut tris: Vec<(f32, [u32; 3])> = Vec::with_capacity(self.indices.len() / 3);
        for tri in self.indices.as_chunks::<3>().0 {
            let i0 = tri[0] as usize;
            let i1 = tri[1] as usize;
            let i2 = tri[2] as usize;
            if i0 >= screen_pos.len() || i1 >= screen_pos.len() || i2 >= screen_pos.len() {
                continue;
            }
            let z0 = view_z_list[i0];
            let z1 = view_z_list[i1];
            let z2 = view_z_list[i2];
            if z0 <= near || z1 <= near || z2 <= near {
                continue;
            }
            tris.push(((z0 + z1 + z2) / 3.0, [i0 as u32, i1 as u32, i2 as u32]));
        }
        if tris.is_empty() {
            return Vec::new();
        }
        if opts.painter_sort {
            tris.sort_by(|a, b| b.0.total_cmp(&a.0));
        }

        if screen_pos.len() <= usize::from(u16::MAX) {
            let mut idx_u16 = Vec::with_capacity(tris.len() * 3);
            for (_, t) in tris {
                idx_u16.push(t[0] as u16);
                idx_u16.push(t[1] as u16);
                idx_u16.push(t[2] as u16);
            }
            return vec![Mesh3dCommand {
                texture: TextureRef::Cached(key),
                positions: screen_pos,
                depths,
                uvs,
                vertex_colors: Some(vcolors),
                indices: idx_u16,
                color: opts.tint,
                alpha_mode: opts.alpha_mode,
                wrap_repeat: opts.wrap_repeat,
                transform: MeshTransform::IDENTITY,
                apply_camera: false,
                depth_test: opts.depth_test,
                depth_write: opts.depth_write,
                cull_backface: opts.cull_backface,
            }];
        }

        let max_tris = usize::from(u16::MAX) / 3;
        let mut commands = Vec::new();
        for chunk in tris.chunks(max_tris) {
            let mut c_pos = Vec::with_capacity(chunk.len() * 3);
            let mut c_dep = Vec::with_capacity(chunk.len() * 3);
            let mut c_uv = Vec::with_capacity(chunk.len() * 3);
            let mut c_col = Vec::with_capacity(chunk.len() * 3);
            let mut c_idx = Vec::with_capacity(chunk.len() * 3);
            for (_, t) in chunk {
                for &vi in t {
                    let u = vi as usize;
                    c_idx.push(c_pos.len() as u16);
                    c_pos.push(screen_pos[u]);
                    c_dep.push(depths[u]);
                    c_uv.push(uvs[u]);
                    c_col.push(vcolors[u]);
                }
            }
            commands.push(Mesh3dCommand {
                texture: TextureRef::Cached(key.clone()),
                positions: c_pos,
                depths: c_dep,
                uvs: c_uv,
                vertex_colors: Some(c_col),
                indices: c_idx,
                color: opts.tint,
                alpha_mode: opts.alpha_mode,
                wrap_repeat: opts.wrap_repeat,
                transform: MeshTransform::IDENTITY,
                apply_camera: false,
                depth_test: opts.depth_test,
                depth_write: opts.depth_write,
                cull_backface: opts.cull_backface,
            });
        }
        commands
    }

    /// Projects this submesh into virtual `480×272` screen space, painter-sorts triangles
    /// back-to-front, computes soft half-Lambert lighting (`0.68 + 0.32 * n_dot_l`),
    /// and returns `(vertices, indices)` ready for [`crate::compositor::SceneCompositor`].
    pub fn project_to_mesh_draw_call(
        &self,
        camera: &PhyreCameraParams,
        model_offset: [f32; 3],
        yaw_rad: f32,
        scale: f32,
        flip_v: bool,
    ) -> (Vec<PhyreProjectedVertex>, Vec<u32>) {
        if self.positions.is_empty() || self.indices.len() < 3 {
            return (Vec::new(), Vec::new());
        }

        let near = 0.05f32;
        let far = 500.0f32;
        let view = LookAtBasis::from_eye_target_up(camera.eye, camera.target, [0.0, 1.0, 0.0]);
        let fov_rad = camera.fov_y_deg.clamp(1.0, 170.0).to_radians();
        let f = 1.0 / (fov_rad * 0.5).tan();
        let aspect = camera.aspect.max(0.01);
        let (sin_y, cos_y) = yaw_rad.sin_cos();
        let light_dir = normalize3([0.35, 0.65, 0.67]);

        let mut projected = Vec::with_capacity(self.positions.len());
        let mut view_z_list = Vec::with_capacity(self.positions.len());

        for (vi, &p) in self.positions.iter().enumerate() {
            let rx = p[0] * cos_y + p[2] * sin_y;
            let ry = p[1];
            let rz = -p[0] * sin_y + p[2] * cos_y;
            let world = [
                rx * scale + model_offset[0],
                ry * scale + model_offset[1],
                rz * scale + model_offset[2],
            ];
            let rel = [
                world[0] - camera.eye[0],
                world[1] - camera.eye[1],
                world[2] - camera.eye[2],
            ];
            let vx = dot3(rel, view.right);
            let vy = dot3(rel, view.up);
            let vz = dot3(rel, view.forward);
            view_z_list.push(vz);

            let safe_z = vz.max(near);
            let ndc_x = (vx * f / aspect) / safe_z;
            let ndc_y = (vy * f) / safe_z;
            let sx = (ndc_x * 0.5 + 0.5) * VIRTUAL_WIDTH;
            let sy = (0.5 - ndc_y * 0.5) * VIRTUAL_HEIGHT;
            let depth = ((safe_z - near) / (far - near)).clamp(0.0, 1.0);

            let uv_raw = self.uvs.get(vi).copied().unwrap_or([0.0, 0.0]);
            let uv = [uv_raw[0], if flip_v { 1.0 - uv_raw[1] } else { uv_raw[1] }];

            let shade = if let Some(&n) = self.normals.get(vi) {
                let rn = normalize3([
                    n[0] * cos_y + n[2] * sin_y,
                    n[1],
                    -n[0] * sin_y + n[2] * cos_y,
                ]);
                let half_lambert = (dot3(rn, light_dir) * 0.5 + 0.5).clamp(0.0, 1.0);
                0.68 + 0.32 * half_lambert
            } else {
                1.0
            };

            projected.push(PhyreProjectedVertex {
                position: [sx, sy],
                depth,
                uv,
                color: [shade, shade, shade, 1.0],
            });
        }

        let tri_count = self.indices.len() / 3;
        let mut tris: Vec<(f32, [u32; 3])> = Vec::with_capacity(tri_count);
        for tri in self.indices.as_chunks::<3>().0 {
            let i0 = tri[0] as usize;
            let i1 = tri[1] as usize;
            let i2 = tri[2] as usize;
            if i0 >= projected.len() || i1 >= projected.len() || i2 >= projected.len() {
                continue;
            }
            let z0 = view_z_list[i0];
            let z1 = view_z_list[i1];
            let z2 = view_z_list[i2];
            if z0 <= near || z1 <= near || z2 <= near {
                continue;
            }
            let avg_z = (z0 + z1 + z2) / 3.0;
            tris.push((avg_z, [i0 as u32, i1 as u32, i2 as u32]));
        }

        tris.sort_by(|a, b| b.0.total_cmp(&a.0));

        let mut out_indices = Vec::with_capacity(tris.len() * 3);
        for (_, t) in tris {
            out_indices.extend_from_slice(&t);
        }

        (projected, out_indices)
    }

    /// Projects this submesh directly into one or more [`MeshCommand`]s ready for
    /// [`crate::compositor::SceneCompositor`] (automatically split if vertex count exceeds `u16::MAX`).
    pub fn project_to_mesh_commands(
        &self,
        texture_key: impl Into<String>,
        camera: &PhyreCameraParams,
        model_offset: [f32; 3],
        yaw_rad: f32,
        scale: f32,
        flip_v: bool,
    ) -> Vec<MeshCommand> {
        let key = texture_key.into();
        let (verts, indices) =
            self.project_to_mesh_draw_call(camera, model_offset, yaw_rad, scale, flip_v);
        if verts.is_empty() || indices.is_empty() {
            return Vec::new();
        }

        if verts.len() <= usize::from(u16::MAX) {
            let avg_shade =
                verts.iter().map(|v| v.color[0]).sum::<f32>() / (verts.len().max(1) as f32);
            let positions = verts.iter().map(|v| v.position).collect();
            let depths = verts.iter().map(|v| v.depth).collect();
            let uvs = verts.iter().map(|v| v.uv).collect();
            let idx_u16 = indices.into_iter().map(|i| i as u16).collect();
            return vec![MeshCommand::projected_3d(
                key,
                positions,
                depths,
                uvs,
                idx_u16,
                [avg_shade, avg_shade, avg_shade, 1.0],
                true,
                true,
                false,
                false,
            )];
        }

        let max_tris = usize::from(u16::MAX) / 3;
        let mut commands = Vec::new();
        for chunk in indices.chunks(max_tris * 3) {
            let mut positions = Vec::with_capacity(chunk.len());
            let mut depths = Vec::with_capacity(chunk.len());
            let mut uvs = Vec::with_capacity(chunk.len());
            let mut idx_u16 = Vec::with_capacity(chunk.len());
            let mut shade_sum = 0.0f32;
            for &vi in chunk {
                let v = verts[vi as usize];
                idx_u16.push(positions.len() as u16);
                positions.push(v.position);
                depths.push(v.depth);
                uvs.push(v.uv);
                shade_sum += v.color[0];
            }
            let avg = shade_sum / (positions.len().max(1) as f32);
            commands.push(MeshCommand::projected_3d(
                key.clone(),
                positions,
                depths,
                uvs,
                idx_u16,
                [avg, avg, avg, 1.0],
                true,
                true,
                false,
                false,
            ));
        }
        commands
    }
}

/// Returns `true` if `data` appears to be a raw PhyreEngine `PHYR` (`GCM\0`) file.
pub fn is_phyre_mesh(data: &[u8]) -> bool {
    data.len() >= PHYR_HEADER_MIN_SIZE
        && &data[0..4] == PHYR_MAGIC
        && &data[0x0c..0x10] == PHYR_PLATFORM_GCM
        && read_u32_be(data, 0x10) > 0
}

#[derive(Debug, Clone)]
struct RawMeshSegment {
    material_index: u32,
    matrix_index: i32,
    skin_bone_count: u32,
    vertex_data_count: u32,
    vertex_count: u32,
    index_count: u32,
    index_byte_size: u32,
    index_vram_offset: u32,
}

#[derive(Debug, Clone)]
struct RawDataBlockGcm {
    stride: u32,
    element_count: u32,
    vram_offset: u32,
}

/// Parses a Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) 3D mesh file (raw or gzipped),
/// including `PMesh` skeleton (`IBMs`, `defaultPose`, `currentPose`, `PString` names, parent
/// indices), `PNode` hierarchy, `PSkinBoneRemap`, `SkinWeights`/`SkinIndices`, and per-material
/// `PAssetReferenceImport` texture resolution.
pub fn decode_phyre_mesh(data: &[u8]) -> Result<PhyreMesh> {
    let container = parse_phyr_container(data)?;
    let af_decoded = decode_array_fixups(container.array_fixups(), &container.lists);
    let vram = container.vram();

    let mut asset_refs_set = BTreeSet::new();
    let mut texture_refs_set = BTreeSet::new();
    let mut import_refs = Vec::new();
    let mut segments = Vec::new();
    let mut data_blocks = Vec::new();
    let mut all_remaps = Vec::new();

    for list in &container.lists {
        let obj_slice = list.objects(&container.data);
        let arr_slice = list.arrays(&container.data);

        match list.class_name.as_str() {
            "PAssetReference" => {
                let full_slice = &container.data[list.objects_range.0..list.arrays_range.1];
                for s in extract_asset_strings(full_slice) {
                    if is_texture_asset_ref(&s) {
                        texture_refs_set.insert(s.clone());
                    }
                    asset_refs_set.insert(s);
                }
            }
            "PAssetReferenceImport" => {
                let id_field = find_af_field(&af_decoded[list.index], 0x04);
                if let Some(field) = id_field {
                    for i in 0..list.count {
                        if let Some(s) =
                            field.offset_for(i).and_then(|o| read_cstr_at(arr_slice, o))
                        {
                            if is_texture_asset_ref(&s) {
                                texture_refs_set.insert(s.clone());
                            }
                            asset_refs_set.insert(s.clone());
                            import_refs.push(s);
                        }
                    }
                } else {
                    for s in extract_asset_strings(arr_slice) {
                        if is_texture_asset_ref(&s) {
                            texture_refs_set.insert(s.clone());
                        }
                        asset_refs_set.insert(s.clone());
                        import_refs.push(s);
                    }
                }
            }
            "PMeshSegment" => {
                let count = list.count;
                if count == 0 {
                    continue;
                }
                let elem_size = if list.objects_size >= count * MESH_SEGMENT_MIN_SIZE
                    && list.objects_size % count == 0
                {
                    list.objects_size / count
                } else {
                    MESH_SEGMENT_MIN_SIZE
                };
                for idx in 0..count {
                    let off = idx * elem_size;
                    if off + 0x40 > obj_slice.len() {
                        break;
                    }
                    let material_index = read_u32_be(obj_slice, off);
                    let matrix_index = read_i32_be(obj_slice, off + 0x04);
                    let skin_bone_count = read_u32_be(obj_slice, off + 0x08);
                    let vertex_data_count = read_u32_be(obj_slice, off + 0x14);
                    let raw_vc = read_u32_be(obj_slice, off + 0x20);
                    let index_count = read_u32_be(obj_slice, off + 0x24);
                    let index_byte_size = read_u32_be(obj_slice, off + 0x34);
                    let index_vram_offset = read_u32_be(obj_slice, off + 0x3c);
                    let vertex_count = raw_vc.saturating_add(1);
                    segments.push(RawMeshSegment {
                        material_index,
                        matrix_index,
                        skin_bone_count,
                        vertex_data_count,
                        vertex_count,
                        index_count,
                        index_byte_size,
                        index_vram_offset,
                    });
                }
            }
            "PDataBlockGCM" => {
                let count = list.count;
                if count == 0 {
                    continue;
                }
                let elem_size = if list.objects_size >= count * DATA_BLOCK_GCM_MIN_SIZE
                    && list.objects_size % count == 0
                {
                    list.objects_size / count
                } else {
                    DATA_BLOCK_GCM_MIN_SIZE
                };
                for idx in 0..count {
                    let off = idx * elem_size;
                    if off + 0x2c > obj_slice.len() {
                        break;
                    }
                    let stride = read_u32_be(obj_slice, off);
                    let element_count = read_u32_be(obj_slice, off + 0x04);
                    let vram_offset = read_u32_be(obj_slice, off + 0x24);
                    if stride > 0 && element_count > 0 {
                        data_blocks.push(RawDataBlockGcm {
                            stride,
                            element_count,
                            vram_offset,
                        });
                    }
                }
            }
            "PSkinBoneRemap" => {
                for idx in 0..list.count {
                    let off = idx * PSKIN_BONE_REMAP_SIZE;
                    if off + PSKIN_BONE_REMAP_SIZE > obj_slice.len() {
                        break;
                    }
                    all_remaps.push(PhyreSkinBoneRemap {
                        hierarchy_matrix_index: read_u16_be(obj_slice, off),
                        skeleton_matrix_index: read_u16_be(obj_slice, off + 2),
                    });
                }
            }
            _ => {}
        }
    }

    // Parse skeleton (`PMesh` + `PMatrix4` + `PString`), `PNode` tree, and exact material chain
    // (`PMeshSegment` -> `PMaterial` -> `PParameterBuffer` -> `PUserFixup` -> `PAssetReferenceImport`).
    let skeleton = decode_skeleton(&container, &af_decoded);
    let nodes = decode_pnodes(&container, &af_decoded);
    let (materials, seg_to_mat_idx) =
        decode_material_bindings_and_segment_map(&container, &import_refs, segments.len());

    // Check whether exact sequential `vertex_data_count` slicing matches `data_blocks.len()`.
    let total_vd: usize = segments.iter().map(|s| s.vertex_data_count as usize).sum();
    let use_exact_vd = !segments.is_empty()
        && segments.iter().all(|s| s.vertex_data_count > 0)
        && total_vd == data_blocks.len();

    let is_valid_block = |blk: &RawDataBlockGcm| -> bool {
        let needed = (blk.element_count as usize).saturating_mul(blk.stride as usize);
        (blk.vram_offset as usize).saturating_add(needed) <= vram.len()
    };

    let mut used = vec![false; data_blocks.len()];
    let mut blk_cursor = 0usize;
    let mut remap_cursor = 0usize;
    let mut submeshes = Vec::new();
    let mut global_min = [f32::INFINITY; 3];
    let mut global_max = [f32::NEG_INFINITY; 3];

    for (seg_idx, seg) in segments.iter().enumerate() {
        let seg_remap_end = remap_cursor
            .saturating_add(seg.skin_bone_count as usize)
            .min(all_remaps.len());
        let seg_remaps = all_remaps[remap_cursor..seg_remap_end].to_vec();
        remap_cursor = seg_remap_end;

        let (blk_range, next_cursor) = if use_exact_vd {
            let start = blk_cursor;
            let end = start + seg.vertex_data_count as usize;
            (start..end, end)
        } else {
            let start_opt = (blk_cursor..data_blocks.len())
                .find(|&bi| {
                    !used[bi]
                        && data_blocks[bi].element_count == seg.vertex_count
                        && data_blocks[bi].stride == 12
                        && is_valid_block(&data_blocks[bi])
                })
                .or_else(|| {
                    (0..data_blocks.len()).find(|&bi| {
                        !used[bi]
                            && data_blocks[bi].element_count == seg.vertex_count
                            && data_blocks[bi].stride == 12
                            && is_valid_block(&data_blocks[bi])
                    })
                });
            let Some(pi) = start_opt else {
                continue;
            };
            let mut end = pi + 1;
            let mut found_uv = false;
            while end < data_blocks.len()
                && !used[end]
                && data_blocks[end].element_count == seg.vertex_count
            {
                let looks_like_next_seg = found_uv
                    && end + 2 < data_blocks.len()
                    && data_blocks[end].stride == 12
                    && data_blocks[end + 1].stride == 12
                    && data_blocks[end + 2].stride == 8
                    && data_blocks[end + 1].element_count == seg.vertex_count
                    && data_blocks[end + 2].element_count == seg.vertex_count;
                if looks_like_next_seg {
                    break;
                }
                if data_blocks[end].stride == 8 {
                    found_uv = true;
                }
                end += 1;
            }
            (pi..end, blk_cursor.max(end))
        };
        blk_cursor = next_cursor;

        if seg.index_count == 0 {
            continue;
        }

        // Select vertex streams inside `blk_range` cleanly (handles stage segments whose
        // stride-16 color stream sits between Normal(12) and ST(8)!).
        let mut pos_idx = None;
        let mut nrm_idx = None;
        let mut uv_idx = None;
        let mut weights_idx = None;
        let mut skin_idx_blk = None;

        for bi in blk_range {
            let blk = &data_blocks[bi];
            if !is_valid_block(blk) || blk.element_count != seg.vertex_count {
                continue;
            }
            used[bi] = true;
            match blk.stride {
                12 if pos_idx.is_none() => pos_idx = Some(bi),
                12 if nrm_idx.is_none() => nrm_idx = Some(bi),
                8 if uv_idx.is_none() => uv_idx = Some(bi),
                16 if seg.skin_bone_count > 0 => weights_idx = Some(bi),
                4 if seg.skin_bone_count > 0 => skin_idx_blk = Some(bi),
                _ => {}
            }
        }

        let Some(pi) = pos_idx else {
            continue;
        };

        let indices = read_indices_u16_be(vram, seg);
        if indices.is_empty() {
            continue;
        }

        let positions = read_vec3_be(vram, &data_blocks[pi]);
        let normals = nrm_idx
            .map(|ni| read_vec3_be(vram, &data_blocks[ni]))
            .unwrap_or_default();
        let uvs = uv_idx
            .map(|ui| read_vec2_be(vram, &data_blocks[ui]))
            .unwrap_or_default();
        let skin_weights = weights_idx
            .map(|wi| read_vec4_be(vram, &data_blocks[wi]))
            .unwrap_or_default();
        let skin_indices = skin_idx_blk
            .map(|si| read_u8x4(vram, &data_blocks[si]))
            .unwrap_or_default();

        let (bounds_min, bounds_max) = compute_bounds(&positions);
        for c in 0..3 {
            global_min[c] = global_min[c].min(bounds_min[c]);
            global_max[c] = global_max[c].max(bounds_max[c]);
        }

        let resolved_mat_idx = seg_to_mat_idx
            .get(seg_idx)
            .copied()
            .flatten()
            .map(|m| m as u32)
            .unwrap_or(seg.material_index);

        let resolved_texture_ref = materials
            .iter()
            .find(|m| m.material_index == resolved_mat_idx)
            .and_then(|m| m.texture_ref.clone())
            .or_else(|| {
                if texture_refs_set.len() == 1 {
                    texture_refs_set.iter().next().cloned()
                } else {
                    None
                }
            });

        submeshes.push(PhyreSubmesh {
            vertex_count: seg.vertex_count,
            index_count: seg.index_count,
            positions,
            normals,
            uvs,
            indices,
            bounds_min,
            bounds_max,
            material_index: resolved_mat_idx,
            matrix_index: seg.matrix_index,
            skin_bones: seg_remaps,
            skin_weights,
            skin_indices,
            resolved_texture_ref,
        });
    }

    if !global_min[0].is_finite() {
        global_min = [0.0; 3];
        global_max = [0.0; 3];
    }

    Ok(PhyreMesh {
        submeshes,
        bounds_min: global_min,
        bounds_max: global_max,
        texture_refs: texture_refs_set.into_iter().collect(),
        asset_refs: asset_refs_set.into_iter().collect(),
        skeleton,
        nodes,
        materials,
        import_refs,
    })
}

fn decode_skeleton(
    container: &PhyrContainer,
    af_decoded: &[Vec<ArrayFixupField>],
) -> Option<PhyreSkeleton> {
    let pmesh = container.find_list("PMesh")?;
    let pmat4 = container.find_list("PMatrix4")?;
    if pmesh.count == 0 || pmesh.objects_size < 0x34 {
        return None;
    }

    let pm_obj = pmesh.objects(&container.data);
    let pm_arr = pmesh.arrays(&container.data);
    let n_skel = read_u32_be(pm_obj, 0x0c) as usize;
    let n_def = read_u32_be(pm_obj, 0x1c) as usize;
    let n_names = read_u32_be(pm_obj, 0x24) as usize;
    let n_parents = read_u32_be(pm_obj, 0x2c) as usize;

    let total_expected = n_skel.saturating_add(n_def.saturating_mul(2));
    if n_def == 0 || pmat4.count < n_skel.saturating_add(n_def) {
        return None;
    }

    let m_objs = pmat4.objects(&container.data);
    let read_mat_slice = |start: usize, count: usize| -> Vec<Mat4> {
        let mut out = Vec::with_capacity(count);
        for i in 0..count {
            let off = (start + i) * 64;
            if off + 64 <= m_objs.len() {
                out.push(read_mat4_be(m_objs, off));
            } else {
                out.push(mat4_identity());
            }
        }
        out
    };

    let inverse_bind_matrices = read_mat_slice(0, n_skel);
    let default_pose = read_mat_slice(n_skel, n_def);
    let current_pose = if pmat4.count >= total_expected {
        read_mat_slice(n_skel + n_def, n_def)
    } else {
        default_pose.clone()
    };

    // Parent array stored as big-endian `i32`s in `PMesh.arrays`.
    let parent_off = find_af_field(&af_decoded[pmesh.index], 0x30)
        .and_then(|f| f.offset_for(0))
        .unwrap_or(0);
    let p_count = n_parents.min(pm_arr.len().saturating_sub(parent_off) / 4);
    let mut matrix_parents = Vec::with_capacity(n_def);
    for i in 0..p_count {
        matrix_parents.push(read_i32_be(pm_arr, parent_off + i * 4));
    }
    matrix_parents.resize(n_def, -1);

    // Bone names from `PString` strictly in `array_fixups` order (index 0 = NULL -> "").
    let mut matrix_names = vec![String::new(); n_names.max(n_def)];
    if let Some(pstr) = container.find_list("PString") {
        let str_arr = pstr.arrays(&container.data);
        if let Some(field) = af_decoded[pstr.index].first() {
            for (i, slot) in matrix_names.iter_mut().enumerate().take(pstr.count) {
                if let Some(off) = field.offset_for(i) {
                    if let Some(name) = read_cstr_at(str_arr, off) {
                        *slot = name;
                    }
                }
            }
        }
    }
    matrix_names.truncate(n_def);

    Some(PhyreSkeleton {
        inverse_bind_matrices,
        default_pose,
        current_pose,
        matrix_names,
        matrix_parents,
    })
}

fn decode_pnodes(container: &PhyrContainer, af_decoded: &[Vec<ArrayFixupField>]) -> Vec<PhyreNode> {
    let Some(plist) = container.find_list("PNode") else {
        return Vec::new();
    };
    if plist.count == 0 {
        return Vec::new();
    }
    let objs = plist.objects(&container.data);
    let arrs = plist.arrays(&container.data);
    let name_field = find_af_field(&af_decoded[plist.index], 0x50);

    let links = decode_pnode_links(container, plist);

    let mut nodes = Vec::with_capacity(plist.count);
    for i in 0..plist.count {
        let off = i * PNODE_SIZE;
        if off + PNODE_SIZE > objs.len() {
            break;
        }
        let local_matrix = read_mat4_be(objs, off + 0x10);
        let name = name_field
            .and_then(|f| f.offset_for(i))
            .and_then(|o| read_cstr_at(arrs, o))
            .unwrap_or_default();
        nodes.push(PhyreNode {
            name,
            parent_index: links.parents.get(i).copied().flatten(),
            first_child_index: links.first_children.get(i).copied().flatten(),
            next_index: links.nexts.get(i).copied().flatten(),
            local_matrix,
        });
    }
    nodes
}

struct PNodeLinks {
    parents: Vec<Option<usize>>,
    first_children: Vec<Option<usize>>,
    nexts: Vec<Option<usize>>,
}

/// Extracts `PNode::{m_parent, m_firstChild, m_next}` links from the `0x7b`/`0x7c` records in
/// `pointer_fixups` (matching `target_list == pnode.index` and verifying parent/child consistency).
fn decode_pnode_links(container: &PhyrContainer, plist: &PhyrInstanceList) -> PNodeLinks {
    let pf = container.pointer_fixups();
    let cnt = plist.count;
    let mut parents = vec![None; cnt];
    let mut first_children = vec![None; cnt];
    let mut nexts = vec![None; cnt];
    if pf.is_empty() || cnt == 0 {
        return PNodeLinks {
            parents,
            first_children,
            nexts,
        };
    }

    let bm_len = cnt.div_ceil(8);
    for start in 0..pf.len() {
        if pf[start] != 0x7b {
            continue;
        }
        let mut pos = start + 1;
        let Ok(_field_uleb) = read_uleb128(pf, &mut pos) else {
            continue;
        };
        let Ok(target_list) = read_uleb128(pf, &mut pos) else {
            continue;
        };
        if target_list as usize != plist.index {
            continue;
        }
        if pos + 2 > pf.len() || pf[pos] != 0x01 || pf[pos + 1] != 0x00 {
            continue;
        }
        pos += 2;
        if pos + cnt.saturating_sub(1) > pf.len() {
            continue;
        }
        let mut cand_parents = vec![None; cnt];
        let mut valid = true;
        for (i, slot) in cand_parents.iter_mut().enumerate().skip(1) {
            let p = pf[pos + i - 1] as usize;
            if p >= cnt {
                valid = false;
                break;
            }
            *slot = Some(p);
        }
        if !valid {
            continue;
        }
        pos += cnt.saturating_sub(1);
        parents = cand_parents;

        for dst in [&mut first_children, &mut nexts] {
            if pos >= pf.len() || pf[pos] != 0x7c {
                break;
            }
            pos += 1;
            let Ok(_fd) = read_uleb128(pf, &mut pos) else {
                break;
            };
            let Ok(tl) = read_uleb128(pf, &mut pos) else {
                break;
            };
            if tl as usize != plist.index || pos + bm_len > pf.len() {
                break;
            }
            let bm = &pf[pos..pos + bm_len];
            pos += bm_len;
            for (i, slot) in dst.iter_mut().enumerate() {
                if (bm[i >> 3] >> (i & 7)) & 1 != 0 {
                    let Ok(idx) = read_uleb128(pf, &mut pos) else {
                        break;
                    };
                    if (idx as usize) < cnt {
                        *slot = Some(idx as usize);
                    }
                }
            }
        }
        break;
    }

    PNodeLinks {
        parents,
        first_children,
        nexts,
    }
}

/// Resolves per-material `texture_ref` and per-`PMeshSegment` material index by following the
/// real PhyreEngine pointer chain in `pointer_fixups`:
/// `PMeshSegment[seg_idx] -> PMaterial[mat_idx] -> PParameterBuffer (list_idx) -> PUserFixup -> PAssetReferenceImport[imp_idx]`.
fn decode_material_bindings_and_segment_map(
    container: &PhyrContainer,
    import_refs: &[String],
    seg_count: usize,
) -> (Vec<PhyreMaterialBinding>, Vec<Option<usize>>) {
    let pf = container.pointer_fixups();
    if pf.is_empty() || import_refs.is_empty() {
        return (Vec::new(), Vec::new());
    }

    // 1. Decode `PParameterBuffer` index -> imported texture path (`58 31 <pb_idx> <target> 48 39 <uf_idx>`).
    let pb_list_indices: Vec<usize> = container
        .lists
        .iter()
        .filter(|l| l.class_name == "PParameterBuffer")
        .map(|l| l.index)
        .collect();
    let mut pb_tex_by_idx: std::collections::BTreeMap<u32, String> =
        std::collections::BTreeMap::new();
    let mut pb_tex_by_list: std::collections::BTreeMap<usize, String> =
        std::collections::BTreeMap::new();

    let mut pos = 0usize;
    while pos + 5 < pf.len() {
        if pf[pos] == 0x58 && pf[pos + 1] == 0x31 {
            let mut p = pos + 2;
            if let (Ok(pb_idx), Ok(_target)) = (read_uleb128(pf, &mut p), read_uleb128(pf, &mut p))
            {
                if p + 2 < pf.len() && pf[p] == 0x48 && pf[p + 1] == 0x39 {
                    p += 2;
                    if let Ok(uf_idx) = read_uleb128(pf, &mut p) {
                        if let Some(imp_idx) = container.user_fixup_import_index(uf_idx) {
                            if let Some(path) = import_refs.get(imp_idx as usize) {
                                if is_texture_asset_ref(path) {
                                    pb_tex_by_idx.insert(pb_idx, path.clone());
                                    if let Some(&list_idx) = pb_list_indices.get(pb_idx as usize) {
                                        pb_tex_by_list.insert(list_idx, path.clone());
                                    }
                                    pos = p;
                                    continue;
                                }
                            }
                        }
                    }
                }
            }
        }
        pos += 1;
    }

    // 2. Decode `PMaterial[m] -> PParameterBuffer` list index (`0x58 <field> [(0, pb_list); mat_count]`).
    let mut out = Vec::new();
    let mut seg_to_mat = Vec::new();
    if let Some(mat_list) = container.find_list("PMaterial") {
        let mat_count = mat_list.count;
        if mat_count > 0 && !pb_list_indices.is_empty() {
            let pb_set: BTreeSet<usize> = pb_list_indices.iter().copied().collect();
            let mut mat_to_pb: Option<Vec<usize>> = None;
            for start in 0..pf.len().saturating_sub(2) {
                if pf[start] != 0x58 {
                    continue;
                }
                let mut p = start + 1;
                if read_uleb128(pf, &mut p).is_err() {
                    continue;
                }
                let mut targets = Vec::with_capacity(mat_count);
                let mut ok = true;
                for _ in 0..mat_count {
                    let (Ok(obj_idx), Ok(tgt_list)) =
                        (read_uleb128(pf, &mut p), read_uleb128(pf, &mut p))
                    else {
                        ok = false;
                        break;
                    };
                    if obj_idx != 0 || !pb_set.contains(&(tgt_list as usize)) {
                        ok = false;
                        break;
                    }
                    targets.push(tgt_list as usize);
                }
                if ok && targets.len() == mat_count {
                    mat_to_pb = Some(targets);
                    break;
                }
            }

            if let Some(mapping) = mat_to_pb {
                for (m_idx, pb_list_idx) in mapping.into_iter().enumerate() {
                    let tex_ref = pb_tex_by_list
                        .get(&pb_list_idx)
                        .cloned()
                        .or_else(|| pb_tex_by_idx.get(&(m_idx as u32)).cloned());
                    if let Some(t) = tex_ref {
                        out.push(PhyreMaterialBinding {
                            material_index: m_idx as u32,
                            texture_ref: Some(t),
                            shader_ref: None,
                        });
                    }
                }
            }
        }

        // 3. Decode `PMeshSegment[seg_idx] -> PMaterial[mat_idx]` (`0x75` sparse pairs or `0x78` dense list).
        if mat_count > 0 && seg_count > 0 {
            let mut best: Option<(u8, usize, Vec<Option<usize>>)> = None;
            for start in 0..pf.len().saturating_sub(2) {
                let tag = pf[start];
                if tag != 0x75 && tag != 0x78 {
                    continue;
                }
                let mut p = start + 1;
                let Ok(field_tag) = read_uleb128(pf, &mut p) else {
                    continue;
                };
                let Ok(target_list) = read_uleb128(pf, &mut p) else {
                    continue;
                };
                if target_list as usize != mat_list.index {
                    continue;
                }
                let field_score = u8::from(field_tag == 0x79);
                if tag == 0x78 {
                    let mut map = vec![None; seg_count];
                    let mut ok = true;
                    for slot in &mut map {
                        let Ok(mat_idx) = read_uleb128(pf, &mut p) else {
                            ok = false;
                            break;
                        };
                        if mat_idx as usize >= mat_count {
                            ok = false;
                            break;
                        }
                        *slot = Some(mat_idx as usize);
                    }
                    if ok {
                        let key = (field_score, seg_count);
                        if best.as_ref().is_none_or(|(bs, bc, _)| key > (*bs, *bc)) {
                            best = Some((field_score, seg_count, map));
                        }
                    }
                } else {
                    let Ok(pair_count) = read_uleb128(pf, &mut p) else {
                        continue;
                    };
                    let pc = pair_count as usize;
                    if pc == 0 || pc > seg_count {
                        continue;
                    }
                    let mut map = vec![None; seg_count];
                    let mut ok = true;
                    for _ in 0..pc {
                        let (Ok(mat_idx), Ok(seg_idx)) =
                            (read_uleb128(pf, &mut p), read_uleb128(pf, &mut p))
                        else {
                            ok = false;
                            break;
                        };
                        let mi = mat_idx as usize;
                        let si = seg_idx as usize;
                        if mi >= mat_count || si >= seg_count || map[si].is_some() {
                            ok = false;
                            break;
                        }
                        map[si] = Some(mi);
                    }
                    if ok {
                        let key = (field_score, pc);
                        if best.as_ref().is_none_or(|(bs, bc, _)| key > (*bs, *bc)) {
                            best = Some((field_score, pc, map));
                        }
                    }
                }
            }
            if let Some((_, _, map)) = best {
                seg_to_mat = map;
            }
        }
    }

    if out.is_empty() {
        for (pb_idx, tex) in pb_tex_by_idx {
            out.push(PhyreMaterialBinding {
                material_index: pb_idx,
                texture_ref: Some(tex),
                shader_ref: None,
            });
        }
    }

    out.sort_by_key(|m| m.material_index);
    out.dedup_by_key(|m| m.material_index);
    (out, seg_to_mat)
}

fn find_af_field(fields: &[ArrayFixupField], byte_offset: usize) -> Option<&ArrayFixupField> {
    fields.iter().find(|f| f.field_offset() == byte_offset)
}

fn extract_asset_strings(slice: &[u8]) -> Vec<String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < slice.len() {
        if !is_printable_path_byte(slice[i]) {
            i += 1;
            continue;
        }
        let start = i;
        while i < slice.len() && is_printable_path_byte(slice[i]) {
            i += 1;
        }
        if i < slice.len() && slice[i] == 0 && i - start >= 4 {
            let s = String::from_utf8_lossy(&slice[start..i]).into_owned();
            if s.contains('.') || s.contains('/') || s.contains('\\') {
                out.push(s);
            }
        }
        i += 1;
    }
    out
}

#[inline]
fn is_printable_path_byte(b: u8) -> bool {
    (0x20..=0x7e).contains(&b)
}

fn is_texture_asset_ref(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    lower.ends_with(".dds")
        || lower.ends_with(".tga")
        || lower.ends_with(".png")
        || lower.ends_with(".gim")
        || lower.ends_with(".dds.phyre")
        || lower.ends_with(".tga.phyre")
}

fn read_vec3_be(vram: &[u8], blk: &RawDataBlockGcm) -> Vec<[f32; 3]> {
    let count = blk.element_count as usize;
    let stride = blk.stride as usize;
    let base = blk.vram_offset as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        out.push([
            read_f32_be(vram, off),
            read_f32_be(vram, off + 4),
            read_f32_be(vram, off + 8),
        ]);
    }
    out
}

fn read_vec2_be(vram: &[u8], blk: &RawDataBlockGcm) -> Vec<[f32; 2]> {
    let count = blk.element_count as usize;
    let stride = blk.stride as usize;
    let base = blk.vram_offset as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        out.push([read_f32_be(vram, off), read_f32_be(vram, off + 4)]);
    }
    out
}

fn read_vec4_be(vram: &[u8], blk: &RawDataBlockGcm) -> Vec<[f32; 4]> {
    let count = blk.element_count as usize;
    let stride = blk.stride as usize;
    let base = blk.vram_offset as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        out.push([
            read_f32_be(vram, off),
            read_f32_be(vram, off + 4),
            read_f32_be(vram, off + 8),
            read_f32_be(vram, off + 12),
        ]);
    }
    out
}

fn read_u8x4(vram: &[u8], blk: &RawDataBlockGcm) -> Vec<[u8; 4]> {
    let count = blk.element_count as usize;
    let stride = blk.stride as usize;
    let base = blk.vram_offset as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let off = base + i * stride;
        out.push([vram[off], vram[off + 1], vram[off + 2], vram[off + 3]]);
    }
    out
}

fn read_indices_u16_be(vram: &[u8], seg: &RawMeshSegment) -> Vec<u16> {
    let base = seg.index_vram_offset as usize;
    let count = seg.index_count as usize;
    let is_u32 = seg.index_byte_size == seg.index_count.saturating_mul(4);
    let elem = if is_u32 { 4usize } else { 2usize };
    let needed = count.saturating_mul(elem);
    if base.saturating_add(needed) > vram.len() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(count);
    if is_u32 {
        for i in 0..count {
            let idx = read_u32_be(vram, base + i * 4);
            if idx <= u32::from(u16::MAX) {
                out.push(idx as u16);
            } else {
                return Vec::new();
            }
        }
    } else {
        for i in 0..count {
            out.push(read_u16_be(vram, base + i * 2));
        }
    }
    out
}

fn compute_bounds(positions: &[[f32; 3]]) -> ([f32; 3], [f32; 3]) {
    let mut min = [f32::INFINITY; 3];
    let mut max = [f32::NEG_INFINITY; 3];
    for p in positions {
        for c in 0..3 {
            if p[c].is_finite() {
                min[c] = min[c].min(p[c]);
                max[c] = max[c].max(p[c]);
            }
        }
    }
    if !min[0].is_finite() {
        ([0.0; 3], [0.0; 3])
    } else {
        (min, max)
    }
}

struct LookAtBasis {
    right: [f32; 3],
    up: [f32; 3],
    forward: [f32; 3],
}

impl LookAtBasis {
    fn from_eye_target_up(eye: [f32; 3], target: [f32; 3], up_hint: [f32; 3]) -> Self {
        let forward = normalize3([target[0] - eye[0], target[1] - eye[1], target[2] - eye[2]]);
        let world_up = if dot3(forward, normalize3(up_hint)).abs() > 0.99 {
            [0.0, 0.0, 1.0]
        } else {
            normalize3(up_hint)
        };
        let right = normalize3(cross3(forward, world_up));
        let up = cross3(right, forward);
        Self { right, up, forward }
    }
}

/// Transforms a normal vector by the upper-left 3×3 inverse-transpose (cofactor) of a
/// row-major matrix, safely normalizing degenerate, zero, or non-finite inputs to `[0, 0, 1]`.
fn transform_normal_safe(m: &Mat4, n: [f32; 3]) -> [f32; 3] {
    if !n[0].is_finite() || !n[1].is_finite() || !n[2].is_finite() {
        return [0.0, 0.0, 1.0];
    }
    let r0 = [m[0], m[1], m[2]];
    let r1 = [m[4], m[5], m[6]];
    let r2 = [m[8], m[9], m[10]];
    let c0 = cross3(r1, r2);
    let c1 = cross3(r2, r0);
    let c2 = cross3(r0, r1);
    let det = dot3(r0, c0);
    let transformed = if det.is_finite() && det.abs() > 1e-12 {
        let inv_det = 1.0 / det;
        [
            (n[0] * c0[0] + n[1] * c1[0] + n[2] * c2[0]) * inv_det,
            (n[0] * c0[1] + n[1] * c1[1] + n[2] * c2[1]) * inv_det,
            (n[0] * c0[2] + n[1] * c1[2] + n[2] * c2[2]) * inv_det,
        ]
    } else {
        mat4_transform_vector(m, n)
    };
    normalize3(transformed)
}

#[inline]
fn lerp_f32(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline]
fn smoothstep(edge0: f32, edge1: f32, x: f32) -> f32 {
    if (edge1 - edge0).abs() <= 1e-6 {
        return if x >= edge1 { 1.0 } else { 0.0 };
    }
    let t = ((x - edge0) / (edge1 - edge0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[inline]
fn clamp_finite_rgb(v: f32) -> f32 {
    if v.is_finite() {
        v.clamp(0.0, 1.25)
    } else {
        1.0
    }
}

/// Evaluates linear-space vertex shading for PhyreEngine characters (soft anime cel/half-Lambert
/// + view-dependent Fresnel rim highlight) and stage geometry (gentle half-Lambert mood grading).
fn shade_vertex_lighting(
    world_normal: [f32; 3],
    view_dir: [f32; 3],
    light_dir: [f32; 3],
    opts: &PhyreRenderOptions,
) -> [f32; 4] {
    if opts.lighting_preset == PhyreLightingPreset::Flat {
        return [1.0, 1.0, 1.0, 1.0];
    }

    let n = normalize3(world_normal);
    let l = normalize3(light_dir);
    let v = normalize3(view_dir);
    let params = opts.lighting_preset.params();

    let n_dot_l = dot3(n, l).clamp(-1.0, 1.0);
    let half_lambert = (n_dot_l * 0.5 + 0.5).clamp(0.0, 1.0);

    if opts.cel_shading {
        let cel_band = smoothstep(0.32, 0.56, half_lambert);
        let diffuse_t = (0.35 * half_lambert + 0.65 * cel_band).clamp(0.0, 1.0);

        // Use |dot(N, V)| so double-sided hair/ribbon meshes only gain rim at grazing edges.
        let n_dot_v = dot3(n, v).abs().clamp(0.0, 1.0);
        let fresnel = (1.0 - n_dot_v).clamp(0.0, 1.0).powf(2.6);
        let rim_mask = smoothstep(0.32, 0.85, fresnel) * (0.45 + 0.55 * half_lambert);
        let rim = (rim_mask * params.rim_strength).max(0.0);

        let r = lerp_f32(params.shadow_color[0], params.lit_color[0], diffuse_t)
            + params.rim_color[0] * rim;
        let g = lerp_f32(params.shadow_color[1], params.lit_color[1], diffuse_t)
            + params.rim_color[1] * rim;
        let b = lerp_f32(params.shadow_color[2], params.lit_color[2], diffuse_t)
            + params.rim_color[2] * rim;
        [
            clamp_finite_rgb(r),
            clamp_finite_rgb(g),
            clamp_finite_rgb(b),
            1.0,
        ]
    } else {
        let r = lerp_f32(params.stage_shadow[0], params.stage_lit[0], half_lambert);
        let g = lerp_f32(params.stage_shadow[1], params.stage_lit[1], half_lambert);
        let b = lerp_f32(params.stage_shadow[2], params.stage_lit[2], half_lambert);
        [
            clamp_finite_rgb(r),
            clamp_finite_rgb(g),
            clamp_finite_rgb(b),
            1.0,
        ]
    }
}

/// Convenience helper converting `(offset, yaw_rad, scale)` into a row-major `Mat4`.
pub fn phyre_model_matrix(offset: [f32; 3], yaw_rad: f32, scale: f32) -> Mat4 {
    mat4_from_offset_yaw_scale(offset, yaw_rad, scale)
}

/// Builds a synthetic `PHYR` (`GCM\0`) `.dae.phyre` buffer for ROM-free unit tests.
pub fn build_synthetic_phyre_mesh(
    positions: &[[f32; 3]],
    normals: &[[f32; 3]],
    uvs: &[[f32; 2]],
    indices: &[u16],
    asset_refs: &[&str],
) -> Vec<u8> {
    let class_names = ["PAssetReference", "PMeshSegment", "PDataBlockGCM"];
    let mut str_table = Vec::new();
    let mut name_offsets = Vec::new();
    for name in class_names {
        name_offsets.push(str_table.len() as u32);
        str_table.extend_from_slice(name.as_bytes());
        str_table.push(0);
    }

    let mut ns = Vec::new();
    let ns_total_size = 32u32 + (class_names.len() as u32) * 36 + (str_table.len() as u32);
    ns.extend_from_slice(&0x0102_0304u32.to_be_bytes());
    ns.extend_from_slice(&ns_total_size.to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&(class_names.len() as u32).to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&(str_table.len() as u32).to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    ns.extend_from_slice(&0u32.to_be_bytes());
    for &noff in &name_offsets {
        let mut desc = [0u8; 36];
        desc[8..12].copy_from_slice(&noff.to_be_bytes());
        ns.extend_from_slice(&desc);
    }
    ns.extend_from_slice(&str_table);

    let mut vram = Vec::new();
    let pos_off = vram.len() as u32;
    for p in positions {
        for &c in p {
            vram.extend_from_slice(&c.to_be_bytes());
        }
    }
    let pos_size = vram.len() as u32 - pos_off;

    let nrm_off = vram.len() as u32;
    for n in normals {
        for &c in n {
            vram.extend_from_slice(&c.to_be_bytes());
        }
    }
    let nrm_size = vram.len() as u32 - nrm_off;

    let uv_off = vram.len() as u32;
    for uv in uvs {
        for &c in uv {
            vram.extend_from_slice(&c.to_be_bytes());
        }
    }
    let uv_size = vram.len() as u32 - uv_off;

    let idx_off = vram.len() as u32;
    for &i in indices {
        vram.extend_from_slice(&i.to_be_bytes());
    }
    let idx_size = vram.len() as u32 - idx_off;

    let mut asset_data = Vec::new();
    for &s in asset_refs {
        asset_data.extend_from_slice(s.as_bytes());
        asset_data.push(0);
    }

    let mut seg_data = vec![0u8; MESH_SEGMENT_MIN_SIZE];
    seg_data[0x04..0x08].copy_from_slice(&(-1i32).to_be_bytes());
    seg_data[0x20..0x24].copy_from_slice(&(positions.len() as u32 - 1).to_be_bytes());
    seg_data[0x24..0x28].copy_from_slice(&(indices.len() as u32).to_be_bytes());
    seg_data[0x34..0x38].copy_from_slice(&idx_size.to_be_bytes());
    seg_data[0x3c..0x40].copy_from_slice(&idx_off.to_be_bytes());

    let mut blk_specs = vec![(12u32, positions.len() as u32, pos_size, pos_off)];
    if !normals.is_empty() {
        blk_specs.push((12, normals.len() as u32, nrm_size, nrm_off));
    }
    if !uvs.is_empty() {
        blk_specs.push((8, uvs.len() as u32, uv_size, uv_off));
    }
    let mut blk_data = Vec::with_capacity(blk_specs.len() * DATA_BLOCK_GCM_MIN_SIZE);
    for (stride, count, size, off) in &blk_specs {
        let mut blk = [0u8; DATA_BLOCK_GCM_MIN_SIZE];
        blk[0x00..0x04].copy_from_slice(&stride.to_be_bytes());
        blk[0x04..0x08].copy_from_slice(&count.to_be_bytes());
        blk[0x1c..0x20].copy_from_slice(&size.to_be_bytes());
        blk[0x24..0x28].copy_from_slice(&off.to_be_bytes());
        blk[0x28..0x2c].copy_from_slice(&size.to_be_bytes());
        blk_data.extend_from_slice(&blk);
    }

    let push_list_hdr =
        |out: &mut Vec<u8>, class_id: u32, count: u32, size: u32, obj_size: u32, arr_size: u32| {
            let mut h = [0u8; INSTANCE_LIST_HEADER_SIZE];
            h[0x00..0x04].copy_from_slice(&class_id.to_be_bytes());
            h[0x04..0x08].copy_from_slice(&count.to_be_bytes());
            h[0x08..0x0c].copy_from_slice(&size.to_be_bytes());
            h[0x0c..0x10].copy_from_slice(&obj_size.to_be_bytes());
            h[0x10..0x14].copy_from_slice(&arr_size.to_be_bytes());
            out.extend_from_slice(&h);
        };

    let mut hdr = vec![0u8; PHYR_HEADER_MIN_SIZE];
    hdr[0x00..0x04].copy_from_slice(PHYR_MAGIC);
    hdr[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
    hdr[0x08..0x0c].copy_from_slice(&(ns.len() as u32).to_be_bytes());
    hdr[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
    hdr[0x10..0x14].copy_from_slice(&3u32.to_be_bytes());
    hdr[0x48..0x4c].copy_from_slice(&(vram.len() as u32).to_be_bytes());

    let mut out = hdr;
    out.extend_from_slice(&ns);
    push_list_hdr(
        &mut out,
        1,
        asset_refs.len() as u32,
        asset_data.len() as u32,
        0,
        asset_data.len() as u32,
    );
    push_list_hdr(
        &mut out,
        2,
        1,
        seg_data.len() as u32,
        seg_data.len() as u32,
        0,
    );
    push_list_hdr(
        &mut out,
        3,
        blk_specs.len() as u32,
        blk_data.len() as u32,
        blk_data.len() as u32,
        0,
    );
    out.extend_from_slice(&asset_data);
    out.extend_from_slice(&seg_data);
    out.extend_from_slice(&blk_data);
    out.extend_from_slice(&vram);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::phyre_common::mat4_from_trs;
    use std::f32::consts::FRAC_PI_2;

    #[test]
    fn parses_synthetic_phyre_mesh_and_projects_quad() {
        let positions = [
            [-0.5, 0.5, 0.0],
            [0.5, 0.5, 0.0],
            [0.5, 1.5, 0.0],
            [-0.5, 1.5, 0.0],
        ];
        let normals = [[0.0, 0.0, 1.0]; 4];
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let indices = [0u16, 1, 2, 0, 2, 3];
        let assets = ["textures/char_body.dds", "shaders/toon.cgfx"];

        let raw = build_synthetic_phyre_mesh(&positions, &normals, &uvs, &indices, &assets);
        assert!(is_phyre_mesh(&raw));

        let mesh = decode_phyre_mesh(&raw).unwrap();
        assert_eq!(mesh.submeshes.len(), 1);
        assert_eq!(mesh.texture_refs, vec!["textures/char_body.dds"]);
        assert_eq!(mesh.asset_refs.len(), 2);
        assert_eq!(mesh.bounds_min, [-0.5, 0.5, 0.0]);
        assert_eq!(mesh.bounds_max, [0.5, 1.5, 0.0]);

        let sub = &mesh.submeshes[0];
        assert_eq!(sub.vertex_count, 4);
        assert_eq!(sub.index_count, 6);
        assert_eq!(sub.positions.len(), 4);
        assert_eq!(sub.normals.len(), 4);
        assert_eq!(sub.uvs.len(), 4);
        assert_eq!(sub.indices, vec![0, 1, 2, 0, 2, 3]);

        let cam = PhyreCameraParams::default();
        let (verts, proj_idx) = sub.project_to_mesh_draw_call(&cam, [0.0; 3], 0.0, 1.0, true);
        assert_eq!(verts.len(), 4);
        assert_eq!(proj_idx.len(), 6);
        assert!((verts[0].uv[1] - 1.0).abs() < 1e-5);
        assert!((verts[2].uv[1] - 0.0).abs() < 1e-5);
        assert!(verts[0].color[0] >= 0.68 && verts[0].color[0] <= 1.0);
        assert!((verts[0].position[0] + verts[1].position[0] - VIRTUAL_WIDTH).abs() < 0.01);
        assert!(verts[2].position[1] < verts[0].position[1]);

        let cmds = sub.project_to_mesh_commands("char_body", &cam, [0.0; 3], 0.0, 1.0, true);
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].depth_test);
        assert!(cmds[0].depth_write);
        assert_eq!(cmds[0].indices.len(), 6);
    }

    #[test]
    fn painter_sorts_triangles_back_to_front() {
        let positions = [
            [-0.2, 0.8, 1.0],
            [0.2, 0.8, 1.0],
            [0.0, 1.2, 1.0],
            [-0.2, 0.8, -1.0],
            [0.2, 0.8, -1.0],
            [0.0, 1.2, -1.0],
        ];
        let indices = [0u16, 1, 2, 3, 4, 5];
        let raw = build_synthetic_phyre_mesh(&positions, &[], &[], &indices, &[]);
        let mesh = decode_phyre_mesh(&raw).unwrap();
        let cam = PhyreCameraParams::default();
        let (_, proj_idx) =
            mesh.submeshes[0].project_to_mesh_draw_call(&cam, [0.0; 3], 0.0, 1.0, true);
        assert_eq!(proj_idx, vec![3, 4, 5, 0, 1, 2]);
    }

    #[test]
    fn row_vector_fk_ibm_identity_and_skin_bone_remap() {
        // 3-bone chain: 0=root (y=0), 1=neck (y=+1.0), 2=head (y=+0.25)
        let def_root = mat4_from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        let def_neck = mat4_from_trs([0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        let def_head = mat4_from_trs([0.0, 0.25, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);
        let ibm_head = mat4_from_trs([0.0, -1.25, 0.0], [0.0, 0.0, 0.0, 1.0], [1.0, 1.0, 1.0]);

        let skel = PhyreSkeleton {
            inverse_bind_matrices: vec![ibm_head],
            default_pose: vec![def_root, def_neck, def_head],
            current_pose: vec![mat4_identity(); 3],
            matrix_names: vec![String::new(), "neck".into(), "head".into()],
            matrix_parents: vec![-1, 0, 1],
        };

        // Case-insensitive lookup (`HEAD` == `head`).
        assert_eq!(skel.find_bone_index("HEAD"), Some(2));

        // Bind-pose FK world[head] * ibm[0] == I (exact row-vector skinning identity).
        let bind_world = skel.compute_world_matrices(None, None);
        let head_w = skel.find_bone_world_matrix(&bind_world, "head").unwrap();
        assert!((head_w[13] - 1.25).abs() < 1e-6);
        let skin_bind = mat4_mul(&ibm_head, &head_w);
        let id = mat4_identity();
        for i in 0..16 {
            assert!((skin_bind[i] - id[i]).abs() < 1e-6);
        }

        // Submesh mapped via PSkinBoneRemap(hier=2, skel=0) skinned with head rotated +90° Y!
        let sub = PhyreSubmesh {
            vertex_count: 1,
            index_count: 0,
            positions: vec![[1.0, 1.25, 0.0]], // 1m right of head joint
            normals: vec![[1.0, 0.0, 0.0]],
            uvs: vec![[0.0, 0.0]],
            indices: Vec::new(),
            bounds_min: [1.0, 1.25, 0.0],
            bounds_max: [1.0, 1.25, 0.0],
            material_index: 0,
            matrix_index: -1,
            skin_bones: vec![PhyreSkinBoneRemap {
                hierarchy_matrix_index: 2,
                skeleton_matrix_index: 0,
            }],
            skin_weights: vec![[1.0, 0.0, 0.0, 0.0]],
            skin_indices: vec![[0, 0, 0, 0]],
            resolved_texture_ref: None,
        };

        // Bind pose leaves vertex at [1.0, 1.25, 0.0].
        let (bp, bn) = sub.skin_vertices(&skel, &bind_world);
        assert!((bp[0][0] - 1.0).abs() < 1e-5 && (bp[0][1] - 1.25).abs() < 1e-5);
        assert!((bn[0][0] - 1.0).abs() < 1e-5);

        // Rotate head +90° around Y: (1, 0, 0) -> (0, 0, -1).
        let mut animated = skel.default_trs();
        animated[2].rotation = [0.0, (FRAC_PI_2 * 0.5).sin(), 0.0, (FRAC_PI_2 * 0.5).cos()];
        let anim_world = skel.compute_world_matrices(Some(&animated), None);
        let (ap, an) = sub.skin_vertices(&skel, &anim_world);
        assert!(
            ap[0][0].abs() < 1e-5
                && (ap[0][1] - 1.25).abs() < 1e-5
                && (ap[0][2] + 1.0).abs() < 1e-5
        );
        assert!(an[0][0].abs() < 1e-5 && (an[0][2] + 1.0).abs() < 1e-5);

        // Multi-part attachment: hair rooted at `body::world[head]` inherits position + rotation!
        let hair_skel = PhyreSkeleton {
            inverse_bind_matrices: vec![mat4_identity()],
            default_pose: vec![mat4_from_trs(
                [0.0, 0.2, 0.0],
                [0.0, 0.0, 0.0, 1.0],
                [1.0, 1.0, 1.0],
            )],
            current_pose: vec![mat4_identity()],
            matrix_names: vec!["head_top".into()],
            matrix_parents: vec![-1],
        };
        let attached_world = hair_skel.compute_world_matrices(None, Some(&anim_world[2]));
        let top = mat4_transform_point(&attached_world[0], [0.0, 0.0, 0.0]);
        assert!((top[1] - 1.45).abs() < 1e-5);
    }

    #[test]
    fn repeat_uv_sampling_and_telephoto_camera_framing_and_scene_compositing() {
        // 2x2 RGBA checker: (0,0)=Red, (1,0)=Green, (0,1)=Blue, (1,1)=White
        let rgba = [
            255, 0, 0, 255, 0, 255, 0, 255, //
            0, 0, 255, 255, 255, 255, 255, 255,
        ];
        assert_eq!(
            sample_rgba_repeat(&rgba, 2, 2, 2.75, -0.25),
            [255, 255, 255, 255]
        );
        assert_eq!(sample_rgba_repeat(&rgba, 2, 2, 1.1, 2.1), [255, 0, 0, 255]);

        // Telephoto VN portrait lens: eye=(0, 1.23, 8.0), target=(0, 1.23, 0.0), fov=6.5°
        let cam = PhyreCamera {
            eye: [0.0, 1.23, 8.0],
            target: [0.0, 1.23, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_y_deg: 6.5,
            aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
            near: 0.05,
            far: 500.0,
        };
        let half_h = 8.0 * (3.25f32.to_radians()).tan();
        let (top_pt, _, _) = cam.project_world_point([0.0, 1.23 + half_h, 0.0]);
        let (bot_pt, _, _) = cam.project_world_point([0.0, 1.23 - half_h, 0.0]);
        assert!(top_pt[1].abs() < 0.05);
        assert!((bot_pt[1] - VIRTUAL_HEIGHT).abs() < 0.05);

        // Multi-mesh scene compositing emits opaque parts before transparent overlays.
        let make_mesh = |z: f32, tex: &str| {
            let raw = build_synthetic_phyre_mesh(
                &[[-0.2, 1.0, z], [0.2, 1.0, z], [0.0, 1.4, z]],
                &[[0.0, 0.0, 1.0]; 3],
                &[[0.0, 0.0], [2.5, 0.0], [1.2, 1.5]],
                &[0, 1, 2],
                &[tex],
            );
            decode_phyre_mesh(&raw).unwrap()
        };
        let stage_opaque = make_mesh(-2.0, "stage.dds");
        let char_opaque = make_mesh(0.0, "char.dds");
        let stage_glass = make_mesh(0.5, "glass.dds");

        let resolve_stage = |_: &PhyreSubmesh| Some("stage".to_string());
        let resolve_char = |_: &PhyreSubmesh| Some("char".to_string());
        let resolve_glass = |_: &PhyreSubmesh| Some("glass".to_string());

        let parts = [
            PhyreScenePart {
                mesh: &stage_glass,
                world_mats: None,
                options: PhyreRenderOptions::stage_transparent(),
                resolve_texture: &resolve_glass,
            },
            PhyreScenePart {
                mesh: &stage_opaque,
                world_mats: None,
                options: PhyreRenderOptions::stage_opaque(),
                resolve_texture: &resolve_stage,
            },
            PhyreScenePart {
                mesh: &char_opaque,
                world_mats: None,
                options: PhyreRenderOptions::character(),
                resolve_texture: &resolve_char,
            },
        ];

        let cmds = compose_phyre_scene_commands(&parts, &cam);
        assert_eq!(cmds.len(), 3);
        match (&cmds[0], &cmds[1], &cmds[2]) {
            (DrawCommand::Mesh3d(m0), DrawCommand::Mesh3d(m1), DrawCommand::Mesh3d(m2)) => {
                assert_eq!(m0.alpha_mode, AlphaMode::Opaque);
                assert_eq!(m1.alpha_mode, AlphaMode::Opaque);
                assert_eq!(m2.alpha_mode, AlphaMode::AlphaBlend);
                assert!(!m2.depth_write);
                assert!(m1.wrap_repeat);
                assert!((m1.uvs[2][1] - (-0.5)).abs() < 1e-5);
            }
            _ => panic!("expected three DrawCommand::Mesh3d entries"),
        }
    }

    #[test]
    fn lighting_preset_cycles_all_variants_and_labels() {
        let all = PhyreLightingPreset::all();
        assert_eq!(
            all,
            &[
                PhyreLightingPreset::Studio,
                PhyreLightingPreset::WarmSunset,
                PhyreLightingPreset::CoolNight,
                PhyreLightingPreset::Flat,
            ]
        );
        assert_eq!(PhyreLightingPreset::default(), PhyreLightingPreset::Studio);

        let mut p = PhyreLightingPreset::Studio;
        for expected in [
            PhyreLightingPreset::WarmSunset,
            PhyreLightingPreset::CoolNight,
            PhyreLightingPreset::Flat,
            PhyreLightingPreset::Studio,
        ] {
            assert!(!p.label().is_empty());
            p = p.next();
            assert_eq!(p, expected);
        }

        for expected in [
            PhyreLightingPreset::Flat,
            PhyreLightingPreset::CoolNight,
            PhyreLightingPreset::WarmSunset,
            PhyreLightingPreset::Studio,
        ] {
            p = p.prev();
            assert_eq!(p, expected);
        }

        assert!(PhyreRenderOptions::character().cel_shading);
        assert!(!PhyreRenderOptions::stage_opaque().cel_shading);
        assert!(!PhyreRenderOptions::stage_transparent().cel_shading);
        assert_eq!(
            PhyreRenderOptions::default().lighting_preset,
            PhyreLightingPreset::Studio
        );
    }

    #[test]
    fn normal_propagation_handles_static_skinned_nonuniform_and_degenerate_normals() {
        let positions = vec![
            [-0.2, 0.0, 0.0],
            [0.2, 0.0, 0.0],
            [0.0, 0.4, 0.0],
            [0.0, 0.2, 0.0],
        ];
        let normals = vec![
            [0.0, 0.0, 0.0],           // zero normal
            [f32::NAN, 1.0, 0.0],      // NaN normal
            [f32::INFINITY, 0.0, 0.0], // Inf normal
            [1.0, 1.0, 0.0],           // unnormalized diagonal normal
        ];
        let sub_static = PhyreSubmesh {
            vertex_count: 4,
            index_count: 6,
            positions: positions.clone(),
            normals: normals.clone(),
            uvs: vec![[0.0, 0.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            bounds_min: [-0.2, 0.0, 0.0],
            bounds_max: [0.2, 0.4, 0.0],
            material_index: 0,
            matrix_index: -1,
            skin_bones: Vec::new(),
            skin_weights: Vec::new(),
            skin_indices: Vec::new(),
            resolved_texture_ref: None,
        };
        let empty_skel = PhyreSkeleton {
            inverse_bind_matrices: Vec::new(),
            default_pose: Vec::new(),
            current_pose: Vec::new(),
            matrix_names: Vec::new(),
            matrix_parents: Vec::new(),
        };

        let (_, static_nrms) = sub_static.skin_vertices(&empty_skel, &[]);
        for (i, n) in static_nrms.iter().enumerate() {
            assert!(
                n[0].is_finite() && n[1].is_finite() && n[2].is_finite(),
                "static normal {i} non-finite: {n:?}"
            );
            let len = dot3(*n, *n).sqrt();
            assert!(
                (len - 1.0).abs() < 1e-4,
                "static normal {i} not unit: {n:?}"
            );
        }
        assert_eq!(static_nrms[0], [0.0, 0.0, 1.0]);
        assert_eq!(static_nrms[1], [0.0, 0.0, 1.0]);
        assert_eq!(static_nrms[2], [0.0, 0.0, 1.0]);
        let inv_sqrt2 = std::f32::consts::FRAC_1_SQRT_2;
        assert!((static_nrms[3][0] - inv_sqrt2).abs() < 1e-4);
        assert!((static_nrms[3][1] - inv_sqrt2).abs() < 1e-4);

        // Rigid bone-attached submesh with non-uniform scale (2, 1, 1) uses inverse-transpose.
        let mut sub_rigid = sub_static.clone();
        sub_rigid.matrix_index = 0;
        let non_uniform = mat4_from_trs([0.0, 0.0, 0.0], [0.0, 0.0, 0.0, 1.0], [2.0, 1.0, 1.0]);
        let (_, rigid_nrms) = sub_rigid.skin_vertices(&empty_skel, &[non_uniform]);
        // (1, 1, 0) * diag(1/2, 1, 1) = (0.5, 1.0, 0.0) normalized -> x < y
        assert!(rigid_nrms[3][0] < rigid_nrms[3][1]);
        assert!((dot3(rigid_nrms[3], rigid_nrms[3]).sqrt() - 1.0).abs() < 1e-4);
        for n in &rigid_nrms[0..3] {
            assert_eq!(*n, [0.0, 0.0, 1.0]);
        }

        // Skinned submesh with degenerate normal & NaN weight produces finite normals and colors.
        let skel = PhyreSkeleton {
            inverse_bind_matrices: vec![mat4_identity()],
            default_pose: vec![mat4_identity()],
            current_pose: vec![mat4_identity()],
            matrix_names: vec!["root".into()],
            matrix_parents: vec![-1],
        };
        let sub_skinned = PhyreSubmesh {
            vertex_count: 4,
            index_count: 6,
            positions,
            normals,
            uvs: vec![[0.0, 0.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            bounds_min: [-0.2, 0.0, 0.0],
            bounds_max: [0.2, 0.4, 0.0],
            material_index: 0,
            matrix_index: -1,
            skin_bones: vec![PhyreSkinBoneRemap {
                hierarchy_matrix_index: 0,
                skeleton_matrix_index: 0,
            }],
            skin_weights: vec![
                [1.0, 0.0, 0.0, 0.0],
                [f32::NAN, 0.0, 0.0, 0.0],
                [0.0, 0.0, 0.0, 0.0],
                [1.0, 0.0, 0.0, 0.0],
            ],
            skin_indices: vec![[0, 0, 0, 0]; 4],
            resolved_texture_ref: None,
        };
        let rot90 = mat4_from_trs(
            [0.0, 0.0, 0.0],
            [
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
                0.0,
                std::f32::consts::FRAC_1_SQRT_2,
            ],
            [1.0, 1.0, 1.0],
        );
        let (sp, sn) = sub_skinned.skin_vertices(&skel, &[rot90]);
        let cam = PhyreCamera {
            eye: [0.0, 0.2, 3.0],
            target: [0.0, 0.2, 0.0],
            ..PhyreCamera::default()
        };
        let opts = PhyreRenderOptions::character();
        let cmds = sub_skinned.project_skinned_to_mesh3d("test", &sp, &sn, &cam, &opts);
        assert_eq!(cmds.len(), 1);
        for c in cmds[0].vertex_colors.as_ref().unwrap() {
            for &ch in c {
                assert!(
                    ch.is_finite() && (0.0..=1.25).contains(&ch),
                    "bad color {c:?}"
                );
            }
        }
        assert!(
            sn[3][2] < -0.5,
            "expected +X component rotated toward -Z, got {:?}",
            sn[3]
        );
    }

    #[test]
    fn character_half_lambert_rim_and_stage_shading_and_all_presets() {
        let cam = PhyreCamera {
            eye: [0.0, 0.0, 4.0],
            target: [0.0, 0.0, 0.0],
            up: [0.0, 1.0, 0.0],
            fov_y_deg: 35.0,
            aspect: VIRTUAL_WIDTH / VIRTUAL_HEIGHT,
            near: 0.1,
            far: 100.0,
        };
        let luma = |c: [f32; 4]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];

        // 4 vertices placed near the origin so V ≈ [0, 0, 1].
        let base_opts = PhyreRenderOptions::character();
        let l = base_opts.light_dir;
        let positions = vec![[0.0, 0.0, 0.0]; 4];
        let normals = vec![
            l,                     // 0: front-lit (N == L)
            [-l[0], -l[1], -l[2]], // 1: back-lit (N == -L)
            [1.0, 0.0, 0.0],       // 2: grazing silhouette (dot(N, V) ≈ 0)
            [0.0, 0.0, -1.0],      // 3: straight away from camera (dot(N, V) ≈ -1)
        ];
        let sub = PhyreSubmesh {
            vertex_count: 4,
            index_count: 6,
            positions: positions.clone(),
            normals: normals.clone(),
            uvs: vec![[0.0, 0.0]; 4],
            indices: vec![0, 1, 2, 0, 2, 3],
            bounds_min: [-0.1, -0.1, -0.1],
            bounds_max: [0.1, 0.1, 0.1],
            material_index: 0,
            matrix_index: -1,
            skin_bones: Vec::new(),
            skin_weights: Vec::new(),
            skin_indices: Vec::new(),
            resolved_texture_ref: None,
        };

        let char_studio =
            sub.project_skinned_to_mesh3d("c", &positions, &normals, &cam, &base_opts);
        let stage_studio = sub.project_skinned_to_mesh3d(
            "s",
            &positions,
            &normals,
            &cam,
            &PhyreRenderOptions::stage_opaque(),
        );
        let flat_opts =
            PhyreRenderOptions::character().with_lighting_preset(PhyreLightingPreset::Flat);
        let flat_cmds = sub.project_skinned_to_mesh3d("f", &positions, &normals, &cam, &flat_opts);

        let cc = char_studio[0].vertex_colors.as_ref().unwrap();
        let sc = stage_studio[0].vertex_colors.as_ref().unwrap();
        let fc = flat_cmds[0].vertex_colors.as_ref().unwrap();

        // Character lit face > back-facing shadow floor, and shadow stays luminous (> 0.60 linear).
        assert!(luma(cc[0]) > luma(cc[1]) + 0.20, "cc={cc:?}");
        assert!(luma(cc[1]) > 0.60, "shadow too dark: {:?}", cc[1]);

        // Grazing silhouette normal exhibits measurable rim boost over stage_opaque and Flat.
        assert!(
            luma(cc[2]) > luma(sc[2]) + 0.10,
            "expected rim boost: char={:?} stage={:?}",
            cc[2],
            sc[2]
        );
        assert!(
            luma(cc[2]) > luma(fc[2]) + 0.05,
            "expected grazing rim > flat 1.0: char={:?} flat={:?}",
            cc[2],
            fc[2]
        );
        // Straight back-facing normal must NOT get a bogus rim boost above lit face.
        assert!(luma(cc[3]) < luma(cc[0]), "back normal rim leak: cc={cc:?}");

        // Stage keeps vibrant natural lighting without excessive contrast or rim bloom.
        assert!(luma(sc[0]) > luma(sc[2]) && luma(sc[2]) > luma(sc[1]));
        assert!(luma(sc[1]) >= 0.78, "stage shadow too dark: {:?}", sc[1]);
        assert!(
            luma(sc[2]) <= luma(sc[0]) + 1e-4,
            "stage should not rim-bloom: sc={sc:?}"
        );

        // Flat preset yields exact [1.0, 1.0, 1.0, 1.0] for both character and stage.
        for c in fc {
            assert_eq!(*c, [1.0, 1.0, 1.0, 1.0]);
        }
        let stage_flat = sub.project_skinned_to_mesh3d(
            "sf",
            &positions,
            &normals,
            &cam,
            &PhyreRenderOptions::stage_opaque().with_lighting_preset(PhyreLightingPreset::Flat),
        );
        for c in stage_flat[0].vertex_colors.as_ref().unwrap() {
            assert_eq!(*c, [1.0, 1.0, 1.0, 1.0]);
        }

        // All 4 presets produce distinct, finite, in-range RGBA vertex colors.
        let mut lit_samples = Vec::new();
        for &preset in PhyreLightingPreset::all() {
            let opts = PhyreRenderOptions::character().with_lighting_preset(preset);
            let cmds = sub.project_skinned_to_mesh3d("p", &positions, &normals, &cam, &opts);
            let cols = cmds[0].vertex_colors.as_ref().unwrap();
            for c in cols {
                for &ch in &c[..3] {
                    assert!(
                        ch.is_finite() && (0.0..=1.25).contains(&ch),
                        "{preset:?} RGB out of range: {c:?}"
                    );
                }
                assert_eq!(c[3], 1.0);
            }
            lit_samples.push((preset, cols[0], cols[1], cols[2]));
        }

        // Check pairwise distinctness across all 4 presets.
        for i in 0..lit_samples.len() {
            for j in (i + 1)..lit_samples.len() {
                let (_, a0, _, _) = lit_samples[i];
                let (_, b0, _, _) = lit_samples[j];
                let diff = (a0[0] - b0[0]).abs() + (a0[1] - b0[1]).abs() + (a0[2] - b0[2]).abs();
                assert!(
                    diff > 0.02,
                    "presets {:?} and {:?} too similar: {a0:?} vs {b0:?}",
                    lit_samples[i].0,
                    lit_samples[j].0
                );
            }
        }

        // WarmSunset is warmer than CoolNight; CoolNight is cooler than Studio.
        let warm_lit = lit_samples[1].1;
        let cool_lit = lit_samples[2].1;
        assert!(
            warm_lit[0] > warm_lit[2],
            "warm should lean amber: {warm_lit:?}"
        );
        assert!(
            cool_lit[2] > cool_lit[0],
            "cool should lean blue: {cool_lit:?}"
        );
    }
}
