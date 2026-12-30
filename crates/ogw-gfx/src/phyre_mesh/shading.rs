//! Lighting presets, anime half-Lambert + Fresnel rim shading, camera projection, and scene compositing.

use std::borrow::Cow;

use crate::compositor::{
    AlphaMode, DrawCommand, Mesh3dCommand, MeshCommand, MeshTransform, TextureRef, VIRTUAL_HEIGHT,
    VIRTUAL_WIDTH,
};
use crate::phyre_common::{cross3, dot3, mat4_transform_point, normalize3, Mat4};

use super::skinning::transform_normal_safe;
use super::{
    PhyreCamera, PhyreCameraParams, PhyreMesh, PhyreProjectedVertex, PhyreRenderOptions,
    PhyreScenePart, PhyreSubmesh,
};

type Vec3Slice<'a> = Cow<'a, [[f32; 3]]>;

#[inline]
fn resolve_submesh_geometry<'a>(
    mesh: &'a PhyreMesh,
    sub: &'a PhyreSubmesh,
    world_mats: Option<&[Mat4]>,
) -> (Vec3Slice<'a>, Vec3Slice<'a>) {
    match (mesh.skeleton.as_ref(), world_mats) {
        (Some(skel), Some(wm)) => {
            let (p, n) = sub.skin_vertices(skel, wm);
            (Cow::Owned(p), Cow::Owned(n))
        }
        _ => (
            Cow::Borrowed(sub.positions.as_slice()),
            Cow::Borrowed(sub.normals.as_slice()),
        ),
    }
}

impl PhyreMesh {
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
            let (positions, normals) = resolve_submesh_geometry(self, sub, world_mats);
            let mcs = sub.project_skinned_to_mesh3d(tex_key, &positions, &normals, camera, opts);
            for mc in mcs {
                out.push(DrawCommand::Mesh3d(mc));
            }
        }
        out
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

    pub(super) fn key_light_dir(self) -> [f32; 3] {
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
            let (positions, normals) = resolve_submesh_geometry(part.mesh, sub, part.world_mats);
            let alpha_mode = part
                .resolve_alpha_mode
                .map_or(part.options.alpha_mode, |f| f(sub));
            let mut sub_opts = part.options;
            sub_opts.alpha_mode = alpha_mode;
            if matches!(alpha_mode, AlphaMode::AlphaBlend) {
                sub_opts.depth_write = false;
                sub_opts.painter_sort = true;
            }
            let mcs =
                sub.project_skinned_to_mesh3d(tex_key, &positions, &normals, camera, &sub_opts);
            match alpha_mode {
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
                    let wc = mat4_transform_point(&sub_opts.model_matrix, center);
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

impl PhyreSubmesh {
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
