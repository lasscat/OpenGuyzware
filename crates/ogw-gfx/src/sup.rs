use serde::{Deserialize, Serialize};

use crate::gim::{decode_gim, DecodedGim, GfxError, Result, GIM_MAGIC};

/// Canvas bounding rectangle inside a *Toaru Ensemble* `.sup` stand-up sprite.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupRect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Overlay sub-rectangle (`type=3`) inside a `.sup` sprite (e.g. eye/mouth regions).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupSubRect {
    pub id: i32,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

/// Single frame entry (`type=7`) inside a `.sup` animation track part.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupAnimFrame {
    pub param: u32,
    pub src_x: i32,
    pub src_y: i32,
}

/// Part sequence (`type=6`) inside a named `.sup` animation track.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupAnimPart {
    pub part_id: u32,
    pub frames: Vec<SupAnimFrame>,
}

/// Named `.sup` animation track (`type=4` e.g. `"speak"`, `"close"`, or `type=5` e.g. `"eye"`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SupAnimTrack {
    pub chunk_type: u32,
    pub name: String,
    pub param: Option<u32>,
    pub parts: Vec<SupAnimPart>,
}

/// Parsed *Toaru Ensemble* `.sup` TLV stand-up sprite wrapper.
#[derive(Debug, Clone)]
pub struct SupSprite {
    pub total_size: u32,
    pub scale: f32,
    pub tex_chunk_size: u32,
    pub gim_bytes: Vec<u8>,
    pub canvas_rect: Option<SupRect>,
    pub origin_x: i32,
    pub origin_y: i32,
    pub sub_rects: Vec<SupSubRect>,
    pub anim_tracks: Vec<SupAnimTrack>,
}

impl SupSprite {
    /// Parses a `.sup` sprite container from raw bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 20 {
            return Err(GfxError::InvalidGim(
                ".sup buffer shorter than 20 bytes".into(),
            ));
        }
        let header_type = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let total_size = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let scale = f32::from_le_bytes(data[8..12].try_into().unwrap());
        let tex_type = u32::from_le_bytes(data[12..16].try_into().unwrap());
        let tex_chunk_size = u32::from_le_bytes(data[16..20].try_into().unwrap());

        if header_type != 0 {
            return Err(GfxError::InvalidGim(format!(
                ".sup expected header type 0, got {header_type}"
            )));
        }
        if tex_type != 1 {
            return Err(GfxError::InvalidGim(format!(
                ".sup expected texture chunk type 1, got {tex_type}"
            )));
        }
        if tex_chunk_size < 8 {
            return Err(GfxError::InvalidGim(format!(
                ".sup invalid texture chunk size {tex_chunk_size}"
            )));
        }
        let tex_end = 12usize
            .checked_add(tex_chunk_size as usize)
            .ok_or_else(|| GfxError::InvalidGim(".sup tex_chunk_size overflow".into()))?;
        if tex_end > data.len() {
            return Err(GfxError::InvalidGim(format!(
                ".sup texture chunk end 0x{tex_end:x} exceeds buffer len 0x{:x}",
                data.len()
            )));
        }
        let gim_slice = &data[20..tex_end];
        if gim_slice.len() < 16 || &gim_slice[0..11] != GIM_MAGIC {
            return Err(GfxError::InvalidGim(
                ".sup texture chunk does not start with MIG.00.1PSP".into(),
            ));
        }

        let mut canvas_rect = None;
        let mut origin_x = 0;
        let mut origin_y = 0;
        let mut sub_rects = Vec::new();
        let mut anim_tracks = Vec::new();

        let mut pos = tex_end;
        let parse_end = data.len().min(total_size.max(tex_end as u32) as usize);
        while pos + 8 <= parse_end {
            let chunk_type = u32::from_le_bytes(data[pos..pos + 4].try_into().unwrap());
            let chunk_size =
                u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
            if chunk_size < 8 || pos + chunk_size > data.len() {
                return Err(GfxError::InvalidGim(format!(
                    ".sup invalid TLV chunk (type={chunk_type}, size={chunk_size}) at 0x{pos:x}"
                )));
            }
            let chunk_end = pos + chunk_size;

            match chunk_type {
                0 | 2 => {
                    if chunk_size >= 24 {
                        canvas_rect = Some(SupRect {
                            x: i32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap()),
                            y: i32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap()),
                            w: i32::from_le_bytes(data[pos + 16..pos + 20].try_into().unwrap()),
                            h: i32::from_le_bytes(data[pos + 20..pos + 24].try_into().unwrap()),
                        });
                    }
                    if chunk_size >= 32 {
                        origin_x = i32::from_le_bytes(data[pos + 24..pos + 28].try_into().unwrap());
                        origin_y = i32::from_le_bytes(data[pos + 28..pos + 32].try_into().unwrap());
                        // Nested type=3 sub-rects
                        let mut sp = pos + 32;
                        while sp + 8 <= chunk_end {
                            let sct = u32::from_le_bytes(data[sp..sp + 4].try_into().unwrap());
                            let scsz = u32::from_le_bytes(data[sp + 4..sp + 8].try_into().unwrap())
                                as usize;
                            if scsz < 8 || sp + scsz > chunk_end {
                                break;
                            }
                            if sct == 3 && scsz >= 28 {
                                sub_rects.push(parse_sub_rect(&data[sp + 8..sp + 28]));
                            }
                            sp += scsz;
                        }
                    }
                }
                3 => {
                    if chunk_size >= 28 {
                        sub_rects.push(parse_sub_rect(&data[pos + 8..pos + 28]));
                    }
                }
                4 | 5 => {
                    if chunk_size < 40 {
                        return Err(GfxError::InvalidGim(format!(
                            ".sup animation chunk type={chunk_type} too small ({chunk_size})"
                        )));
                    }
                    let raw_name = &data[pos + 8..pos + 40];
                    let trimmed = raw_name
                        .iter()
                        .take_while(|&&b| b != 0xFE && b != 0x00)
                        .copied()
                        .collect::<Vec<u8>>();
                    let name = String::from_utf8_lossy(&trimmed).into_owned();

                    let mut sp = pos + 40;
                    let param = if chunk_type == 5 && sp + 4 <= chunk_end {
                        let v = u32::from_le_bytes(data[sp..sp + 4].try_into().unwrap());
                        sp += 4;
                        Some(v)
                    } else {
                        None
                    };

                    let mut parts = Vec::new();
                    while sp + 8 <= chunk_end {
                        let sct = u32::from_le_bytes(data[sp..sp + 4].try_into().unwrap());
                        let scsz =
                            u32::from_le_bytes(data[sp + 4..sp + 8].try_into().unwrap()) as usize;
                        if scsz < 8 || sp + scsz > chunk_end {
                            break;
                        }
                        if sct == 6 && scsz >= 12 {
                            let part_id =
                                u32::from_le_bytes(data[sp + 8..sp + 12].try_into().unwrap());
                            let mut frames = Vec::new();
                            let mut fp = sp + 12;
                            while fp + 20 <= sp + scsz {
                                let ft = u32::from_le_bytes(data[fp..fp + 4].try_into().unwrap());
                                let fsz =
                                    u32::from_le_bytes(data[fp + 4..fp + 8].try_into().unwrap())
                                        as usize;
                                if fsz < 8 || fp + fsz > sp + scsz {
                                    break;
                                }
                                if ft == 7 && fsz >= 20 {
                                    frames.push(SupAnimFrame {
                                        param: u32::from_le_bytes(
                                            data[fp + 8..fp + 12].try_into().unwrap(),
                                        ),
                                        src_x: i32::from_le_bytes(
                                            data[fp + 12..fp + 16].try_into().unwrap(),
                                        ),
                                        src_y: i32::from_le_bytes(
                                            data[fp + 16..fp + 20].try_into().unwrap(),
                                        ),
                                    });
                                }
                                fp += fsz;
                            }
                            parts.push(SupAnimPart { part_id, frames });
                        }
                        sp += scsz;
                    }

                    anim_tracks.push(SupAnimTrack {
                        chunk_type,
                        name,
                        param,
                        parts,
                    });
                }
                _ => {}
            }

            pos = chunk_end;
        }

        Ok(Self {
            total_size,
            scale,
            tex_chunk_size,
            gim_bytes: gim_slice.to_vec(),
            canvas_rect,
            origin_x,
            origin_y,
            sub_rects,
            anim_tracks,
        })
    }

    /// Decodes the wrapped `MIG.00.1PSP` GIM texture.
    pub fn decode_rgba(&self) -> Result<DecodedGim> {
        decode_gim(&self.gim_bytes)
    }

    /// Looks up a named animation track (e.g. `"eye"`, `"speak"`, `"close"`).
    pub fn find_track(&self, name: &str) -> Option<&SupAnimTrack> {
        self.anim_tracks.iter().find(|t| t.name == name)
    }
}

fn parse_sub_rect(bytes: &[u8]) -> SupSubRect {
    SupSubRect {
        id: i32::from_le_bytes(bytes[0..4].try_into().unwrap()),
        x: i32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        y: i32::from_le_bytes(bytes[8..12].try_into().unwrap()),
        w: i32::from_le_bytes(bytes[12..16].try_into().unwrap()),
        h: i32::from_le_bytes(bytes[16..20].try_into().unwrap()),
    }
}

/// Parsed *Toaru Ensemble* `.sbd` scrollable timeline strip.
#[derive(Debug, Clone)]
pub struct SbdStrip {
    pub gim_hdr_off: u32,
    pub anchors: Vec<i32>,
    pub tex_chunk_type: u32,
    pub tex_total_size: u32,
    pub tex_gim_size: u32,
    pub gim_bytes: Vec<u8>,
}

impl SbdStrip {
    /// Parses a `.sbd` strip from raw bytes.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 12 {
            return Err(GfxError::InvalidGim(
                ".sbd buffer shorter than 12 bytes".into(),
            ));
        }
        let header_type = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let gim_hdr_off = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;

        if header_type != 0 {
            return Err(GfxError::InvalidGim(format!(
                ".sbd expected header type 0, got {header_type}"
            )));
        }
        let anchors_end = 12usize
            .checked_add(
                count
                    .checked_mul(4)
                    .ok_or_else(|| GfxError::InvalidGim(".sbd anchor count overflow".into()))?,
            )
            .ok_or_else(|| GfxError::InvalidGim(".sbd anchor count overflow".into()))?;
        let hdr_off = gim_hdr_off as usize;
        if anchors_end > hdr_off || hdr_off + 16 > data.len() {
            return Err(GfxError::InvalidGim(format!(
                ".sbd header offset 0x{hdr_off:x} invalid (anchors_end=0x{anchors_end:x}, len=0x{:x})",
                data.len()
            )));
        }

        let mut anchors = Vec::with_capacity(count);
        for i in 0..count {
            let o = 12 + i * 4;
            anchors.push(i32::from_le_bytes(data[o..o + 4].try_into().unwrap()));
        }

        let tex_chunk_type = u32::from_le_bytes(data[hdr_off..hdr_off + 4].try_into().unwrap());
        let tex_total_size = u32::from_le_bytes(data[hdr_off + 4..hdr_off + 8].try_into().unwrap());
        let tex_gim_size = u32::from_le_bytes(data[hdr_off + 8..hdr_off + 12].try_into().unwrap());
        let gim_start = hdr_off + 16;
        let gim_end = gim_start
            .checked_add(tex_gim_size as usize)
            .unwrap_or(data.len())
            .min(data.len());
        let gim_slice = &data[gim_start..gim_end];
        if gim_slice.len() < 16 || &gim_slice[0..11] != GIM_MAGIC {
            return Err(GfxError::InvalidGim(
                ".sbd payload does not start with MIG.00.1PSP".into(),
            ));
        }

        Ok(Self {
            gim_hdr_off,
            anchors,
            tex_chunk_type,
            tex_total_size,
            tex_gim_size,
            gim_bytes: gim_slice.to_vec(),
        })
    }

    /// Decodes the embedded tall `MIG.00.1PSP` strip texture.
    pub fn decode_rgba(&self) -> Result<DecodedGim> {
        decode_gim(&self.gim_bytes)
    }
}

/// Builds a synthetic `.sup` sprite bundle for ROM-free unit tests.
pub fn build_synthetic_sup(
    scale: f32,
    gim_bytes: &[u8],
    canvas: SupRect,
    sub_rects: &[SupSubRect],
    tracks: &[SupAnimTrack],
) -> Vec<u8> {
    let mut tail = Vec::new();
    let t2_size = 32 + sub_rects.len() * 28;
    tail.extend_from_slice(&2u32.to_le_bytes());
    tail.extend_from_slice(&(t2_size as u32).to_le_bytes());
    tail.extend_from_slice(&canvas.x.to_le_bytes());
    tail.extend_from_slice(&canvas.y.to_le_bytes());
    tail.extend_from_slice(&canvas.w.to_le_bytes());
    tail.extend_from_slice(&canvas.h.to_le_bytes());
    tail.extend_from_slice(&(canvas.w / 2).to_le_bytes());
    tail.extend_from_slice(&canvas.h.to_le_bytes());
    for sr in sub_rects {
        tail.extend_from_slice(&3u32.to_le_bytes());
        tail.extend_from_slice(&28u32.to_le_bytes());
        tail.extend_from_slice(&sr.id.to_le_bytes());
        tail.extend_from_slice(&sr.x.to_le_bytes());
        tail.extend_from_slice(&sr.y.to_le_bytes());
        tail.extend_from_slice(&sr.w.to_le_bytes());
        tail.extend_from_slice(&sr.h.to_le_bytes());
    }
    for tr in tracks {
        let mut tbody = Vec::new();
        let mut name_buf = [0xFEu8; 32];
        let nb = tr.name.as_bytes();
        let nlen = nb.len().min(32);
        name_buf[..nlen].copy_from_slice(&nb[..nlen]);
        tbody.extend_from_slice(&name_buf);
        if tr.chunk_type == 5 {
            tbody.extend_from_slice(&tr.param.unwrap_or(0).to_le_bytes());
        }
        for part in &tr.parts {
            let psize = 12 + part.frames.len() * 20;
            tbody.extend_from_slice(&6u32.to_le_bytes());
            tbody.extend_from_slice(&(psize as u32).to_le_bytes());
            tbody.extend_from_slice(&part.part_id.to_le_bytes());
            for fr in &part.frames {
                tbody.extend_from_slice(&7u32.to_le_bytes());
                tbody.extend_from_slice(&20u32.to_le_bytes());
                tbody.extend_from_slice(&fr.param.to_le_bytes());
                tbody.extend_from_slice(&fr.src_x.to_le_bytes());
                tbody.extend_from_slice(&fr.src_y.to_le_bytes());
            }
        }
        let tsize = 8 + tbody.len();
        tail.extend_from_slice(&tr.chunk_type.to_le_bytes());
        tail.extend_from_slice(&(tsize as u32).to_le_bytes());
        tail.extend_from_slice(&tbody);
    }

    let tex_chunk_size = 8 + gim_bytes.len();
    let total_size = 12 + tex_chunk_size + tail.len();
    let mut out = Vec::with_capacity(total_size);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(total_size as u32).to_le_bytes());
    out.extend_from_slice(&scale.to_le_bytes());
    out.extend_from_slice(&1u32.to_le_bytes());
    out.extend_from_slice(&(tex_chunk_size as u32).to_le_bytes());
    out.extend_from_slice(gim_bytes);
    out.extend_from_slice(&tail);
    out
}

/// Builds a synthetic `.sbd` scrollable timeline strip for ROM-free unit tests.
pub fn build_synthetic_sbd(anchors: &[i32], gim_bytes: &[u8]) -> Vec<u8> {
    let raw_hdr_off = 12 + anchors.len() * 4;
    let gim_hdr_off = raw_hdr_off.div_ceil(16) * 16;
    let tex_total = 16 + gim_bytes.len();
    let mut out = vec![0u8; gim_hdr_off + tex_total];
    out[0..4].copy_from_slice(&0u32.to_le_bytes());
    out[4..8].copy_from_slice(&(gim_hdr_off as u32).to_le_bytes());
    out[8..12].copy_from_slice(&(anchors.len() as u32).to_le_bytes());
    for (i, &a) in anchors.iter().enumerate() {
        out[12 + i * 4..16 + i * 4].copy_from_slice(&a.to_le_bytes());
    }
    out[gim_hdr_off..gim_hdr_off + 4].copy_from_slice(&1u32.to_le_bytes());
    out[gim_hdr_off + 4..gim_hdr_off + 8].copy_from_slice(&(tex_total as u32).to_le_bytes());
    out[gim_hdr_off + 8..gim_hdr_off + 12].copy_from_slice(&(gim_bytes.len() as u32).to_le_bytes());
    out[gim_hdr_off + 12..gim_hdr_off + 16].copy_from_slice(&0u32.to_le_bytes());
    out[gim_hdr_off + 16..].copy_from_slice(gim_bytes);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_chunk(chunk_type: u16, child_off: u32, payload: &[u8]) -> Vec<u8> {
        let total = (16 + payload.len()) as u32;
        let mut out = Vec::with_capacity(total as usize);
        out.extend_from_slice(&chunk_type.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&child_off.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn make_rgba8888_gim(w: u16, h: u16, px: [u8; 4]) -> Vec<u8> {
        let rgba: Vec<u8> = std::iter::repeat_n(px, (w as usize) * (h as usize))
            .flatten()
            .collect();
        let mut p = vec![0u8; 64];
        p[0..2].copy_from_slice(&48u16.to_le_bytes());
        p[4..6].copy_from_slice(&3u16.to_le_bytes());
        p[8..10].copy_from_slice(&w.to_le_bytes());
        p[10..12].copy_from_slice(&h.to_le_bytes());
        p[12..14].copy_from_slice(&32u16.to_le_bytes());
        p[14..16].copy_from_slice(&1u16.to_le_bytes());
        p[16..18].copy_from_slice(&1u16.to_le_bytes());
        p[24..28].copy_from_slice(&48u32.to_le_bytes());
        p[28..32].copy_from_slice(&64u32.to_le_bytes());
        p[32..36].copy_from_slice(&((64 + rgba.len()) as u32).to_le_bytes());
        p[48..52].copy_from_slice(&64u32.to_le_bytes());
        p.extend_from_slice(&rgba);
        let img = make_chunk(0x0004, (16 + p.len()) as u32, &p);
        let pic = make_chunk(0x0003, 16, &img);
        let root = make_chunk(0x0002, 16, &pic);
        let mut out = Vec::with_capacity(16 + root.len());
        out.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");
        out.extend_from_slice(&root);
        out
    }

    #[test]
    fn parses_synthetic_sup_and_decodes_gim() {
        let gim = make_rgba8888_gim(4, 4, [10, 20, 30, 255]);
        let tracks = vec![
            SupAnimTrack {
                chunk_type: 5,
                name: "eye".into(),
                param: Some(400),
                parts: vec![SupAnimPart {
                    part_id: 1,
                    frames: vec![SupAnimFrame {
                        param: 4,
                        src_x: 85,
                        src_y: 42,
                    }],
                }],
            },
            SupAnimTrack {
                chunk_type: 4,
                name: "speak".into(),
                param: None,
                parts: vec![SupAnimPart {
                    part_id: 2,
                    frames: vec![SupAnimFrame {
                        param: 8,
                        src_x: 91,
                        src_y: 73,
                    }],
                }],
            },
        ];
        let raw = build_synthetic_sup(
            1.0,
            &gim,
            SupRect {
                x: 0,
                y: 0,
                w: 214,
                h: 289,
            },
            &[SupSubRect {
                id: 1,
                x: 85,
                y: 42,
                w: 54,
                h: 29,
            }],
            &tracks,
        );
        let sup = SupSprite::parse(&raw).unwrap();
        assert_eq!(
            sup.canvas_rect,
            Some(SupRect {
                x: 0,
                y: 0,
                w: 214,
                h: 289
            })
        );
        assert_eq!(sup.sub_rects.len(), 1);
        assert_eq!(sup.anim_tracks.len(), 2);
        assert_eq!(sup.find_track("eye").unwrap().param, Some(400));
        assert_eq!(
            sup.find_track("speak").unwrap().parts[0].frames[0].src_x,
            91
        );
        let dec = sup.decode_rgba().unwrap();
        assert_eq!(&dec.rgba[0..4], &[10, 20, 30, 255]);
    }

    #[test]
    fn parses_synthetic_sbd_and_decodes_gim() {
        let gim = make_rgba8888_gim(2, 8, [200, 100, 50, 255]);
        let anchors = [154, 108, 47, -23];
        let raw = build_synthetic_sbd(&anchors, &gim);
        let sbd = SbdStrip::parse(&raw).unwrap();
        assert_eq!(sbd.anchors, anchors);
        let dec = sbd.decode_rgba().unwrap();
        assert_eq!(dec.width, 2);
        assert_eq!(dec.height, 8);
        assert_eq!(&dec.rgba[0..4], &[200, 100, 50, 255]);
    }
}
