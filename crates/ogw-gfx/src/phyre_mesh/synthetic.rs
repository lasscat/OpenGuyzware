//! Synthetic `PHYR` (`GCM\0`) mesh builder for ROM-free unit tests.

use crate::phyre_common::INSTANCE_LIST_HEADER_SIZE;
use crate::phyre_tex::{PHYR_HEADER_MIN_SIZE, PHYR_MAGIC, PHYR_PLATFORM_GCM};

use super::decode::{DATA_BLOCK_GCM_MIN_SIZE, MESH_SEGMENT_MIN_SIZE};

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
