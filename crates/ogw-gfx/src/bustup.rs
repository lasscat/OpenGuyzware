use ogw_vfs::{maybe_gunzip, GpdaArchive};
use serde::{Deserialize, Serialize};

use crate::gim::{decode_gim, DecodedGim, GfxError, Result};
use crate::image_io::DecodedRgbaImage;

/// Axis-aligned pixel rectangle parsed from anonymous GPDA bust-up bundle CSV slots.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct BustUpRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl BustUpRect {
    fn parse_csv_line(line: &str) -> Result<Self> {
        let mut nums = line
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| {
                s.parse::<u32>()
                    .map_err(|_| GfxError::InvalidGim(format!("invalid bust-up rect value {s:?}")))
            });
        let x = nums
            .next()
            .ok_or_else(|| GfxError::InvalidGim(format!("missing rect x in {line:?}")))??;
        let y = nums
            .next()
            .ok_or_else(|| GfxError::InvalidGim(format!("missing rect y in {line:?}")))??;
        let w = nums
            .next()
            .ok_or_else(|| GfxError::InvalidGim(format!("missing rect w in {line:?}")))??;
        let h = nums
            .next()
            .ok_or_else(|| GfxError::InvalidGim(format!("missing rect h in {line:?}")))??;
        Ok(Self { x, y, w, h })
    }

    pub fn to_csv_line(&self) -> String {
        format!("{},{},{},{},\r\n", self.x, self.y, self.w, self.h)
    }
}

/// Anonymous multi-slot GPDA layered 2D bust-up sprite bundle.
///
/// Used by *Ookami Kakushi* (`13` slots) and *Henneko* (`22` slots):
/// - Slot `0`: ASCII canvas/crop rect (`"x,y,w,h,"`).
/// - Slot `1`: ASCII two-line eye/face and mouth/lip-sync overlay rects.
/// - Slot `2`: Base bust-up `MIG.00.1PSP` GIM texture.
/// - Slots `3..N`: Optional expression/eye/mouth overlay GIM patches (`None` for 0-byte slots).
#[derive(Debug, Clone)]
pub struct BustUpBundle {
    pub slot_count: usize,
    pub canvas_rect: BustUpRect,
    pub eye_rect: Option<BustUpRect>,
    pub mouth_rect: Option<BustUpRect>,
    pub base_gim: Vec<u8>,
    /// Optional overlay patch GIMs indexed by `gpda_slot - 3`.
    pub patches: Vec<Option<Vec<u8>>>,
}

impl BustUpBundle {
    /// Returns true if `input` (raw or gzipped) parses as an anonymous GPDA with >= 3 slots.
    pub fn is_bustup_bundle(input: &[u8]) -> bool {
        let Ok(raw) = maybe_gunzip(input) else {
            return false;
        };
        let Ok(gpda) = GpdaArchive::parse(&raw) else {
            return false;
        };
        gpda.entries().len() >= 3 && gpda.entries().iter().all(|e| e.raw_name.is_empty())
    }

    /// Parses a raw or gzip-compressed anonymous GPDA bust-up bundle.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let gpda = GpdaArchive::parse(&raw)?;
        let entries = gpda.entries();
        if entries.len() < 3 {
            return Err(GfxError::InvalidGim(format!(
                "bust-up GPDA requires at least 3 slots, got {}",
                entries.len()
            )));
        }
        if entries.iter().any(|e| !e.raw_name.is_empty()) {
            return Err(GfxError::InvalidGim(
                "bust-up GPDA expected anonymous entries (name_offset == 0)".into(),
            ));
        }

        let slot0_bytes = gpda.entry_bytes(0)?;
        let slot0_text = std::str::from_utf8(slot0_bytes)
            .map_err(|_| GfxError::InvalidGim("bust-up slot 0 is not valid UTF-8/ASCII".into()))?;
        let first_line = slot0_text
            .lines()
            .find(|l| !l.trim().is_empty())
            .ok_or_else(|| GfxError::InvalidGim("bust-up slot 0 canvas rect is empty".into()))?;
        let canvas_rect = BustUpRect::parse_csv_line(first_line)?;

        let slot1_bytes = gpda.entry_bytes(1)?;
        let slot1_text = std::str::from_utf8(slot1_bytes)
            .map_err(|_| GfxError::InvalidGim("bust-up slot 1 is not valid UTF-8/ASCII".into()))?;
        let mut rect_lines = slot1_text.lines().filter(|l| !l.trim().is_empty());
        let eye_rect = match rect_lines.next() {
            Some(line) => Some(BustUpRect::parse_csv_line(line)?),
            None => None,
        };
        let mouth_rect = match rect_lines.next() {
            Some(line) => Some(BustUpRect::parse_csv_line(line)?),
            None => None,
        };

        let base_bytes = gpda.entry_bytes(2)?;
        if base_bytes.is_empty() {
            return Err(GfxError::InvalidGim(
                "bust-up slot 2 base GIM is empty".into(),
            ));
        }

        let mut patches = Vec::with_capacity(entries.len() - 3);
        for slot in 3..entries.len() {
            let pbytes = gpda.entry_bytes(slot)?;
            if pbytes.is_empty() {
                patches.push(None);
            } else {
                patches.push(Some(pbytes.to_vec()));
            }
        }

        Ok(Self {
            slot_count: entries.len(),
            canvas_rect,
            eye_rect,
            mouth_rect,
            base_gim: base_bytes.to_vec(),
            patches,
        })
    }

    /// Number of patch slots (`slot_count - 3`).
    pub fn patch_count(&self) -> usize {
        self.patches.len()
    }

    /// Returns the GPDA slot indices (`3..slot_count`) that hold non-empty patch GIMs.
    pub fn non_empty_patch_slots(&self) -> Vec<usize> {
        self.patches
            .iter()
            .enumerate()
            .filter_map(|(i, p)| p.as_ref().map(|_| i + 3))
            .collect()
    }

    /// Decodes the base bust-up GIM (slot 2).
    pub fn decode_base(&self) -> Result<DecodedGim> {
        decode_gim(&self.base_gim)
    }

    /// Decodes an optional patch GIM by GPDA slot index (`3..slot_count`).
    pub fn decode_patch(&self, slot: usize) -> Result<Option<DecodedGim>> {
        let Some(patch_idx) = slot.checked_sub(3) else {
            return Err(GfxError::InvalidGim(format!(
                "invalid bust-up patch slot {slot} (must be in 3..{})",
                self.slot_count
            )));
        };
        let slot_entry = self.patches.get(patch_idx).ok_or_else(|| {
            GfxError::InvalidGim(format!(
                "bust-up patch slot {slot} out of range (slot_count={})",
                self.slot_count
            ))
        })?;
        match slot_entry {
            Some(bytes) => Ok(Some(decode_gim(bytes)?)),
            None => Ok(None),
        }
    }

    /// Decodes the base body GIM and straight-alpha-blends selected GPDA patch slots (`3..slot_count`) at `(0, 0)`.
    pub fn compose_rgba(&self, active_patches: &[usize]) -> Result<DecodedRgbaImage> {
        let positioned: Vec<(usize, i32, i32)> =
            active_patches.iter().map(|&slot| (slot, 0, 0)).collect();
        self.compose_rgba_at(&positioned)
    }

    /// Decodes the base body GIM and straight-alpha-blends selected GPDA patch slots at explicit `(x, y)` offsets.
    pub fn compose_rgba_at(
        &self,
        active_patches: &[(usize, i32, i32)],
    ) -> Result<DecodedRgbaImage> {
        let mut base = self.decode_base()?;

        for &(slot, dst_x, dst_y) in active_patches {
            if let Some(patch) = self.decode_patch(slot)? {
                alpha_blend_over(&mut base, &patch, dst_x, dst_y);
            }
        }

        Ok(DecodedRgbaImage {
            width: base.width,
            height: base.height,
            rgba: base.rgba,
        })
    }

    /// Same as [`Self::compose_rgba`], then crops the result to `self.canvas_rect` clamped to the base image bounds.
    pub fn compose_rgba_cropped(&self, active_patches: &[usize]) -> Result<DecodedRgbaImage> {
        let full = self.compose_rgba(active_patches)?;
        let x0 = self.canvas_rect.x.min(full.width);
        let y0 = self.canvas_rect.y.min(full.height);
        let cw = self.canvas_rect.w.min(full.width.saturating_sub(x0));
        let ch = self.canvas_rect.h.min(full.height.saturating_sub(y0));
        if cw == 0 || ch == 0 {
            return Ok(full);
        }
        let mut out = vec![0u8; (cw as usize) * (ch as usize) * 4];
        for row in 0..ch as usize {
            let src_start = (((y0 as usize) + row) * (full.width as usize) + (x0 as usize)) * 4;
            let row_bytes = (cw as usize) * 4;
            let dst_start = row * row_bytes;
            out[dst_start..dst_start + row_bytes]
                .copy_from_slice(&full.rgba[src_start..src_start + row_bytes]);
        }
        Ok(DecodedRgbaImage {
            width: cw,
            height: ch,
            rgba: out,
        })
    }
}

fn alpha_blend_over(dst: &mut DecodedGim, src: &DecodedGim, off_x: i32, off_y: i32) {
    let dst_w = dst.width;
    let dst_h = dst.height;
    let src_w = src.width;
    let src_h = src.height;
    let dw = dst_w as i32;
    let dh = dst_h as i32;
    let sw = src_w as i32;
    let sh = src_h as i32;

    for sy in 0..sh {
        let dy = sy + off_y;
        if dy < 0 || dy >= dh {
            continue;
        }
        for sx in 0..sw {
            let dx = sx + off_x;
            if dx < 0 || dx >= dw {
                continue;
            }
            let si = ((sy as usize) * (src_w as usize) + (sx as usize)) * 4;
            let sa = src.rgba[si + 3];
            if sa == 0 {
                continue;
            }
            let di = ((dy as usize) * (dst_w as usize) + (dx as usize)) * 4;
            if sa == 255 {
                dst.rgba[di..di + 4].copy_from_slice(&src.rgba[si..si + 4]);
                continue;
            }
            let sa_f = f32::from(sa) / 255.0;
            let da_f = f32::from(dst.rgba[di + 3]) / 255.0;
            let out_a = sa_f + da_f * (1.0 - sa_f);
            if out_a <= f32::EPSILON {
                dst.rgba[di..di + 4].copy_from_slice(&[0, 0, 0, 0]);
                continue;
            }
            for c in 0..3 {
                let sc = f32::from(src.rgba[si + c]) / 255.0;
                let dc = f32::from(dst.rgba[di + c]) / 255.0;
                let out_c = (sc * sa_f + dc * da_f * (1.0 - sa_f)) / out_a;
                dst.rgba[di + c] = (out_c * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            dst.rgba[di + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Builds a synthetic anonymous GPDA bust-up sprite bundle in memory for ROM-free testing.
pub fn build_synthetic_bustup_bundle(
    canvas: BustUpRect,
    eye: Option<BustUpRect>,
    mouth: Option<BustUpRect>,
    base_gim: &[u8],
    patches: &[Option<&[u8]>],
) -> Vec<u8> {
    let slot0 = canvas.to_csv_line().into_bytes();
    let mut slot1 = String::new();
    if let Some(e) = eye {
        slot1.push_str(&e.to_csv_line());
    }
    if let Some(m) = mouth {
        slot1.push_str(&m.to_csv_line());
    }
    let slot1_bytes = slot1.into_bytes();

    let mut payloads: Vec<&[u8]> = Vec::with_capacity(3 + patches.len());
    payloads.push(&slot0);
    payloads.push(&slot1_bytes);
    payloads.push(base_gim);
    for p in patches {
        payloads.push(p.unwrap_or(&[]));
    }

    let count = payloads.len();
    let table_end = 16 + count * 16;
    let mut data_off = table_end.div_ceil(16) * 16;
    let mut descriptors = Vec::with_capacity(count);
    let mut body = Vec::new();
    let body_start = data_off;

    for payload in &payloads {
        descriptors.push((data_off as u32, payload.len() as u32));
        body.extend_from_slice(payload);
        let pad = (16 - (payload.len() % 16)) % 16;
        body.resize(body.len() + pad, 0);
        data_off += payload.len() + pad;
    }

    let total_size = body_start + body.len();
    let mut out = vec![0u8; total_size];
    out[0..4].copy_from_slice(b"GPDA");
    out[4..8].copy_from_slice(&(total_size as u32).to_le_bytes());
    out[8..12].copy_from_slice(&0u32.to_le_bytes());
    out[12..16].copy_from_slice(&(count as u32).to_le_bytes());
    for (i, (off, sz)) in descriptors.iter().enumerate() {
        let base = 16 + i * 16;
        out[base..base + 4].copy_from_slice(&off.to_le_bytes());
        out[base + 4..base + 8].copy_from_slice(&0u32.to_le_bytes());
        out[base + 8..base + 12].copy_from_slice(&sz.to_le_bytes());
        out[base + 12..base + 16].copy_from_slice(&0u32.to_le_bytes()); // anonymous
    }
    out[body_start..].copy_from_slice(&body);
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

    fn make_rgba8888_gim(w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
        let mut p = vec![0u8; 64];
        p[0..2].copy_from_slice(&48u16.to_le_bytes());
        p[4..6].copy_from_slice(&3u16.to_le_bytes()); // RGBA8888
        p[6..8].copy_from_slice(&0u16.to_le_bytes()); // linear
        p[8..10].copy_from_slice(&w.to_le_bytes());
        p[10..12].copy_from_slice(&h.to_le_bytes());
        p[12..14].copy_from_slice(&32u16.to_le_bytes());
        p[14..16].copy_from_slice(&1u16.to_le_bytes());
        p[16..18].copy_from_slice(&1u16.to_le_bytes());
        p[24..28].copy_from_slice(&48u32.to_le_bytes());
        p[28..32].copy_from_slice(&64u32.to_le_bytes());
        p[32..36].copy_from_slice(&((64 + rgba.len()) as u32).to_le_bytes());
        p[48..52].copy_from_slice(&64u32.to_le_bytes());
        p.extend_from_slice(rgba);

        let img = make_chunk(0x0004, (16 + p.len()) as u32, &p);
        let pic = make_chunk(0x0003, 16, &img);
        let root = make_chunk(0x0002, 16, &pic);
        let mut out = Vec::with_capacity(16 + root.len());
        out.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");
        out.extend_from_slice(&root);
        out
    }

    #[test]
    fn parses_and_composes_13_slot_bustup_bundle() {
        let mut base = vec![0u8; 4 * 4 * 4];
        for px in base.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[0, 0, 255, 255]); // opaque blue
        }
        let mut patch = vec![0u8; 2 * 2 * 4];
        for px in patch.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[255, 0, 0, 128]); // ~50% red
        }
        let base_gim = make_rgba8888_gim(4, 4, &base);
        let patch_gim = make_rgba8888_gim(2, 2, &patch);

        let mut patches: Vec<Option<&[u8]>> = vec![None; 10];
        patches[0] = Some(&patch_gim);

        let raw = build_synthetic_bustup_bundle(
            BustUpRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            },
            Some(BustUpRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2,
            }),
            Some(BustUpRect {
                x: 1,
                y: 2,
                w: 1,
                h: 1,
            }),
            &base_gim,
            &patches,
        );
        assert!(BustUpBundle::is_bustup_bundle(&raw));

        let bundle = BustUpBundle::parse(&raw).unwrap();
        assert_eq!(bundle.slot_count, 13);
        assert_eq!(bundle.patch_count(), 10);
        assert_eq!(bundle.non_empty_patch_slots(), vec![3]);
        assert_eq!(
            bundle.canvas_rect,
            BustUpRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2
            }
        );
        assert_eq!(
            bundle.eye_rect,
            Some(BustUpRect {
                x: 1,
                y: 1,
                w: 2,
                h: 2
            })
        );
        assert_eq!(
            bundle.mouth_rect,
            Some(BustUpRect {
                x: 1,
                y: 2,
                w: 1,
                h: 1
            })
        );

        let composed = bundle.compose_rgba(&[3, 4]).unwrap(); // slot 4 empty -> ignored
        assert_eq!(composed.width, 4);
        assert_eq!(composed.height, 4);
        // (0,0) blended with ~50% red over opaque blue
        let p0 = &composed.rgba[0..4];
        assert!(p0[0] >= 127 && p0[0] <= 129);
        assert_eq!(p0[1], 0);
        assert!(p0[2] >= 126 && p0[2] <= 128);
        assert_eq!(p0[3], 255);
        // (3,3) untouched blue
        let p_end = &composed.rgba[15 * 4..16 * 4];
        assert_eq!(p_end, &[0, 0, 255, 255]);

        let cropped = bundle.compose_rgba_cropped(&[]).unwrap();
        assert_eq!(cropped.width, 2);
        assert_eq!(cropped.height, 2);
        assert_eq!(&cropped.rgba[0..4], &[0, 0, 255, 255]);
    }
}
