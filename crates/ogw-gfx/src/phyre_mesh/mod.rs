//! Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) 3D mesh, skeleton, skinning, material,
//! and multi-part scene projection module.

mod decode;
mod shading;
mod skinning;
mod synthetic;
#[cfg(test)]
mod tests;

pub use decode::{decode_phyre_mesh, is_phyre_mesh};
pub use shading::{compose_phyre_scene_commands, sample_rgba_repeat, PhyreLightingPreset};
pub use skinning::phyre_model_matrix;
pub use synthetic::build_synthetic_phyre_mesh;

use crate::compositor::{AlphaMode, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::phyre_common::{mat4_identity, Mat4};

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
            painter_sort: false,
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
    /// Optional per-submesh alpha-mode override for multi-material meshes (e.g. stages mixing
    /// opaque ground, alpha-tested foliage cutouts, and alpha-blended clouds).
    /// When `None`, every submesh uses `options.alpha_mode`.
    pub resolve_alpha_mode: Option<&'a dyn Fn(&PhyreSubmesh) -> AlphaMode>,
}

/// Projected 2D virtual-space vertex with depth, UV, and soft half-Lambert lighting tint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreProjectedVertex {
    pub position: [f32; 2],
    pub depth: f32,
    pub uv: [f32; 2],
    pub color: [f32; 4],
}
