use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const GMO_MAGIC: &[u8; 16] = b"OMG.00.1PSP\0\0\0\0\0";

pub const GMO_CHUNK_FILE: u16 = 0x0002;
pub const GMO_CHUNK_MODEL: u16 = 0x0003;
pub const GMO_CHUNK_BONE: u16 = 0x0004;
pub const GMO_CHUNK_PART: u16 = 0x0005;
pub const GMO_CHUNK_MESH: u16 = 0x0006;
pub const GMO_CHUNK_ARRAYS: u16 = 0x0007;
pub const GMO_CHUNK_MATERIAL: u16 = 0x0008;
pub const GMO_CHUNK_LAYER: u16 = 0x0009;
pub const GMO_CHUNK_TEXTURE: u16 = 0x000A;
pub const GMO_CHUNK_MOTION: u16 = 0x000B;
pub const GMO_CHUNK_FCURVE: u16 = 0x000C;

pub const GMO_CHUNK_FILE_NAME: u16 = 0x8012;
pub const GMO_CHUNK_FILE_IMAGE: u16 = 0x8013;
pub const GMO_CHUNK_BONE_PARENT: u16 = 0x8041;
pub const GMO_CHUNK_MESH_SET_MATERIAL: u16 = 0x8061;
pub const GMO_CHUNK_MESH_DRAW_ARRAYS: u16 = 0x8066;
pub const GMO_CHUNK_MOTION_FRAME_LOOP: u16 = 0x80B1;
pub const GMO_CHUNK_MOTION_FRAME_RATE: u16 = 0x80B2;
pub const GMO_CHUNK_MOTION_ANIMATE: u16 = 0x80B3;

/// Metadata record for a single chunk in a Sony PSP `OMG.00.1PSP` stream.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GmoChunk {
    pub chunk_type: u16,
    pub is_half: bool,
    pub args_off: u16,
    pub offset: usize,
    pub next_off: u32,
    pub child_off: u32,
    pub data_off: u32,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GmoBone {
    pub name: String,
    pub parent_ref: Option<u32>,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GmoPart {
    pub name: String,
    pub mesh_count: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GmoMesh {
    pub name: String,
    pub material_ref: Option<u32>,
    pub draw_arrays_count: usize,
    pub offset: usize,
}

#[derive(Debug, Clone)]
pub struct GmoTexture {
    pub name: String,
    pub file_name: Option<String>,
    /// Raw embedded texture payload (typically `MIG.00.1PSP` GIM bytes extracted from `FILE_IMAGE` `0x8013`).
    pub image_bytes: Option<Vec<u8>>,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GmoFCurve {
    pub name: String,
    pub data_size: usize,
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct GmoMotion {
    pub name: String,
    pub frame_start: Option<f32>,
    pub frame_end: Option<f32>,
    pub frame_rate: Option<f32>,
    pub animate_count: usize,
    pub fcurves: Vec<GmoFCurve>,
    pub offset: usize,
}

/// Parsed Sony PSP `OMG.00.1PSP` (`.gmo`) 3D model / motion clip.
#[derive(Debug, Clone)]
pub struct GmoFile {
    pub chunk_counts: BTreeMap<u16, usize>,
    pub chunks: Vec<GmoChunk>,
    pub model_name: Option<String>,
    pub bones: Vec<GmoBone>,
    pub parts: Vec<GmoPart>,
    pub meshes: Vec<GmoMesh>,
    pub array_count: usize,
    pub material_count: usize,
    pub layer_count: usize,
    pub textures: Vec<GmoTexture>,
    pub motions: Vec<GmoMotion>,
    pub fcurve_count: usize,
}

impl GmoFile {
    /// Returns true if `data` starts with the `OMG.00.1PSP\0\0\0\0\0` magic header.
    pub fn is_gmo(data: &[u8]) -> bool {
        data.len() >= 16 && &data[0..16] == GMO_MAGIC
    }

    /// Parses a Sony PSP `.gmo` file from raw bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(MotionPortraitError::InvalidFmdl(
                ".gmo buffer shorter than 16 bytes".into(),
            ));
        }
        if &data[0..16] != GMO_MAGIC {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                "expected OMG.00.1PSP magic, got {:02X?}",
                &data[0..16]
            )));
        }

        let mut gmo = Self {
            chunk_counts: BTreeMap::new(),
            chunks: Vec::new(),
            model_name: None,
            bones: Vec::new(),
            parts: Vec::new(),
            meshes: Vec::new(),
            array_count: 0,
            material_count: 0,
            layer_count: 0,
            textures: Vec::new(),
            motions: Vec::new(),
            fcurve_count: 0,
        };

        walk_gmo_range(data, 16, data.len(), &mut gmo, None)?;
        Ok(gmo)
    }

    /// Returns `(texture_name, raw_bytes)` for every texture carrying an embedded `MIG.00.1PSP` image.
    pub fn embedded_gim_images(&self) -> Vec<(&str, &[u8])> {
        self.textures
            .iter()
            .filter_map(|t| {
                let bytes = t.image_bytes.as_deref()?;
                if bytes.len() >= 16 && &bytes[0..11] == b"MIG.00.1PSP" {
                    Some((t.name.as_str(), bytes))
                } else {
                    None
                }
            })
            .collect()
    }

    /// Returns a concise human-readable summary of chunk counts and extracted contents.
    pub fn summary(&self) -> String {
        format!(
            "GMO model={:?} bones={} parts={} meshes={} arrays={} materials={} textures={} (embedded_gims={}) motions={} fcurves={}",
            self.model_name.as_deref().unwrap_or("<unnamed>"),
            self.bones.len(),
            self.parts.len(),
            self.meshes.len(),
            self.array_count,
            self.material_count,
            self.textures.len(),
            self.embedded_gim_images().len(),
            self.motions.len(),
            self.fcurve_count,
        )
    }
}

#[derive(Default)]
struct WalkContext {
    current_bone: Option<usize>,
    current_part: Option<usize>,
    current_mesh: Option<usize>,
    current_texture: Option<usize>,
    current_motion: Option<usize>,
}

fn walk_gmo_range(
    data: &[u8],
    start: usize,
    end: usize,
    gmo: &mut GmoFile,
    parent_ctx: Option<&WalkContext>,
) -> Result<()> {
    let mut pos = start;
    while pos + 8 <= end {
        let chunk_type = u16::from_le_bytes([data[pos], data[pos + 1]]);
        let args_off = u16::from_le_bytes([data[pos + 2], data[pos + 3]]);
        let next_off = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap());

        if chunk_type == 0 && next_off == 0 {
            break;
        }
        let is_half = (chunk_type & 0x8000) != 0;
        let step = next_off as usize;
        if (is_half && step < 8) || (!is_half && step < 16) || pos + step > end {
            return Err(MotionPortraitError::InvalidFmdl(format!(
                ".gmo invalid chunk 0x{chunk_type:04x} next_off=0x{next_off:x} at 0x{pos:x} (end=0x{end:x})"
            )));
        }
        let chunk_end = pos + step;

        *gmo.chunk_counts.entry(chunk_type).or_insert(0) += 1;

        if is_half {
            let payload = &data[pos + 8..chunk_end];
            gmo.chunks.push(GmoChunk {
                chunk_type,
                is_half: true,
                args_off,
                offset: pos,
                next_off,
                child_off: 0,
                data_off: 8,
                name: String::new(),
            });

            if let Some(ctx) = parent_ctx {
                match chunk_type {
                    GMO_CHUNK_BONE_PARENT if payload.len() >= 4 => {
                        if let Some(bi) = ctx.current_bone {
                            gmo.bones[bi].parent_ref =
                                Some(u32::from_le_bytes(payload[0..4].try_into().unwrap()));
                        }
                    }
                    GMO_CHUNK_MESH_SET_MATERIAL if payload.len() >= 4 => {
                        if let Some(mi) = ctx.current_mesh {
                            gmo.meshes[mi].material_ref =
                                Some(u32::from_le_bytes(payload[0..4].try_into().unwrap()));
                        }
                    }
                    GMO_CHUNK_MESH_DRAW_ARRAYS => {
                        if let Some(mi) = ctx.current_mesh {
                            gmo.meshes[mi].draw_arrays_count += 1;
                        }
                    }
                    GMO_CHUNK_FILE_NAME => {
                        if let Some(ti) = ctx.current_texture {
                            gmo.textures[ti].file_name = Some(cstr_ascii(payload));
                        }
                    }
                    GMO_CHUNK_FILE_IMAGE => {
                        if let Some(ti) = ctx.current_texture {
                            gmo.textures[ti].image_bytes = Some(extract_file_image(payload));
                        }
                    }
                    GMO_CHUNK_MOTION_FRAME_LOOP if payload.len() >= 8 => {
                        if let Some(moi) = ctx.current_motion {
                            gmo.motions[moi].frame_start =
                                Some(f32::from_le_bytes(payload[0..4].try_into().unwrap()));
                            gmo.motions[moi].frame_end =
                                Some(f32::from_le_bytes(payload[4..8].try_into().unwrap()));
                        }
                    }
                    GMO_CHUNK_MOTION_FRAME_RATE if payload.len() >= 4 => {
                        if let Some(moi) = ctx.current_motion {
                            gmo.motions[moi].frame_rate =
                                Some(f32::from_le_bytes(payload[0..4].try_into().unwrap()));
                        }
                    }
                    GMO_CHUNK_MOTION_ANIMATE => {
                        if let Some(moi) = ctx.current_motion {
                            gmo.motions[moi].animate_count += 1;
                        }
                    }
                    _ => {}
                }
            }
        } else {
            let child_off = u32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap());
            let data_off = u32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap());
            let name_end = (pos + (args_off as usize)).min(chunk_end);
            let name = if args_off > 16 && pos + 16 <= name_end {
                cstr_ascii(&data[pos + 16..name_end])
            } else {
                String::new()
            };

            gmo.chunks.push(GmoChunk {
                chunk_type,
                is_half: false,
                args_off,
                offset: pos,
                next_off,
                child_off,
                data_off,
                name: name.clone(),
            });

            let mut ctx = WalkContext {
                current_bone: parent_ctx.and_then(|c| c.current_bone),
                current_part: parent_ctx.and_then(|c| c.current_part),
                current_mesh: parent_ctx.and_then(|c| c.current_mesh),
                current_texture: parent_ctx.and_then(|c| c.current_texture),
                current_motion: parent_ctx.and_then(|c| c.current_motion),
            };

            match chunk_type {
                GMO_CHUNK_MODEL => {
                    if gmo.model_name.is_none() && !name.is_empty() {
                        gmo.model_name = Some(name);
                    }
                }
                GMO_CHUNK_BONE => {
                    let idx = gmo.bones.len();
                    gmo.bones.push(GmoBone {
                        name,
                        parent_ref: None,
                        offset: pos,
                    });
                    ctx.current_bone = Some(idx);
                }
                GMO_CHUNK_PART => {
                    let idx = gmo.parts.len();
                    gmo.parts.push(GmoPart {
                        name,
                        mesh_count: 0,
                        offset: pos,
                    });
                    ctx.current_part = Some(idx);
                }
                GMO_CHUNK_MESH => {
                    let idx = gmo.meshes.len();
                    if let Some(pi) = ctx.current_part {
                        gmo.parts[pi].mesh_count += 1;
                    }
                    gmo.meshes.push(GmoMesh {
                        name,
                        material_ref: None,
                        draw_arrays_count: 0,
                        offset: pos,
                    });
                    ctx.current_mesh = Some(idx);
                }
                GMO_CHUNK_ARRAYS => {
                    gmo.array_count += 1;
                }
                GMO_CHUNK_MATERIAL => {
                    gmo.material_count += 1;
                }
                GMO_CHUNK_LAYER => {
                    gmo.layer_count += 1;
                }
                GMO_CHUNK_TEXTURE => {
                    let idx = gmo.textures.len();
                    gmo.textures.push(GmoTexture {
                        name,
                        file_name: None,
                        image_bytes: None,
                        offset: pos,
                    });
                    ctx.current_texture = Some(idx);
                }
                GMO_CHUNK_MOTION => {
                    let idx = gmo.motions.len();
                    gmo.motions.push(GmoMotion {
                        name,
                        frame_start: None,
                        frame_end: None,
                        frame_rate: None,
                        animate_count: 0,
                        fcurves: Vec::new(),
                        offset: pos,
                    });
                    ctx.current_motion = Some(idx);
                }
                GMO_CHUNK_FCURVE => {
                    gmo.fcurve_count += 1;
                    let data_start = pos.saturating_add(data_off as usize).min(chunk_end);
                    let fc = GmoFCurve {
                        name,
                        data_size: chunk_end.saturating_sub(data_start),
                        offset: pos,
                    };
                    if let Some(moi) = ctx.current_motion {
                        gmo.motions[moi].fcurves.push(fc);
                    }
                }
                _ => {}
            }

            let c_off = child_off as usize;
            if c_off >= 16 && pos + c_off < chunk_end {
                walk_gmo_range(data, pos + c_off, chunk_end, gmo, Some(&ctx))?;
            }
        }

        pos = chunk_end;
    }
    Ok(())
}

fn extract_file_image(payload: &[u8]) -> Vec<u8> {
    if payload.len() >= 4 {
        let declared = u32::from_le_bytes(payload[0..4].try_into().unwrap()) as usize;
        if payload.len() >= 4 + 11 && &payload[4..15] == b"MIG.00.1PSP" {
            let end = (4 + declared).min(payload.len());
            return payload[4..end].to_vec();
        }
    }
    payload.to_vec()
}

fn cstr_ascii(bytes: &[u8]) -> String {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

fn make_half_chunk(chunk_type: u16, payload: &[u8]) -> Vec<u8> {
    let pad = (4 - (payload.len() % 4)) % 4;
    let total = 8 + payload.len() + pad;
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&chunk_type.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(payload);
    out.resize(total, 0);
    out
}

fn make_full_chunk(chunk_type: u16, name: &str, children: &[u8], data: &[u8]) -> Vec<u8> {
    let mut name_bytes = if name.is_empty() {
        Vec::new()
    } else {
        let mut v = name.as_bytes().to_vec();
        v.push(0);
        let pad = (4 - (v.len() % 4)) % 4;
        v.resize(v.len() + pad, 0);
        v
    };
    let args_off = 16 + name_bytes.len();
    let child_off = args_off;
    let data_off = child_off + children.len();
    let total = data_off + data.len();

    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(&chunk_type.to_le_bytes());
    out.extend_from_slice(&(args_off as u16).to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(child_off as u32).to_le_bytes());
    out.extend_from_slice(&(data_off as u32).to_le_bytes());
    out.append(&mut name_bytes);
    out.extend_from_slice(children);
    out.extend_from_slice(data);
    out
}

/// Builds a synthetic Sony PSP `OMG.00.1PSP` `.gmo` file for ROM-free unit tests.
pub fn build_synthetic_gmo(
    model_name: &str,
    bone_names: &[&str],
    texture_name: &str,
    embedded_gim: Option<&[u8]>,
    motion_name: Option<&str>,
) -> Vec<u8> {
    let mut model_children = Vec::new();
    for (i, bname) in bone_names.iter().enumerate() {
        let mut bchildren = Vec::new();
        if i > 0 {
            bchildren.extend_from_slice(&make_half_chunk(
                GMO_CHUNK_BONE_PARENT,
                &((0x0004_1000u32 + (i - 1) as u32).to_le_bytes()),
            ));
        }
        model_children.extend_from_slice(&make_full_chunk(GMO_CHUNK_BONE, bname, &bchildren, &[]));
    }

    let mesh_children = make_half_chunk(GMO_CHUNK_MESH_SET_MATERIAL, &0x0008_2000u32.to_le_bytes());
    let mesh = make_full_chunk(GMO_CHUNK_MESH, "mesh-0", &mesh_children, &[]);
    model_children.extend_from_slice(&make_full_chunk(GMO_CHUNK_PART, "body", &mesh, &[]));
    model_children.extend_from_slice(&make_full_chunk(
        GMO_CHUNK_ARRAYS,
        "arrays-0",
        &[],
        &[0; 16],
    ));
    model_children.extend_from_slice(&make_full_chunk(GMO_CHUNK_MATERIAL, "mat-0", &[], &[]));

    let mut tex_children = make_half_chunk(GMO_CHUNK_FILE_NAME, b"tex.gim\0");
    if let Some(gim) = embedded_gim {
        let mut img_payload = Vec::with_capacity(4 + gim.len());
        img_payload.extend_from_slice(&(gim.len() as u32).to_le_bytes());
        img_payload.extend_from_slice(gim);
        tex_children.extend_from_slice(&make_half_chunk(GMO_CHUNK_FILE_IMAGE, &img_payload));
    }
    model_children.extend_from_slice(&make_full_chunk(
        GMO_CHUNK_TEXTURE,
        texture_name,
        &tex_children,
        &[],
    ));

    if let Some(mname) = motion_name {
        let mut mot_children = Vec::new();
        let mut loop_payload = [0u8; 8];
        loop_payload[0..4].copy_from_slice(&1.0f32.to_le_bytes());
        loop_payload[4..8].copy_from_slice(&60.0f32.to_le_bytes());
        mot_children
            .extend_from_slice(&make_half_chunk(GMO_CHUNK_MOTION_FRAME_LOOP, &loop_payload));
        mot_children.extend_from_slice(&make_half_chunk(
            GMO_CHUNK_MOTION_FRAME_RATE,
            &30.0f32.to_le_bytes(),
        ));
        mot_children.extend_from_slice(&make_half_chunk(GMO_CHUNK_MOTION_ANIMATE, &[0; 12]));
        mot_children.extend_from_slice(&make_full_chunk(
            GMO_CHUNK_FCURVE,
            "fcurve-0",
            &[],
            &[0; 16],
        ));
        model_children.extend_from_slice(&make_full_chunk(
            GMO_CHUNK_MOTION,
            mname,
            &mot_children,
            &[],
        ));
    }

    let model = make_full_chunk(GMO_CHUNK_MODEL, model_name, &model_children, &[]);
    let file_chunk = make_full_chunk(GMO_CHUNK_FILE, "", &model, &[]);

    let mut out = Vec::with_capacity(16 + file_chunk.len());
    out.extend_from_slice(GMO_MAGIC);
    out.extend_from_slice(&file_chunk);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_gmo_with_embedded_gim_and_motion() {
        let fake_gim = b"MIG.00.1PSP\0\0\0\0\0FAKE";
        let raw = build_synthetic_gmo(
            "model-0",
            &["root", "head"],
            "file0",
            Some(fake_gim),
            Some("Take 001"),
        );
        assert!(GmoFile::is_gmo(&raw));

        let gmo = GmoFile::parse(&raw).unwrap();
        assert_eq!(gmo.model_name.as_deref(), Some("model-0"));
        assert_eq!(gmo.bones.len(), 2);
        assert_eq!(gmo.bones[0].name, "root");
        assert_eq!(gmo.bones[1].name, "head");
        assert!(gmo.bones[1].parent_ref.is_some());
        assert_eq!(gmo.parts.len(), 1);
        assert_eq!(gmo.parts[0].mesh_count, 1);
        assert_eq!(gmo.meshes.len(), 1);
        assert_eq!(gmo.array_count, 1);
        assert_eq!(gmo.material_count, 1);
        assert_eq!(gmo.textures.len(), 1);
        assert_eq!(gmo.textures[0].file_name.as_deref(), Some("tex.gim"));
        assert_eq!(
            gmo.embedded_gim_images(),
            vec![("file0", fake_gim.as_slice())]
        );
        assert_eq!(gmo.motions.len(), 1);
        assert_eq!(gmo.motions[0].name, "Take 001");
        assert_eq!(gmo.motions[0].frame_rate, Some(30.0));
        assert_eq!(gmo.motions[0].fcurves.len(), 1);
        assert_eq!(gmo.fcurve_count, 1);
    }

    #[test]
    fn rejects_bad_magic() {
        let err = GmoFile::parse(b"NOT_A_GMO_HEADER_1234").unwrap_err();
        assert!(err.to_string().contains("OMG.00.1PSP"));
    }
}
