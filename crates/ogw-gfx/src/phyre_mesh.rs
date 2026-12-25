use std::collections::BTreeSet;

use ogw_vfs::maybe_gunzip;

use crate::compositor::{MeshCommand, VIRTUAL_HEIGHT, VIRTUAL_WIDTH};
use crate::gim::{GfxError, Result};
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

const INSTANCE_LIST_HEADER_SIZE: usize = 36;
const MESH_SEGMENT_MIN_SIZE: usize = 104;
const DATA_BLOCK_GCM_MIN_SIZE: usize = 80;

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

/// Projected 2D virtual-space vertex with depth, UV, and soft half-Lambert lighting tint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PhyreProjectedVertex {
    pub position: [f32; 2],
    pub depth: f32,
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

impl PhyreSubmesh {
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
        let view = LookAtBasis::from_camera(camera);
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

        // Collect visible triangles and sort back-to-front (painter's algorithm).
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

        // Fast path: fits directly in a single u16-indexed MeshCommand.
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

        // Fallback chunking for high-poly submeshes (> 65535 vertices).
        let max_tris = (usize::from(u16::MAX)) / 3;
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
struct InstanceList {
    class_id: u32,
    count: u32,
    size: usize,
    objects_size: usize,
    data_offset: usize,
}

#[derive(Debug, Clone)]
struct RawMeshSegment {
    vertex_count: u32,
    index_count: u32,
    index_byte_size: u32,
    index_vram_offset: u32,
}

#[derive(Debug, Clone)]
struct RawDataBlockGcm {
    stride: u32,
    element_count: u32,
    #[allow(dead_code)]
    data_size: u32,
    vram_offset: u32,
}

/// Parses a Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) 3D mesh file (raw or gzipped).
pub fn decode_phyre_mesh(data: &[u8]) -> Result<PhyreMesh> {
    let dec = maybe_gunzip(data)?;
    if dec.len() < PHYR_HEADER_MIN_SIZE || &dec[0..4] != PHYR_MAGIC {
        return Err(GfxError::InvalidGim("missing PHYR magic header".into()));
    }
    let header_size = read_u32_be(&dec, 0x04) as usize;
    if header_size < PHYR_HEADER_MIN_SIZE || header_size > dec.len() {
        return Err(GfxError::InvalidGim(format!(
            "invalid PHYR header_size 0x{header_size:x}"
        )));
    }
    let namespace_size = read_u32_be(&dec, 0x08) as usize;
    if &dec[0x0c..0x10] != PHYR_PLATFORM_GCM {
        return Err(GfxError::InvalidGim(format!(
            "unsupported PHYR platform {:?} (expected GCM\\0)",
            &dec[0x0c..0x10]
        )));
    }
    let instance_list_count = read_u32_be(&dec, 0x10) as usize;
    let vram_buffer_size = read_u32_be(&dec, 0x48) as usize;

    let ns_end = header_size
        .checked_add(namespace_size)
        .ok_or_else(|| GfxError::InvalidGim("PHYR namespace overflow".into()))?;
    if ns_end > dec.len() {
        return Err(GfxError::InvalidGim("PHYR namespace truncated".into()));
    }
    if vram_buffer_size > dec.len() - ns_end {
        return Err(GfxError::InvalidGim(format!(
            "PHYR vram_buffer_size {vram_buffer_size} out of range"
        )));
    }
    let vram_start = dec.len() - vram_buffer_size;
    let vram = &dec[vram_start..];

    let class_names = parse_packed_namespace_classes(&dec[header_size..ns_end])?;

    let table_bytes = instance_list_count
        .checked_mul(INSTANCE_LIST_HEADER_SIZE)
        .ok_or_else(|| GfxError::InvalidGim("PHYR instance list table overflow".into()))?;
    let inst_table_end = ns_end
        .checked_add(table_bytes)
        .ok_or_else(|| GfxError::InvalidGim("PHYR instance list table overflow".into()))?;
    if inst_table_end > vram_start {
        return Err(GfxError::InvalidGim(
            "PHYR instance list headers truncated".into(),
        ));
    }

    let mut lists = Vec::with_capacity(instance_list_count);
    let mut cursor = inst_table_end;
    for i in 0..instance_list_count {
        let base = ns_end + i * INSTANCE_LIST_HEADER_SIZE;
        let class_id = read_u32_be(&dec, base);
        let count = read_u32_be(&dec, base + 0x04);
        let size = read_u32_be(&dec, base + 0x08) as usize;
        let objects_size = read_u32_be(&dec, base + 0x0c) as usize;
        let data_offset = cursor;
        cursor = cursor.saturating_add(size);
        if cursor > vram_start {
            // Allow graceful clamp only if malformed tail; otherwise stop parsing lists.
            break;
        }
        lists.push(InstanceList {
            class_id,
            count,
            size,
            objects_size,
            data_offset,
        });
    }

    let mut asset_refs_set = BTreeSet::new();
    let mut texture_refs_set = BTreeSet::new();
    let mut segments = Vec::new();
    let mut data_blocks = Vec::new();

    for list in &lists {
        let class_name = list
            .class_id
            .checked_sub(1)
            .and_then(|idx| class_names.get(idx as usize))
            .map(String::as_str)
            .unwrap_or("");
        let slice_end = (list.data_offset + list.size).min(vram_start);
        let slice = &dec[list.data_offset..slice_end];

        match class_name {
            "PAssetReference" | "PAssetReferenceImport" => {
                for s in extract_asset_strings(slice) {
                    if is_texture_asset_ref(&s) {
                        texture_refs_set.insert(s.clone());
                    }
                    asset_refs_set.insert(s);
                }
            }
            "PMeshSegment" => {
                let count = list.count as usize;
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
                    if off + 0x40 > slice.len() {
                        break;
                    }
                    let raw_vc = read_u32_be(slice, off + 0x20);
                    let index_count = read_u32_be(slice, off + 0x24);
                    let index_byte_size = read_u32_be(slice, off + 0x34);
                    let index_vram_offset = read_u32_be(slice, off + 0x3c);
                    let vertex_count = raw_vc.saturating_add(1);
                    if index_count > 0 {
                        segments.push(RawMeshSegment {
                            vertex_count,
                            index_count,
                            index_byte_size,
                            index_vram_offset,
                        });
                    }
                }
            }
            "PDataBlockGCM" => {
                let count = list.count as usize;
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
                    if off + 0x2c > slice.len() {
                        break;
                    }
                    let stride = read_u32_be(slice, off);
                    let element_count = read_u32_be(slice, off + 0x04);
                    let data_size = read_u32_be(slice, off + 0x1c);
                    let vram_offset = read_u32_be(slice, off + 0x24);
                    if stride > 0 && element_count > 0 {
                        data_blocks.push(RawDataBlockGcm {
                            stride,
                            element_count,
                            data_size,
                            vram_offset,
                        });
                    }
                }
            }
            _ => {}
        }
    }

    let mut used = vec![false; data_blocks.len()];
    let mut blk_cursor = 0usize;
    let mut submeshes = Vec::new();
    let mut global_min = [f32::INFINITY; 3];
    let mut global_max = [f32::NEG_INFINITY; 3];

    let is_valid_block = |blk: &RawDataBlockGcm| -> bool {
        let needed = (blk.element_count as usize).saturating_mul(blk.stride as usize);
        (blk.vram_offset as usize).saturating_add(needed) <= vram.len()
    };

    for seg in &segments {
        // Prefer sequential matching starting at blk_cursor so consecutive segments
        // sharing the same vertex_count (e.g. stage meshes) stay aligned with their
        // own [POS(12), NRM(12), UV(8), TAN(12), BINORM(12), ...] block group.
        let start = (blk_cursor..data_blocks.len())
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

        let Some(pi) = start else {
            continue;
        };
        used[pi] = true;
        let mut scan = pi + 1;

        let mut nrm_idx = None;
        let mut uv_idx = None;
        while scan < data_blocks.len()
            && !used[scan]
            && data_blocks[scan].element_count == seg.vertex_count
        {
            let blk = &data_blocks[scan];
            if nrm_idx.is_none() && blk.stride == 12 && is_valid_block(blk) {
                nrm_idx = Some(scan);
                used[scan] = true;
                scan += 1;
                continue;
            }
            if uv_idx.is_none() && blk.stride == 8 && is_valid_block(blk) {
                uv_idx = Some(scan);
                used[scan] = true;
                scan += 1;
                break;
            }
            // Stop before stepping into a new [12, 12, 8] segment stream.
            if nrm_idx.is_none() && uv_idx.is_none() {
                break;
            }
            scan += 1;
        }

        // Skip trailing extra vertex attribute blocks (tangent, binormal, weights, color,
        // skin indices) belonging to this same segment, stopping as soon as the next
        // [12, 12, 8] segment start or a different element_count is reached.
        if uv_idx.is_some() {
            while scan < data_blocks.len()
                && !used[scan]
                && data_blocks[scan].element_count == seg.vertex_count
            {
                let looks_like_next_seg = scan + 2 < data_blocks.len()
                    && data_blocks[scan].stride == 12
                    && data_blocks[scan + 1].stride == 12
                    && data_blocks[scan + 2].stride == 8
                    && data_blocks[scan + 1].element_count == seg.vertex_count
                    && data_blocks[scan + 2].element_count == seg.vertex_count;
                if looks_like_next_seg {
                    break;
                }
                used[scan] = true;
                scan += 1;
            }
        }
        blk_cursor = blk_cursor.max(scan);

        let positions = read_vec3_be(vram, &data_blocks[pi]);
        let normals = nrm_idx
            .map(|ni| read_vec3_be(vram, &data_blocks[ni]))
            .unwrap_or_default();
        let uvs = uv_idx
            .map(|ui| read_vec2_be(vram, &data_blocks[ui]))
            .unwrap_or_default();

        let indices = read_indices_u16_be(vram, seg);
        if indices.is_empty() {
            continue;
        }

        let (bounds_min, bounds_max) = compute_bounds(&positions);
        for c in 0..3 {
            global_min[c] = global_min[c].min(bounds_min[c]);
            global_max[c] = global_max[c].max(bounds_max[c]);
        }

        submeshes.push(PhyreSubmesh {
            vertex_count: seg.vertex_count,
            index_count: seg.index_count,
            positions,
            normals,
            uvs,
            indices,
            bounds_min,
            bounds_max,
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
    })
}

/// Parses `PPackedNamespace` and returns the ordered class name list (0-based; `class_id` is 1-based).
fn parse_packed_namespace_classes(ns: &[u8]) -> Result<Vec<String>> {
    // Primary verified PS3 PhyreEngine GCM layout:
    // 32-byte header: (magic=0x01020304, ns_size, type_count, class_count,
    //                  data_member_count, string_table_size, db_count, db_size)
    // Followed by type_count*4, class_count*36 (name_off at +0x08), member_count*24, string_table.
    if ns.len() >= 32 && read_u32_be(ns, 0x00) == 0x0102_0304 {
        let type_count = read_u32_be(ns, 0x08) as usize;
        let class_count = read_u32_be(ns, 0x0c) as usize;
        let member_count = read_u32_be(ns, 0x10) as usize;
        let string_table_size = read_u32_be(ns, 0x14) as usize;
        if let Some(names) = try_parse_ns_table(
            ns,
            32,
            type_count,
            4,
            class_count,
            36,
            8,
            member_count,
            24,
            string_table_size,
        ) {
            return Ok(names);
        }
    }

    // Fallback layouts for older/variant PhyreEngine headers without the 8-byte magic/size prefix.
    const LAYOUTS: &[(usize, usize, usize, usize, usize)] = &[
        (24, 4, 36, 8, 24),
        (24, 8, 36, 8, 24),
        (24, 4, 32, 8, 24),
        (24, 4, 36, 8, 20),
        (16, 4, 36, 8, 24),
        (16, 4, 28, 8, 20),
    ];

    for &(hdr_len, type_sz, class_sz, name_field_off, member_sz) in LAYOUTS {
        if ns.len() < hdr_len {
            continue;
        }
        let type_count = read_u32_be(ns, 0x00) as usize;
        let class_count = read_u32_be(ns, 0x04) as usize;
        let member_count = read_u32_be(ns, 0x08) as usize;
        let string_table_size = read_u32_be(ns, 0x0c) as usize;
        if let Some(names) = try_parse_ns_table(
            ns,
            hdr_len,
            type_count,
            type_sz,
            class_count,
            class_sz,
            name_field_off,
            member_count,
            member_sz,
            string_table_size,
        ) {
            return Ok(names);
        }
    }

    Err(GfxError::InvalidGim(
        "failed to parse PHYR packed namespace class table".into(),
    ))
}

#[allow(clippy::too_many_arguments)]
fn try_parse_ns_table(
    ns: &[u8],
    hdr_len: usize,
    type_count: usize,
    type_sz: usize,
    class_count: usize,
    class_sz: usize,
    name_field_off: usize,
    member_count: usize,
    member_sz: usize,
    string_table_size: usize,
) -> Option<Vec<String>> {
    let types_end = hdr_len.checked_add(type_count.checked_mul(type_sz)?)?;
    let classes_end = types_end.checked_add(class_count.checked_mul(class_sz)?)?;
    let members_end = classes_end.checked_add(member_count.checked_mul(member_sz)?)?;
    let str_end = members_end.checked_add(string_table_size)?;
    if str_end > ns.len() || class_count == 0 {
        return None;
    }
    let str_table = &ns[members_end..str_end];
    let mut names = Vec::with_capacity(class_count);
    for ci in 0..class_count {
        let off = types_end + ci * class_sz;
        let name_off = read_u32_be(ns, off + name_field_off) as usize;
        names.push(read_cstr_ident(str_table, name_off)?);
    }
    Some(names)
}

fn read_cstr_ident(str_table: &[u8], off: usize) -> Option<String> {
    if off >= str_table.len() {
        return None;
    }
    if off > 0 && str_table[off - 1] != 0 {
        return None;
    }
    let rest = &str_table[off..];
    let end = rest.iter().position(|&b| b == 0)?;
    if end == 0 || end > 128 {
        return None;
    }
    let slice = &rest[..end];
    if !slice.iter().all(|b| {
        b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'_' | b':' | b'<' | b'>' | b'.' | b' ' | b'*' | b',' | b'&'
            )
    }) {
        return None;
    }
    Some(String::from_utf8_lossy(slice).into_owned())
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
    fn from_camera(cam: &PhyreCameraParams) -> Self {
        let forward = normalize3([
            cam.target[0] - cam.eye[0],
            cam.target[1] - cam.eye[1],
            cam.target[2] - cam.eye[2],
        ]);
        let world_up = if forward[1].abs() > 0.99 {
            [0.0, 0.0, 1.0]
        } else {
            [0.0, 1.0, 0.0]
        };
        let right = normalize3(cross3(forward, world_up));
        let up = cross3(right, forward);
        Self { right, up, forward }
    }
}

#[inline]
fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

#[inline]
fn normalize3(v: [f32; 3]) -> [f32; 3] {
    let len = dot3(v, v).sqrt();
    if len <= 1e-6 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / len, v[1] / len, v[2] / len]
    }
}

#[inline]
fn read_u16_be(data: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([data[off], data[off + 1]])
}

#[inline]
fn read_u32_be(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

#[inline]
fn read_f32_be(data: &[u8], off: usize) -> f32 {
    f32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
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
    // PPackedNamespaceHeader (32 bytes, verified PS3 PhyreEngine GCM layout)
    ns.extend_from_slice(&0x0102_0304u32.to_be_bytes()); // magic
    ns.extend_from_slice(&ns_total_size.to_be_bytes()); // ns_size
    ns.extend_from_slice(&0u32.to_be_bytes()); // type_count
    ns.extend_from_slice(&(class_names.len() as u32).to_be_bytes()); // class_count
    ns.extend_from_slice(&0u32.to_be_bytes()); // member_count
    ns.extend_from_slice(&(str_table.len() as u32).to_be_bytes()); // string_table_size
    ns.extend_from_slice(&0u32.to_be_bytes()); // default_buffer_count
    ns.extend_from_slice(&0u32.to_be_bytes()); // default_buffer_size
    for &noff in &name_offsets {
        let mut desc = [0u8; 36];
        desc[8..12].copy_from_slice(&noff.to_be_bytes());
        ns.extend_from_slice(&desc);
    }
    ns.extend_from_slice(&str_table);

    // Build VRAM buffer: positions, normals, uvs, indices.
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

    // Build instance lists.
    let mut asset_data = Vec::new();
    for &s in asset_refs {
        asset_data.extend_from_slice(s.as_bytes());
        asset_data.push(0);
    }

    let mut seg_data = vec![0u8; MESH_SEGMENT_MIN_SIZE];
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

    let push_list_hdr = |out: &mut Vec<u8>, class_id: u32, count: u32, size: u32, obj_size: u32| {
        let mut h = [0u8; INSTANCE_LIST_HEADER_SIZE];
        h[0x00..0x04].copy_from_slice(&class_id.to_be_bytes());
        h[0x04..0x08].copy_from_slice(&count.to_be_bytes());
        h[0x08..0x0c].copy_from_slice(&size.to_be_bytes());
        h[0x0c..0x10].copy_from_slice(&obj_size.to_be_bytes());
        out.extend_from_slice(&h);
    };

    let mut hdr = vec![0u8; PHYR_HEADER_MIN_SIZE];
    hdr[0x00..0x04].copy_from_slice(PHYR_MAGIC);
    hdr[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
    hdr[0x08..0x0c].copy_from_slice(&(ns.len() as u32).to_be_bytes());
    hdr[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
    hdr[0x10..0x14].copy_from_slice(&3u32.to_be_bytes()); // 3 instance lists
    hdr[0x48..0x4c].copy_from_slice(&(vram.len() as u32).to_be_bytes());

    let mut out = hdr;
    out.extend_from_slice(&ns);
    push_list_hdr(
        &mut out,
        1,
        asset_refs.len() as u32,
        asset_data.len() as u32,
        0,
    );
    push_list_hdr(&mut out, 2, 1, seg_data.len() as u32, seg_data.len() as u32);
    push_list_hdr(
        &mut out,
        3,
        blk_specs.len() as u32,
        blk_data.len() as u32,
        blk_data.len() as u32,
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
        // Flip V turned v=0 into 1.0 and v=1 into 0.0
        assert!((verts[0].uv[1] - 1.0).abs() < 1e-5);
        assert!((verts[2].uv[1] - 0.0).abs() < 1e-5);
        // Soft half-Lambert shading stays bright in [0.68, 1.0]
        assert!(verts[0].color[0] >= 0.68 && verts[0].color[0] <= 1.0);
        // Screen-space X should be symmetric around VIRTUAL_WIDTH / 2 = 240
        assert!((verts[0].position[0] + verts[1].position[0] - VIRTUAL_WIDTH).abs() < 0.01);
        assert!(verts[2].position[1] < verts[0].position[1]); // y=1.5 is above y=0.5

        let cmds = sub.project_to_mesh_commands("char_body", &cam, [0.0; 3], 0.0, 1.0, true);
        assert_eq!(cmds.len(), 1);
        assert!(cmds[0].depth_test);
        assert!(cmds[0].depth_write);
        assert_eq!(cmds[0].indices.len(), 6);
    }

    #[test]
    fn painter_sorts_triangles_back_to_front() {
        // Two triangles: near at z = 1.0, far at z = -1.0 (camera at z = 3.0 looking at z = 0.0)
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
        // Far triangle (3,4,5) must come before near triangle (0,1,2)
        assert_eq!(proj_idx, vec![3, 4, 5, 0, 1, 2]);
    }
}
