//! Forward kinematics world matrix evaluation, linear blend skinning, and safe normal transforms.

use crate::phyre_common::{
    cross3, dot3, mat4_from_offset_yaw_scale, mat4_identity, mat4_mul, mat4_transform_point,
    mat4_transform_vector, normalize3, Mat4, PhyreTransform,
};

use super::{PhyreMesh, PhyreSkeleton, PhyreSubmesh};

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
}

/// Transforms a normal vector by the upper-left 3×3 inverse-transpose (cofactor) of a
/// row-major matrix, safely normalizing degenerate, zero, or non-finite inputs to `[0, 0, 1]`.
pub(super) fn transform_normal_safe(m: &Mat4, n: [f32; 3]) -> [f32; 3] {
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

/// Convenience helper converting `(offset, yaw_rad, scale)` into a row-major `Mat4`.
pub fn phyre_model_matrix(offset: [f32; 3], yaw_rad: f32, scale: f32) -> Mat4 {
    mat4_from_offset_yaw_scale(offset, yaw_rad, scale)
}
