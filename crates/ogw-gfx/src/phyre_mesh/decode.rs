//! Binary parser for Sony PhyreEngine `.dae.phyre` (`PHYR` `GCM\0`) containers.

use std::collections::BTreeSet;

use crate::gim::Result;
use crate::phyre_common::{
    decode_array_fixups, mat4_identity, parse_phyr_container, read_cstr_at, read_f32_be,
    read_i32_be, read_mat4_be, read_u16_be, read_u32_be, read_uleb128, ArrayFixupField, Mat4,
    PhyrContainer, PhyrInstanceList,
};
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

use super::{
    PhyreMaterialBinding, PhyreMesh, PhyreNode, PhyreSkeleton, PhyreSkinBoneRemap, PhyreSubmesh,
};

pub(super) const MESH_SEGMENT_MIN_SIZE: usize = 104;
pub(super) const DATA_BLOCK_GCM_MIN_SIZE: usize = 80;
const PNODE_SIZE: usize = 96;
const PSKIN_BONE_REMAP_SIZE: usize = 4;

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
    let mesh_count = container.find_list("PMesh").map_or(0, |l| l.count);
    let seg_list_index = container.find_list("PMeshSegment").map(|l| l.index);
    let seg_local_mats: Vec<u32> = segments.iter().map(|s| s.material_index).collect();
    let (materials, seg_to_mat_idx) = decode_material_bindings_and_segment_map(
        &container,
        &import_refs,
        mesh_count,
        seg_list_index,
        &seg_local_mats,
    );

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
    mesh_count: usize,
    seg_list_index: Option<usize>,
    seg_local_mats: &[u32],
) -> (Vec<PhyreMaterialBinding>, Vec<Option<usize>>) {
    let seg_count = seg_local_mats.len();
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

        // 3. Decode `PMeshSegment[seg_idx] -> PMaterial[mat_idx]`.
        if mat_count > 0 && seg_count > 0 {
            // 3a. Multi-mesh assets (`PMesh.count > 1`): `0x70 <field> <seg_list>` encodes
            // `(start_seg, seg_count)` ranges per `PMesh`, followed by `0x75 <field> <mat_list> <pc>`
            // 3-ULEB128 triplets `(mesh_idx, global_mat_idx, local_mat_idx)` (entries may be
            // ordered by material slot rather than `seg_idx`).
            if mesh_count > 1 {
                if let Some(seg_li) = seg_list_index {
                    if let Some(mesh_of_seg) =
                        decode_mesh_index_per_segment(pf, seg_li, mesh_count, seg_count)
                    {
                        if let Some(map) = decode_multi_mesh_segment_materials(
                            pf,
                            mat_list.index,
                            mat_count,
                            mesh_count,
                            &mesh_of_seg,
                            seg_local_mats,
                        ) {
                            seg_to_mat = map;
                        }
                    }
                }
            }

            // 3b. Single-mesh `0x75` sparse `(mat_idx, seg_idx)` pairs or `0x78` dense list fallback.
            if seg_to_mat.is_empty() {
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

/// Decodes `0x70 <field> <seg_list>` records containing `mesh_count` `(start_seg, seg_count)`
/// ULEB128 pairs mapping every `PMeshSegment` index to its owning `PMesh` index.
fn decode_mesh_index_per_segment(
    pf: &[u8],
    seg_list_index: usize,
    mesh_count: usize,
    seg_count: usize,
) -> Option<Vec<usize>> {
    let mut best: Option<(u8, Vec<usize>)> = None;
    for start in 0..pf.len().saturating_sub(2) {
        if pf[start] != 0x70 {
            continue;
        }
        let mut p = start + 1;
        let Ok(field_tag) = read_uleb128(pf, &mut p) else {
            continue;
        };
        let Ok(target_list) = read_uleb128(pf, &mut p) else {
            continue;
        };
        if target_list as usize != seg_list_index {
            continue;
        }
        let mut map = vec![None; seg_count];
        let mut ok = true;
        for m in 0..mesh_count {
            let (Ok(start_seg), Ok(cnt)) = (read_uleb128(pf, &mut p), read_uleb128(pf, &mut p))
            else {
                ok = false;
                break;
            };
            let ss = start_seg as usize;
            let c = cnt as usize;
            if ss > seg_count || c > seg_count - ss {
                ok = false;
                break;
            }
            for slot in &mut map[ss..ss + c] {
                if slot.is_some() {
                    ok = false;
                    break;
                }
                *slot = Some(m);
            }
            if !ok {
                break;
            }
        }
        if ok && map.iter().all(Option::is_some) {
            let score = u8::from(field_tag == 0x11);
            let resolved: Vec<usize> = map.into_iter().map(Option::unwrap).collect();
            if best.as_ref().is_none_or(|(bs, _)| score > *bs) {
                best = Some((score, resolved));
                if score == 1 {
                    break;
                }
            }
        }
    }
    best.map(|(_, m)| m)
}

/// Decodes multi-mesh `0x75 <field> <mat_list> <count>` records storing 3-ULEB128 triplets
/// `(mesh_idx, global_mat_idx, local_mat_idx)` and resolves `seg_to_mat` using
/// `(mesh_of_seg[seg_idx], seg_local_mats[seg_idx])`.
fn decode_multi_mesh_segment_materials(
    pf: &[u8],
    mat_list_index: usize,
    mat_count: usize,
    mesh_count: usize,
    mesh_of_seg: &[usize],
    seg_local_mats: &[u32],
) -> Option<Vec<Option<usize>>> {
    let seg_count = seg_local_mats.len();
    let mut best: Option<(u8, usize, Vec<Option<usize>>)> = None;
    for start in 0..pf.len().saturating_sub(2) {
        if pf[start] != 0x75 {
            continue;
        }
        let mut p = start + 1;
        let Ok(field_tag) = read_uleb128(pf, &mut p) else {
            continue;
        };
        let Ok(target_list) = read_uleb128(pf, &mut p) else {
            continue;
        };
        if target_list as usize != mat_list_index {
            continue;
        }
        let Ok(triplet_count) = read_uleb128(pf, &mut p) else {
            continue;
        };
        let tc = triplet_count as usize;
        if tc == 0 || tc > seg_count {
            continue;
        }
        let mut lut: std::collections::BTreeMap<(usize, u32), usize> =
            std::collections::BTreeMap::new();
        let mut ok = true;
        for _ in 0..tc {
            let (Ok(mesh_idx), Ok(mat_idx), Ok(local_mat_idx)) = (
                read_uleb128(pf, &mut p),
                read_uleb128(pf, &mut p),
                read_uleb128(pf, &mut p),
            ) else {
                ok = false;
                break;
            };
            let msi = mesh_idx as usize;
            let mi = mat_idx as usize;
            if msi >= mesh_count
                || mi >= mat_count
                || lut.insert((msi, local_mat_idx), mi).is_some()
            {
                ok = false;
                break;
            }
        }
        if !ok {
            continue;
        }
        let map: Vec<Option<usize>> = (0..seg_count)
            .map(|si| lut.get(&(mesh_of_seg[si], seg_local_mats[si])).copied())
            .collect();
        let hits = map.iter().filter(|m| m.is_some()).count();
        if hits == 0 {
            continue;
        }
        let field_score = u8::from(field_tag == 0x79);
        let key = (field_score, hits);
        if best.as_ref().is_none_or(|(bs, bh, _)| key > (*bs, *bh)) {
            best = Some((field_score, hits, map));
        }
    }
    best.map(|(_, _, map)| map)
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
