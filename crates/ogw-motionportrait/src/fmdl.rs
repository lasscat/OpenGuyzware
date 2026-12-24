use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const FMDL_MAGIC: &[u8; 4] = b"FMDL";
pub const FMDL_V2_VERSION: [u8; 4] = [0x01, 0x45, 0xD1, 0x3E];
pub const FMDL_SENTINEL: u16 = 0x7FFF;

/// Material descriptor inside `.fmdl`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FmdlMaterial {
    pub name: String,
    pub color_indices: [u16; 4],
    pub param: u16,
}

/// Single vertex attribute record inside `.fmdl` (18 bytes on disk).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct FmdlVertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [u8; 4],
    pub uv: [f32; 2],
    /// First 3 bone skinning weights `(w0, w1, w2)`. If a batch uses a 4th bone,
    /// `w3 = (1.0 - w0 - w1 - w2).max(0.0)`.
    pub weights3: [f32; 3],
}

/// PSP 4-bone skinning batch with triangulated indices into `FmdlModel::vertices`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FmdlSkinBatch {
    /// Up to 4 bone palette indices (`None` when `0x7FFF`).
    pub bone_slots: [Option<usize>; 4],
    /// Global vertex indices (into `FmdlModel::vertices`) referenced by this batch.
    pub batch_vertices: Vec<u16>,
    /// Triangulated triangle list (`triangles.len() % 3 == 0`), storing local indices `0..batch_vertices.len()`.
    pub triangles: Vec<u16>,
    /// Original triangle strip count before expansion.
    pub strip_count: usize,
}

/// Bind-pose hierarchy node inside `.fmdl` (used to build exact inverse bind matrices).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FmdlNode {
    pub name: String,
    pub basis: [[f32; 3]; 3],
    pub position: [f32; 3],
    pub first_child: Option<usize>,
    pub child_count: usize,
    pub mesh_index: Option<usize>,
}

/// Parsed `.fmdl` 3D skinned character part model (e.g. `Taiga_Body.fmdl`, `Ami_Face.fmdl`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FmdlModel {
    pub version_bytes: [u8; 4],
    pub crc32: u32,
    pub mesh_name: String,
    pub texture_names: Vec<String>,
    pub materials: Vec<FmdlMaterial>,
    pub bone_palette: Vec<String>,
    pub vertices: Vec<FmdlVertex>,
    pub batches: Vec<FmdlSkinBatch>,
    pub nodes: Vec<FmdlNode>,
}

impl FmdlModel {
    /// Parses a raw or gzipped `.fmdl` binary mesh file.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 46 {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "file too short ({} bytes, need >= 46)",
                data.len()
            )));
        }
        if &data[0..4] != FMDL_MAGIC {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "invalid magic {:?}",
                &data[0..4]
            )));
        }

        let version_bytes: [u8; 4] = data[4..8].try_into().unwrap();
        if version_bytes == FMDL_V2_VERSION {
            return Self::parse_v2(&data);
        }
        let crc32 = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        if 46 + payload_size != data.len() {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "payload_size mismatch: header {payload_size}, actual {}",
                data.len() - 46
            )));
        }

        let mut h = [0usize; 15];
        for (i, slot) in h.iter_mut().enumerate() {
            let o = 16 + i * 2;
            *slot = u16::from_le_bytes(data[o..o + 2].try_into().unwrap()) as usize;
        }
        let str_len = h[0];
        let idx_pool_len = h[1];
        let bone_pal_cnt = h[2];
        let uv_cnt = h[3];
        let vec3_cnt = h[4];
        let color_cnt = h[5];
        let vert_cnt = h[6];
        let tex_cnt = h[7];
        let mat_cnt = h[8];
        let batch_cnt = h[9];
        let _reserved10 = h[10];
        let aux_cnt = h[11];
        let mesh_cnt = h[12];
        let node_cnt = h[13];

        let expected = 46
            + str_len
            + idx_pool_len * 2
            + bone_pal_cnt * 2
            + uv_cnt * 8
            + vec3_cnt * 12
            + color_cnt * 4
            + vert_cnt * 18
            + tex_cnt * 4
            + mat_cnt * 12
            + batch_cnt * 16
            + aux_cnt * 10
            + mesh_cnt * 10
            + node_cnt * 16;
        if expected != data.len() {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "computed size {expected} != file length {}",
                data.len()
            )));
        }

        let mut cur = 46usize;
        let str_tbl = &data[cur..cur + str_len];
        cur += str_len;

        let mut index_pool = Vec::with_capacity(idx_pool_len);
        for _ in 0..idx_pool_len {
            index_pool.push(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()));
            cur += 2;
        }

        let mut bone_palette = Vec::with_capacity(bone_pal_cnt);
        for _ in 0..bone_pal_cnt {
            let off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            cur += 2;
            bone_palette.push(read_cstr(str_tbl, off)?);
        }

        let mut uv_pool = Vec::with_capacity(uv_cnt);
        for _ in 0..uv_cnt {
            let u = f32::from_le_bytes(data[cur..cur + 4].try_into().unwrap());
            let v = f32::from_le_bytes(data[cur + 4..cur + 8].try_into().unwrap());
            cur += 8;
            uv_pool.push([u, v]);
        }

        let mut vec3_pool = Vec::with_capacity(vec3_cnt);
        for _ in 0..vec3_cnt {
            let x = f32::from_le_bytes(data[cur..cur + 4].try_into().unwrap());
            let y = f32::from_le_bytes(data[cur + 4..cur + 8].try_into().unwrap());
            let z = f32::from_le_bytes(data[cur + 8..cur + 12].try_into().unwrap());
            cur += 12;
            vec3_pool.push([x, y, z]);
        }

        let mut color_pool = Vec::with_capacity(color_cnt);
        for _ in 0..color_cnt {
            color_pool.push([data[cur], data[cur + 1], data[cur + 2], data[cur + 3]]);
            cur += 4;
        }

        let get_vec3 = |idx: usize, field: &str| -> Result<[f32; 3]> {
            vec3_pool.get(idx).copied().ok_or_else(|| {
                MotionPortraitError::InvalidFmdl(format!(
                    "{field} vec3 index {idx} out of range ({vec3_cnt})"
                ))
            })
        };

        let mut vertices = Vec::with_capacity(vert_cnt);
        for _ in 0..vert_cnt {
            let pos_i = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let norm_i = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap()) as usize;
            let col_i = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            let uv_i = u16::from_le_bytes(data[cur + 6..cur + 8].try_into().unwrap()) as usize;
            // words 4, 5, 6 are typically (1, 1, 1)
            let w_i = u16::from_le_bytes(data[cur + 14..cur + 16].try_into().unwrap()) as usize;
            cur += 18;

            let position = get_vec3(pos_i, "vertex.pos")?;
            let raw_norm = get_vec3(norm_i, "vertex.norm")?;
            let nlen =
                (raw_norm[0] * raw_norm[0] + raw_norm[1] * raw_norm[1] + raw_norm[2] * raw_norm[2])
                    .sqrt();
            let normal = if nlen > 1e-6 {
                [raw_norm[0] / nlen, raw_norm[1] / nlen, raw_norm[2] / nlen]
            } else {
                [0.0, 0.0, 1.0]
            };
            let color = color_pool
                .get(col_i)
                .copied()
                .unwrap_or([255, 255, 255, 255]);
            let uv = uv_pool.get(uv_i).copied().ok_or_else(|| {
                MotionPortraitError::InvalidFmdl(format!("uv index {uv_i} out of range ({uv_cnt})"))
            })?;
            let weights3 = vec3_pool.get(w_i).copied().unwrap_or([1.0, 0.0, 0.0]);
            vertices.push(FmdlVertex {
                position,
                normal,
                color,
                uv,
                weights3,
            });
        }

        let mut texture_names = Vec::with_capacity(tex_cnt);
        for _ in 0..tex_cnt {
            let name_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            cur += 4;
            texture_names.push(read_cstr(str_tbl, name_off)?);
        }

        let mut materials = Vec::with_capacity(mat_cnt);
        for _ in 0..mat_cnt {
            let name_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let c0 = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap());
            let c1 = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap());
            let c2 = u16::from_le_bytes(data[cur + 6..cur + 8].try_into().unwrap());
            let c3 = u16::from_le_bytes(data[cur + 8..cur + 10].try_into().unwrap());
            let param = u16::from_le_bytes(data[cur + 10..cur + 12].try_into().unwrap());
            cur += 12;
            materials.push(FmdlMaterial {
                name: read_cstr(str_tbl, name_off)?,
                color_indices: [c0, c1, c2, c3],
                param,
            });
        }

        let mut batches = Vec::with_capacity(batch_cnt);
        for bi in 0..batch_cnt {
            let mut bone_slots = [None; 4];
            for slot in &mut bone_slots {
                let raw = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap());
                cur += 2;
                if raw != FMDL_SENTINEL {
                    let bidx = raw as usize;
                    if bidx >= bone_pal_cnt {
                        return Err(MotionPortraitError::InvalidFmdl(format!(
                            "batch {bi} bone slot {bidx} out of range ({bone_pal_cnt})"
                        )));
                    }
                    *slot = Some(bidx);
                }
            }
            let vidx_start = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let vidx_count =
                u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap()) as usize;
            let strip_len_start =
                u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            let strip_count =
                u16::from_le_bytes(data[cur + 6..cur + 8].try_into().unwrap()) as usize;
            cur += 8;

            if vidx_start + vidx_count > index_pool.len() {
                return Err(MotionPortraitError::InvalidFmdl(format!(
                    "batch {bi} vertex slice {vidx_start}..{} exceeds index pool {}",
                    vidx_start + vidx_count,
                    index_pool.len()
                )));
            }
            let batch_vertices = index_pool[vidx_start..vidx_start + vidx_count].to_vec();
            for &vid in &batch_vertices {
                if (vid as usize) >= vert_cnt {
                    return Err(MotionPortraitError::InvalidFmdl(format!(
                        "batch {bi} vertex id {vid} out of range ({vert_cnt})"
                    )));
                }
            }

            if strip_len_start + strip_count > index_pool.len() {
                return Err(MotionPortraitError::InvalidFmdl(format!(
                    "batch {bi} strip len slice out of bounds"
                )));
            }
            let strip_lens = &index_pool[strip_len_start..strip_len_start + strip_count];
            let mut strip_pos = strip_len_start + strip_count;
            let mut triangles = Vec::new();

            for &slen_u16 in strip_lens {
                let slen = slen_u16 as usize;
                if strip_pos + slen > index_pool.len() {
                    return Err(MotionPortraitError::InvalidFmdl(format!(
                        "batch {bi} strip indices overflow index pool"
                    )));
                }
                let strip = &index_pool[strip_pos..strip_pos + slen];
                strip_pos += slen;

                for &local_v in strip {
                    if (local_v as usize) >= vidx_count {
                        return Err(MotionPortraitError::InvalidFmdl(format!(
                            "batch {bi} local strip index {local_v} >= vidx_count {vidx_count}"
                        )));
                    }
                }
                // Expand triangle strip to consistent-winding triangle list
                for k in 0..slen.saturating_sub(2) {
                    let (a, b, c) = if k % 2 == 0 {
                        (strip[k], strip[k + 1], strip[k + 2])
                    } else {
                        (strip[k + 1], strip[k], strip[k + 2])
                    };
                    if a != b && b != c && a != c {
                        triangles.push(a);
                        triangles.push(b);
                        triangles.push(c);
                    }
                }
            }

            batches.push(FmdlSkinBatch {
                bone_slots,
                batch_vertices,
                triangles,
                strip_count,
            });
        }

        // Skip aux sentinel records
        cur += aux_cnt * 10;

        let mut mesh_name = String::new();
        for mi in 0..mesh_cnt {
            let name_off = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            if mi == 0 {
                mesh_name = read_cstr(str_tbl, name_off)?;
            }
            cur += 10;
        }

        let mut nodes = Vec::with_capacity(node_cnt);
        for _ in 0..node_cnt {
            let name_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let ax = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap()) as usize;
            let ay = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            let az = u16::from_le_bytes(data[cur + 6..cur + 8].try_into().unwrap()) as usize;
            let pos = u16::from_le_bytes(data[cur + 8..cur + 10].try_into().unwrap()) as usize;
            let first_child_raw = u16::from_le_bytes(data[cur + 10..cur + 12].try_into().unwrap());
            let child_count =
                u16::from_le_bytes(data[cur + 12..cur + 14].try_into().unwrap()) as usize;
            let mesh_raw = u16::from_le_bytes(data[cur + 14..cur + 16].try_into().unwrap());
            cur += 16;

            nodes.push(FmdlNode {
                name: read_cstr(str_tbl, name_off)?,
                basis: [
                    get_vec3(ax, "node.axis_x")?,
                    get_vec3(ay, "node.axis_y")?,
                    get_vec3(az, "node.axis_z")?,
                ],
                position: get_vec3(pos, "node.pos")?,
                first_child: (first_child_raw != FMDL_SENTINEL).then_some(first_child_raw as usize),
                child_count,
                mesh_index: (mesh_raw != FMDL_SENTINEL).then_some(mesh_raw as usize),
            });
        }

        Ok(Self {
            version_bytes,
            crc32,
            mesh_name,
            texture_names,
            materials,
            bone_palette,
            vertices,
            batches,
            nodes,
        })
    }

    /// Parses Gen 2.0b (`01 45 D1 3E`, 54-byte header) float-deduplicated `FMDL` v2 models
    /// packed inside `.funi` Union bundles (*Suzumiya Haruhi no Tsuisou*, 1,608/1,608 verified).
    fn parse_v2(data: &[u8]) -> Result<Self> {
        if data.len() < 54 {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "FMDL v2 too short ({} bytes, need >= 54)",
                data.len()
            )));
        }
        let version_bytes: [u8; 4] = data[4..8].try_into().unwrap();
        let crc32 = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let payload_end = 54 + payload_size;
        let trailing = data.len().checked_sub(payload_end).ok_or_else(|| {
            MotionPortraitError::InvalidFmdl(format!(
                "FMDL v2 payload_size mismatch: header {payload_size}, actual {}",
                data.len().saturating_sub(54)
            ))
        })?;
        if trailing > 3 || !data[payload_end..].iter().all(|&b| b == 0) {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "FMDL v2 trailing padding invalid ({trailing} bytes)"
            )));
        }

        let mut h = [0usize; 19];
        for (i, slot) in h.iter_mut().enumerate() {
            let o = 16 + i * 2;
            *slot = u16::from_le_bytes(data[o..o + 2].try_into().unwrap()) as usize;
        }
        let str_len = h[0];
        let idx_pool_len = h[1];
        let _reserved2 = h[2];
        let bone_pal_cnt = h[3];
        let fpool_cnt = h[4];
        let uv_cnt = h[5];
        let pos_vec3_cnt = h[6];
        let norm_vec3_cnt = h[7];
        let weight4_cnt = h[8];
        let color_cnt = h[9];
        let vert_cnt = h[10];
        let tex_cnt = h[11];
        let mat_cnt = h[12];
        let batch_cnt = h[13];
        let draw_cnt_a = h[14];
        let _draw_cnt_b = h[15];
        let mesh_cnt = h[16];
        let node_cnt = h[17];

        let expected = 54
            + str_len
            + idx_pool_len * 2
            + bone_pal_cnt * 2
            + fpool_cnt * 4
            + uv_cnt * 4
            + pos_vec3_cnt * 6
            + norm_vec3_cnt * 6
            + weight4_cnt * 8
            + color_cnt * 4
            + vert_cnt * 34
            + tex_cnt * 4
            + mat_cnt * 106
            + batch_cnt * 28
            + draw_cnt_a * 70
            + mesh_cnt * 10
            + node_cnt * 16;
        if expected != payload_end {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "FMDL v2 computed size {expected} != payload end {payload_end}"
            )));
        }

        let mut cur = 54usize;
        let str_tbl = &data[cur..cur + str_len];
        cur += str_len;

        let mut index_pool = Vec::with_capacity(idx_pool_len);
        for _ in 0..idx_pool_len {
            index_pool.push(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()));
            cur += 2;
        }

        let mut bone_palette = Vec::with_capacity(bone_pal_cnt);
        for _ in 0..bone_pal_cnt {
            let off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            cur += 2;
            bone_palette.push(read_cstr(str_tbl, off)?);
        }

        let mut fpool = Vec::with_capacity(fpool_cnt);
        for _ in 0..fpool_cnt {
            fpool.push(f32::from_le_bytes(data[cur..cur + 4].try_into().unwrap()));
            cur += 4;
        }
        let get_f = |idx: u16| -> Result<f32> {
            fpool.get(idx as usize).copied().ok_or_else(|| {
                MotionPortraitError::InvalidFmdl(format!(
                    "FMDL v2 fpool index {idx} out of range ({fpool_cnt})"
                ))
            })
        };

        let mut uv_pool = Vec::with_capacity(uv_cnt);
        for _ in 0..uv_cnt {
            let u = get_f(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()))?;
            let v = get_f(u16::from_le_bytes(
                data[cur + 2..cur + 4].try_into().unwrap(),
            ))?;
            cur += 4;
            uv_pool.push([u, v]);
        }

        let mut pos_vec3 = Vec::with_capacity(pos_vec3_cnt);
        for _ in 0..pos_vec3_cnt {
            let x = get_f(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()))?;
            let y = get_f(u16::from_le_bytes(
                data[cur + 2..cur + 4].try_into().unwrap(),
            ))?;
            let z = get_f(u16::from_le_bytes(
                data[cur + 4..cur + 6].try_into().unwrap(),
            ))?;
            cur += 6;
            pos_vec3.push([x, y, z]);
        }

        let mut norm_vec3 = Vec::with_capacity(norm_vec3_cnt);
        for _ in 0..norm_vec3_cnt {
            let x = get_f(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()))?;
            let y = get_f(u16::from_le_bytes(
                data[cur + 2..cur + 4].try_into().unwrap(),
            ))?;
            let z = get_f(u16::from_le_bytes(
                data[cur + 4..cur + 6].try_into().unwrap(),
            ))?;
            cur += 6;
            norm_vec3.push([x, y, z]);
        }

        let mut weight4_pool = Vec::with_capacity(weight4_cnt);
        for _ in 0..weight4_cnt {
            let w0 = get_f(u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()))?;
            let w1 = get_f(u16::from_le_bytes(
                data[cur + 2..cur + 4].try_into().unwrap(),
            ))?;
            let w2 = get_f(u16::from_le_bytes(
                data[cur + 4..cur + 6].try_into().unwrap(),
            ))?;
            let _w3 = get_f(u16::from_le_bytes(
                data[cur + 6..cur + 8].try_into().unwrap(),
            ))?;
            cur += 8;
            weight4_pool.push([w0, w1, w2]);
        }

        let mut color_pool = Vec::with_capacity(color_cnt);
        for _ in 0..color_cnt {
            color_pool.push([data[cur], data[cur + 1], data[cur + 2], data[cur + 3]]);
            cur += 4;
        }

        let mut vertices = Vec::with_capacity(vert_cnt);
        for _ in 0..vert_cnt {
            let w = |idx: usize| -> usize {
                u16::from_le_bytes(data[cur + idx * 2..cur + idx * 2 + 2].try_into().unwrap())
                    as usize
            };
            let pos_i = w(0);
            let weight_i = w(1);
            let col_i = w(2);
            let norm_i = w(3);
            let uv0_i = w(5);
            cur += 34;

            let position = pos_vec3.get(pos_i).copied().ok_or_else(|| {
                MotionPortraitError::InvalidFmdl(format!(
                    "FMDL v2 vertex pos {pos_i} out of range ({pos_vec3_cnt})"
                ))
            })?;
            let raw_norm = norm_vec3.get(norm_i).copied().unwrap_or([0.0, 0.0, 1.0]);
            let nlen =
                (raw_norm[0] * raw_norm[0] + raw_norm[1] * raw_norm[1] + raw_norm[2] * raw_norm[2])
                    .sqrt();
            let normal = if nlen > 1e-6 {
                [raw_norm[0] / nlen, raw_norm[1] / nlen, raw_norm[2] / nlen]
            } else {
                [0.0, 0.0, 1.0]
            };
            let color = color_pool
                .get(col_i)
                .copied()
                .unwrap_or([255, 255, 255, 255]);
            let uv = uv_pool.get(uv0_i).copied().unwrap_or([0.0, 0.0]);
            let weights3 = weight4_pool
                .get(weight_i)
                .copied()
                .unwrap_or([1.0, 0.0, 0.0]);
            vertices.push(FmdlVertex {
                position,
                normal,
                color,
                uv,
                weights3,
            });
        }

        let mut texture_names = Vec::with_capacity(tex_cnt);
        for _ in 0..tex_cnt {
            let slot_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let gim_off = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap()) as usize;
            cur += 4;
            let gim_name = read_cstr(str_tbl, gim_off)?;
            if !gim_name.is_empty() {
                texture_names.push(gim_name);
            } else {
                texture_names.push(read_cstr(str_tbl, slot_off)?);
            }
        }

        let mut materials = Vec::with_capacity(mat_cnt);
        for _ in 0..mat_cnt {
            let name_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let param = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap());
            cur += 106;
            materials.push(FmdlMaterial {
                name: read_cstr(str_tbl, name_off)?,
                color_indices: [0, 0, 0, 0],
                param,
            });
        }

        let mut batches = Vec::with_capacity(batch_cnt);
        for bi in 0..batch_cnt {
            let w = |idx: usize| -> u16 {
                u16::from_le_bytes(data[cur + idx * 2..cur + idx * 2 + 2].try_into().unwrap())
            };
            let mut bone_slots = [None; 4];
            for (si, slot) in bone_slots.iter_mut().enumerate() {
                let raw = w(si);
                if raw != FMDL_SENTINEL {
                    let bidx = raw as usize;
                    if bidx >= bone_pal_cnt {
                        return Err(MotionPortraitError::InvalidFmdl(format!(
                            "FMDL v2 batch {bi} bone slot {bidx} out of range ({bone_pal_cnt})"
                        )));
                    }
                    *slot = Some(bidx);
                }
            }
            let vidx_start = (u32::from(w(4)) | (u32::from(w(5)) << 16)) as usize;
            let vidx_count = w(6) as usize;
            let strip_idx_start = (u32::from(w(7)) | (u32::from(w(8)) << 16)) as usize;
            let strip_idx_total = w(9) as usize;
            let strip_len_start = (u32::from(w(10)) | (u32::from(w(11)) << 16)) as usize;
            let strip_count = w(12) as usize;
            cur += 28;

            if vidx_start + vidx_count > index_pool.len() {
                return Err(MotionPortraitError::InvalidFmdl(format!(
                    "FMDL v2 batch {bi} vidx slice exceeds index_pool"
                )));
            }
            let batch_vertices = index_pool[vidx_start..vidx_start + vidx_count].to_vec();
            for &vid in &batch_vertices {
                if (vid as usize) >= vert_cnt {
                    return Err(MotionPortraitError::InvalidFmdl(format!(
                        "FMDL v2 batch {bi} vertex id {vid} out of range ({vert_cnt})"
                    )));
                }
            }

            if strip_len_start + strip_count > index_pool.len()
                || strip_idx_start + strip_idx_total > index_pool.len()
            {
                return Err(MotionPortraitError::InvalidFmdl(format!(
                    "FMDL v2 batch {bi} strip slices exceed index_pool"
                )));
            }
            let strip_lens = &index_pool[strip_len_start..strip_len_start + strip_count];
            let mut strip_pos = strip_idx_start;
            let strip_end = strip_idx_start + strip_idx_total;
            let mut triangles = Vec::new();
            for &slen_u16 in strip_lens {
                let slen = slen_u16 as usize;
                if strip_pos + slen > strip_end {
                    return Err(MotionPortraitError::InvalidFmdl(format!(
                        "FMDL v2 batch {bi} strip length overflows strip_idx_total"
                    )));
                }
                let strip = &index_pool[strip_pos..strip_pos + slen];
                strip_pos += slen;
                for &local_v in strip {
                    if (local_v as usize) >= vidx_count {
                        return Err(MotionPortraitError::InvalidFmdl(format!(
                            "FMDL v2 batch {bi} local strip index {local_v} >= {vidx_count}"
                        )));
                    }
                }
                for k in 0..slen.saturating_sub(2) {
                    let (a, b, c) = if k % 2 == 0 {
                        (strip[k], strip[k + 1], strip[k + 2])
                    } else {
                        (strip[k + 1], strip[k], strip[k + 2])
                    };
                    if a != b && b != c && a != c {
                        triangles.push(a);
                        triangles.push(b);
                        triangles.push(c);
                    }
                }
            }

            batches.push(FmdlSkinBatch {
                bone_slots,
                batch_vertices,
                triangles,
                strip_count,
            });
        }

        // Skip PSP GE draw chunk descriptors
        cur += draw_cnt_a * 70;

        let mut mesh_name = String::new();
        for mi in 0..mesh_cnt {
            let name_off = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            if mi == 0 {
                mesh_name = read_cstr(str_tbl, name_off)?;
            }
            cur += 10;
        }

        let mut nodes = Vec::with_capacity(node_cnt);
        for _ in 0..node_cnt {
            let name_off = u16::from_le_bytes(data[cur..cur + 2].try_into().unwrap()) as usize;
            let ax = u16::from_le_bytes(data[cur + 2..cur + 4].try_into().unwrap()) as usize;
            let ay = u16::from_le_bytes(data[cur + 4..cur + 6].try_into().unwrap()) as usize;
            let az = u16::from_le_bytes(data[cur + 6..cur + 8].try_into().unwrap()) as usize;
            let pos = u16::from_le_bytes(data[cur + 8..cur + 10].try_into().unwrap()) as usize;
            let first_child_raw = u16::from_le_bytes(data[cur + 10..cur + 12].try_into().unwrap());
            let child_count =
                u16::from_le_bytes(data[cur + 12..cur + 14].try_into().unwrap()) as usize;
            let mesh_raw = u16::from_le_bytes(data[cur + 14..cur + 16].try_into().unwrap());
            cur += 16;

            let get_p = |idx: usize| -> Result<[f32; 3]> {
                pos_vec3.get(idx).copied().ok_or_else(|| {
                    MotionPortraitError::InvalidFmdl(format!(
                        "FMDL v2 node vec3 {idx} out of range ({pos_vec3_cnt})"
                    ))
                })
            };

            nodes.push(FmdlNode {
                name: read_cstr(str_tbl, name_off)?,
                basis: [get_p(ax)?, get_p(ay)?, get_p(az)?],
                position: get_p(pos)?,
                first_child: (first_child_raw != FMDL_SENTINEL).then_some(first_child_raw as usize),
                child_count,
                mesh_index: (mesh_raw != FMDL_SENTINEL).then_some(mesh_raw as usize),
            });
        }

        Ok(Self {
            version_bytes,
            crc32,
            mesh_name,
            texture_names,
            materials,
            bone_palette,
            vertices,
            batches,
            nodes,
        })
    }

    /// Total triangle count across all PSP skinning batches.
    pub fn triangle_count(&self) -> usize {
        self.batches.iter().map(|b| b.triangles.len() / 3).sum()
    }

    /// Primary embedded texture stem (if present).
    pub fn primary_texture_name(&self) -> Option<&str> {
        self.texture_names.first().map(String::as_str)
    }
}

fn read_cstr(pool: &[u8], offset: usize) -> Result<String> {
    if offset >= pool.len() {
        return Err(MotionPortraitError::InvalidFmdl(format!(
            "string offset 0x{offset:x} out of bounds ({})",
            pool.len()
        )));
    }
    let slice = &pool[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

/// Builds a valid synthetic `.fmdl` skinned quad mesh bound to `"Face"` for unit tests.
pub fn build_synthetic_fmdl(texture_name: &str, bone_name: &str) -> Vec<u8> {
    let mut str_tbl = Vec::new();
    let mut add_str = |s: &str| -> u16 {
        let off = str_tbl.len() as u16;
        str_tbl.extend_from_slice(s.as_bytes());
        str_tbl.push(0);
        off
    };
    let tex_off = add_str(texture_name);
    let mat0_off = add_str("Scene_Material");
    let mat1_off = add_str("Mat0");
    let root_off = add_str("Root");
    let bone_off = add_str(bone_name);
    let mesh_off = add_str("head");

    // 4 vertices in a single 4-vertex strip (2 triangles)
    let index_pool: [u16; 9] = [
        0, 1, 2, 3, // batch vertices
        4, // 1 strip of length 4
        0, 1, 2, 3, // strip indices
    ];
    let bone_pal: [u16; 1] = [bone_off];
    let uvs: [[f32; 2]; 4] = [[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]];
    let vecs: [[f32; 3]; 9] = [
        [1.0, 0.0, 0.0],   // 0: axis_x & weight (1,0,0)
        [0.0, 1.0, 0.0],   // 1: axis_y
        [0.0, 0.0, 1.0],   // 2: axis_z / normal
        [0.0, 0.0, 0.0],   // 3: zero pos
        [0.0, 1.2, 0.0],   // 4: bone bind pos
        [-0.2, 1.4, 0.05], // 5: v0
        [0.2, 1.4, 0.05],  // 6: v1
        [-0.2, 1.0, 0.05], // 7: v2
        [0.2, 1.0, 0.05],  // 8: v3
    ];
    let colors: [[u8; 4]; 6] = [[100, 100, 100, 100]; 6];

    let payload_size = str_tbl.len()
        + index_pool.len() * 2
        + bone_pal.len() * 2
        + uvs.len() * 8
        + vecs.len() * 12
        + colors.len() * 4
        + 4 * 18
        + 4
        + 2 * 12
        + 16
        + 10
        + 10
        + 2 * 16;

    let mut out = Vec::with_capacity(46 + payload_size);
    out.extend_from_slice(FMDL_MAGIC);
    out.extend_from_slice(&[0x01, 0x43, 0xC2, 0x3E]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(payload_size as u32).to_le_bytes());

    let h: [u16; 15] = [
        str_tbl.len() as u16,
        index_pool.len() as u16,
        bone_pal.len() as u16,
        uvs.len() as u16,
        vecs.len() as u16,
        colors.len() as u16,
        4, // vertices
        1, // textures
        2, // materials
        1, // batches
        0, // reserved
        1, // aux
        1, // mesh
        2, // nodes
        1, // root
    ];
    for val in h {
        out.extend_from_slice(&val.to_le_bytes());
    }
    out.extend_from_slice(&str_tbl);
    for v in index_pool {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in bone_pal {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for uv in uvs {
        out.extend_from_slice(&uv[0].to_le_bytes());
        out.extend_from_slice(&uv[1].to_le_bytes());
    }
    for v in vecs {
        for c in v {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    for c in colors {
        out.extend_from_slice(&c);
    }
    for vi in 0u16..4 {
        for w in [5 + vi, 2, 4, vi, 1, 1, 1, 0, 0] {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    // texture (4B)
    out.extend_from_slice(&tex_off.to_le_bytes());
    out.extend_from_slice(&FMDL_SENTINEL.to_le_bytes());
    // 2 materials (24B)
    for moff in [mat0_off, mat1_off] {
        for w in [moff, 0, 1, 2, 3, 10] {
            out.extend_from_slice(&w.to_le_bytes());
        }
    }
    // 1 batch (16B)
    for w in [
        0u16,
        FMDL_SENTINEL,
        FMDL_SENTINEL,
        FMDL_SENTINEL,
        0,
        4,
        4,
        1,
    ] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    // aux (10B)
    for _ in 0..5 {
        out.extend_from_slice(&FMDL_SENTINEL.to_le_bytes());
    }
    // mesh group (10B)
    for w in [0u16, 1, mesh_off, 0, 1] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    // 2 nodes (32B): Root -> bone_name
    for w in [root_off, 0, 1, 2, 3, 1, 1, FMDL_SENTINEL] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    for w in [bone_off, 0, 1, 2, 4, FMDL_SENTINEL, 0, 0] {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_fmdl_and_triangulates_strips() {
        let raw = build_synthetic_fmdl("Tra_face_00", "Face");
        let mdl = FmdlModel::parse(&raw).unwrap();
        assert_eq!(mdl.mesh_name, "head");
        assert_eq!(mdl.primary_texture_name(), Some("Tra_face_00"));
        assert_eq!(mdl.bone_palette, vec!["Face"]);
        assert_eq!(mdl.vertices.len(), 4);
        assert_eq!(mdl.batches.len(), 1);
        assert_eq!(mdl.triangle_count(), 2);
        assert_eq!(mdl.nodes.len(), 2);
    }
}
