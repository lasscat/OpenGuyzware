use std::collections::HashMap;

use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const FSKL_MAGIC: &[u8; 4] = b"FSKL";

/// Single bone in a Guyzware `.fskl` hierarchical skeleton.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FsklBone {
    pub index: usize,
    pub name: String,
    pub flags: u16,
    /// Local 3×3 orthonormal basis columns `[x_axis, y_axis, z_axis]`.
    pub basis: [[f32; 3]; 3],
    /// Local bind-pose translation relative to parent bone.
    pub position: [f32; 3],
    pub parent: Option<usize>,
    pub first_child: Option<usize>,
    pub next_sibling: Option<usize>,
    /// Auxiliary IK / aim bone indices (`None` when `0xFF`).
    pub constraint_bones: [Option<usize>; 4],
}

/// 13-byte IK / aim constraint chain entry in `.fskl`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct FsklIkChain {
    pub bones: [Option<usize>; 4],
    pub lengths: [f32; 2],
    pub flags: u8,
}

/// Parsed `.fskl` hierarchical skeleton (`BASIC.fskl`, 158 bones, 31 IK chains).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FsklSkeleton {
    pub version_bytes: [u8; 4],
    pub crc32: u32,
    pub bones: Vec<FsklBone>,
    pub vec3_pool: Vec<[f32; 3]>,
    pub ik_chains: Vec<FsklIkChain>,
    pub root_refs: Vec<[u8; 2]>,
    #[serde(skip)]
    name_to_index: HashMap<String, usize>,
}

impl FsklSkeleton {
    /// Parses a raw or gzipped `.fskl` binary skeleton.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 25 {
            return Err(MotionPortraitError::InvalidFskl(format!(
                "file too short ({} bytes, need >= 25)",
                data.len()
            )));
        }
        if &data[0..4] != FSKL_MAGIC {
            return Err(MotionPortraitError::InvalidFskl(format!(
                "invalid magic {:?}",
                &data[0..4]
            )));
        }

        let version_bytes: [u8; 4] = data[4..8].try_into().unwrap();
        let crc32 = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let str_table_len = u16::from_le_bytes(data[16..18].try_into().unwrap()) as usize;
        let bone_count = data[18] as usize;
        let vec3_count = data[19] as usize;
        let _reserved0 = data[20];
        let ik_count = data[21] as usize;
        let root_ref_count = data[22] as usize;

        let payload_end = 25 + payload_size;
        let trailing = data.len().checked_sub(payload_end).ok_or_else(|| {
            MotionPortraitError::InvalidFskl(format!(
                "payload_size mismatch: header declares {payload_size}, actual {}",
                data.len().saturating_sub(25)
            ))
        })?;
        // Embedded FSKL blobs inside Gen 2.0b `.funi` bundles carry 0..=3 trailing zero padding bytes.
        if trailing > 3 || !data[payload_end..].iter().all(|&b| b == 0) {
            return Err(MotionPortraitError::InvalidFskl(format!(
                "payload_size mismatch: header declares {payload_size}, actual {}",
                data.len() - 25
            )));
        }

        let expected_len = 25
            + str_table_len
            + bone_count * 21
            + vec3_count * 12
            + ik_count * 13
            + root_ref_count * 2;
        if expected_len != payload_end {
            return Err(MotionPortraitError::InvalidFskl(format!(
                "section length sum {expected_len} != payload end {payload_end}"
            )));
        }

        let str_table = &data[25..25 + str_table_len];
        let bones_off = 25 + str_table_len;
        let vecs_off = bones_off + bone_count * 21;
        let ik_off = vecs_off + vec3_count * 12;
        let refs_off = ik_off + ik_count * 13;

        let mut vec3_pool = Vec::with_capacity(vec3_count);
        for i in 0..vec3_count {
            let base = vecs_off + i * 12;
            vec3_pool.push([
                f32::from_le_bytes(data[base..base + 4].try_into().unwrap()),
                f32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap()),
                f32::from_le_bytes(data[base + 8..base + 12].try_into().unwrap()),
            ]);
        }

        let read_vec3 = |idx: u16, field: &str| -> Result<[f32; 3]> {
            vec3_pool.get(idx as usize).copied().ok_or_else(|| {
                MotionPortraitError::InvalidFskl(format!(
                    "{field} vec3 index {idx} out of range ({vec3_count})"
                ))
            })
        };

        let opt_bone = |b: u8| -> Option<usize> {
            if b == 0xFF {
                None
            } else {
                Some(b as usize)
            }
        };

        let mut bones = Vec::with_capacity(bone_count);
        let mut name_to_index = HashMap::with_capacity(bone_count);
        for i in 0..bone_count {
            let base = bones_off + i * 21;
            let name_off = u16::from_le_bytes(data[base..base + 2].try_into().unwrap()) as usize;
            let flags = u16::from_le_bytes(data[base + 2..base + 4].try_into().unwrap());
            let _unk4 = u16::from_le_bytes(data[base + 4..base + 6].try_into().unwrap());
            let ax_idx = u16::from_le_bytes(data[base + 6..base + 8].try_into().unwrap());
            let ay_idx = u16::from_le_bytes(data[base + 8..base + 10].try_into().unwrap());
            let az_idx = u16::from_le_bytes(data[base + 10..base + 12].try_into().unwrap());
            let pos_idx = u16::from_le_bytes(data[base + 12..base + 14].try_into().unwrap());
            let sibling = opt_bone(data[base + 14]);
            let parent = opt_bone(data[base + 15]);
            let child = opt_bone(data[base + 16]);
            let constraints = [
                opt_bone(data[base + 17]),
                opt_bone(data[base + 18]),
                opt_bone(data[base + 19]),
                opt_bone(data[base + 20]),
            ];

            let name = read_cstr(str_table, name_off)?;
            name_to_index.insert(name.clone(), i);
            bones.push(FsklBone {
                index: i,
                name,
                flags,
                basis: [
                    read_vec3(ax_idx, "axis_x")?,
                    read_vec3(ay_idx, "axis_y")?,
                    read_vec3(az_idx, "axis_z")?,
                ],
                position: read_vec3(pos_idx, "position")?,
                parent,
                first_child: child,
                next_sibling: sibling,
                constraint_bones: constraints,
            });
        }

        let mut ik_chains = Vec::with_capacity(ik_count);
        for i in 0..ik_count {
            let base = ik_off + i * 13;
            let b = [
                opt_bone(data[base]),
                opt_bone(data[base + 1]),
                opt_bone(data[base + 2]),
                opt_bone(data[base + 3]),
            ];
            let l0 = f32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap());
            let l1 = f32::from_le_bytes(data[base + 8..base + 12].try_into().unwrap());
            let flags = data[base + 12];
            ik_chains.push(FsklIkChain {
                bones: b,
                lengths: [l0, l1],
                flags,
            });
        }

        let mut root_refs = Vec::with_capacity(root_ref_count);
        for i in 0..root_ref_count {
            let base = refs_off + i * 2;
            root_refs.push([data[base], data[base + 1]]);
        }

        Ok(Self {
            version_bytes,
            crc32,
            bones,
            vec3_pool,
            ik_chains,
            root_refs,
            name_to_index,
        })
    }

    pub fn find_bone(&self, name: &str) -> Option<usize> {
        self.name_to_index.get(name).copied().or_else(|| {
            self.bones
                .iter()
                .position(|b| b.name.eq_ignore_ascii_case(name))
        })
    }

    /// Returns a topological bone evaluation order (every parent appears before its children).
    pub fn topological_order(&self) -> Vec<usize> {
        let n = self.bones.len();
        let mut visited = vec![false; n];
        let mut order = Vec::with_capacity(n);

        fn visit(idx: usize, bones: &[FsklBone], visited: &mut [bool], order: &mut Vec<usize>) {
            if idx >= bones.len() || visited[idx] {
                return;
            }
            visited[idx] = true;
            if let Some(p) = bones[idx].parent {
                visit(p, bones, visited, order);
            }
            order.push(idx);
        }

        for i in 0..n {
            visit(i, &self.bones, &mut visited, &mut order);
        }
        order
    }
}

fn read_cstr(pool: &[u8], offset: usize) -> Result<String> {
    if offset >= pool.len() {
        return Err(MotionPortraitError::InvalidFskl(format!(
            "string offset 0x{offset:x} out of bounds ({})",
            pool.len()
        )));
    }
    let slice = &pool[offset..];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Ok(String::from_utf8_lossy(&slice[..end]).into_owned())
}

/// Builds a compact valid synthetic `.fskl` skeleton for unit testing.
pub fn build_synthetic_fskl() -> Vec<u8> {
    let names = ["Root", "Skeleton", "Core", "Neck", "Face"];
    let mut str_tbl = Vec::new();
    let mut name_offs = Vec::new();
    for n in names {
        name_offs.push(str_tbl.len() as u16);
        str_tbl.extend_from_slice(n.as_bytes());
        str_tbl.push(0);
    }

    let vecs: [[f32; 3]; 6] = [
        [1.0, 0.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0],
        [0.0, 0.75, 0.0],
        [0.0, 0.45, 0.0],
    ];

    // (name_idx, pos_idx, sibling, parent, child)
    let bone_defs: [(usize, u16, u8, u8, u8); 5] = [
        (0, 3, 0xFF, 0xFF, 1), // Root
        (1, 4, 0xFF, 0, 2),    // Skeleton @ (0, 0.75, 0)
        (2, 3, 0xFF, 1, 3),    // Core
        (3, 5, 0xFF, 2, 4),    // Neck @ (0, 0.45, 0)
        (4, 3, 0xFF, 3, 0xFF), // Face
    ];

    let payload_size = str_tbl.len() + bone_defs.len() * 21 + vecs.len() * 12 + 2;
    let mut out = Vec::with_capacity(25 + payload_size);
    out.extend_from_slice(FSKL_MAGIC);
    out.extend_from_slice(&[0x21, 0x03, 0x08, 0x20]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(payload_size as u32).to_le_bytes());
    out.extend_from_slice(&(str_tbl.len() as u16).to_le_bytes());
    out.push(bone_defs.len() as u8);
    out.push(vecs.len() as u8);
    out.push(0); // reserved
    out.push(0); // ik_count
    out.push(1); // root_ref_count
    out.push(0);
    out.push(0);
    out.extend_from_slice(&str_tbl);

    for (ni, pidx, sib, par, chd) in bone_defs {
        out.extend_from_slice(&name_offs[ni].to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // reserved
        out.extend_from_slice(&0u16.to_le_bytes()); // axis_x
        out.extend_from_slice(&1u16.to_le_bytes()); // axis_y
        out.extend_from_slice(&2u16.to_le_bytes()); // axis_z
        out.extend_from_slice(&pidx.to_le_bytes()); // pos
        out.push(sib);
        out.push(par);
        out.push(chd);
        out.extend_from_slice(&[0xFF; 4]);
    }

    for v in vecs {
        for c in v {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out.extend_from_slice(&[2, 0xFF]); // root_ref
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_fskl_and_computes_topological_order() {
        let raw = build_synthetic_fskl();
        let skl = FsklSkeleton::parse(&raw).unwrap();
        assert_eq!(skl.bones.len(), 5);
        assert_eq!(skl.find_bone("Face"), Some(4));
        assert_eq!(skl.bones[1].position, [0.0, 0.75, 0.0]);
        assert_eq!(skl.bones[4].parent, Some(3));
        assert_eq!(skl.topological_order(), vec![0, 1, 2, 3, 4]);
    }
}
