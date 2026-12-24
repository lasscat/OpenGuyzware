use encoding_rs::SHIFT_JIS;
use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const ITOM_MAGIC: &[u8; 4] = b"ITOM";
pub const ITOM_V1_FILE_SIZE: usize = 9_616;
pub const ITOM_FILE_SIZE: usize = 15_488;
pub const ZMAP_GRID_COLS: usize = 32;
pub const ZMAP_GRID_ROWS: usize = 32;
pub const ZMAP_VERTS_X: usize = ZMAP_GRID_COLS + 1;
pub const ZMAP_VERTS_Y: usize = ZMAP_GRID_ROWS + 1;
pub const ZMAP_SLICE_FLOATS: usize = ZMAP_VERTS_X * ZMAP_VERTS_Y; // 1089

/// Single facial landmark contour in `face.dat` (`ITOM`, 18 contours total).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ItomContour {
    pub index: usize,
    /// Normalized `[x, y]` landmark coordinates in `0.0..=1.0` (Y-up in ITOM).
    pub points: Vec<[f32; 2]>,
}

impl ItomContour {
    /// Returns the centroid `(cx, cy)` of this contour in normalized Y-up coordinates.
    pub fn centroid(&self) -> Option<[f32; 2]> {
        if self.points.is_empty() {
            return None;
        }
        let (mut sx, mut sy) = (0.0f32, 0.0f32);
        for p in &self.points {
            sx += p[0];
            sy += p[1];
        }
        let n = self.points.len() as f32;
        Some([sx / n, sy / n])
    }

    /// Returns `[min_x, min_y, max_x, max_y]` bounding box of this contour.
    pub fn bounds(&self) -> Option<[f32; 4]> {
        let first = self.points.first()?;
        let (mut x0, mut y0, mut x1, mut y1) = (first[0], first[1], first[0], first[1]);
        for p in &self.points[1..] {
            x0 = x0.min(p[0]);
            y0 = y0.min(p[1]);
            x1 = x1.max(p[0]);
            y1 = y1.max(p[1]);
        }
        Some([x0, y0, x1, y1])
    }
}

/// Layer placement transform from the 9 × 64-byte layer records at `0x3A40..0x3C80` of `face.dat`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
pub struct ItomLayerTransform {
    pub layer_slot: usize,
    pub visible_default: bool,
    pub z_order: u32,
    /// Normalized center `(cx, cy)` in Y-up `0..=1` portrait space.
    pub center: [f32; 2],
    /// Normalized size scale `(sx, sy)` relative to the 512×512 portrait canvas (`1.0`, `0.25`, `0.125`).
    pub scale: [f32; 2],
}

/// Parsed MotionPortrait `face.dat` (`ITOM`, 15,488 bytes) facial rig & layer placement descriptor.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItomFaceData {
    pub version: u32,
    pub contours: Vec<ItomContour>,
    pub layer_transforms: Vec<ItomLayerTransform>,
    /// Explicit `(left_eye, right_eye)` normalized Y-up centers stored at `0x1278` in `ITOM` v1
    /// bundles (matching the cutout eye sockets in `face.gim` more tightly than contour centroids).
    #[serde(default)]
    pub eye_centers_v1: Option<[[f32; 2]; 2]>,
}

impl ItomFaceData {
    /// Parses a raw or gzipped `ITOM` binary file (Gen 1.0 v1 `.mpb` 9,616 B or Gen 1.1 v2 `face.dat` 15,488 B).
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < ITOM_V1_FILE_SIZE {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "ITOM face data too short ({} bytes, need >= {ITOM_V1_FILE_SIZE})",
                data.len()
            )));
        }
        if &data[0..4] != ITOM_MAGIC {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "face.dat invalid magic {:?}",
                &data[0..4]
            )));
        }

        let version = u32::from_le_bytes(data[0x10..0x14].try_into().unwrap());
        let mut contours = Vec::with_capacity(18);
        for ci in 0..18 {
            let base = 0x30 + ci * 0x104;
            let count =
                (u32::from_le_bytes(data[base..base + 4].try_into().unwrap()) as usize).min(32);
            let mut points = Vec::with_capacity(count);
            for pi in 0..count {
                let po = base + 4 + pi * 8;
                let x = f32::from_le_bytes(data[po..po + 4].try_into().unwrap());
                let y = f32::from_le_bytes(data[po + 4..po + 8].try_into().unwrap());
                points.push([x, y]);
            }
            contours.push(ItomContour { index: ci, points });
        }

        let mut layer_transforms = Vec::new();
        if data.len() >= ITOM_FILE_SIZE {
            let layer_count =
                (u32::from_le_bytes(data[0x3A30..0x3A34].try_into().unwrap()) as usize).min(9);
            layer_transforms.reserve(layer_count);
            for li in 0..layer_count {
                let base = 0x3A40 + li * 0x40;
                let visible_default =
                    u32::from_le_bytes(data[base..base + 4].try_into().unwrap()) != 0;
                let z_order = u32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap());
                let cx = f32::from_le_bytes(data[base + 0x20..base + 0x24].try_into().unwrap());
                let cy = f32::from_le_bytes(data[base + 0x24..base + 0x28].try_into().unwrap());
                let sx = f32::from_le_bytes(data[base + 0x34..base + 0x38].try_into().unwrap());
                let sy = f32::from_le_bytes(data[base + 0x38..base + 0x3C].try_into().unwrap());
                layer_transforms.push(ItomLayerTransform {
                    layer_slot: li,
                    visible_default,
                    z_order,
                    center: [
                        if cx.is_finite() && (0.0..=1.0).contains(&cx) {
                            cx
                        } else {
                            0.5
                        },
                        if cy.is_finite() && (0.0..=1.0).contains(&cy) {
                            cy
                        } else {
                            0.5
                        },
                    ],
                    scale: [
                        if sx.is_finite() && sx > 0.01 && sx <= 2.0 {
                            sx
                        } else {
                            1.0
                        },
                        if sy.is_finite() && sy > 0.01 && sy <= 2.0 {
                            sy
                        } else {
                            1.0
                        },
                    ],
                });
            }
        }

        let eye_centers_v1 = if version == 1 && data.len() >= 0x1288 {
            let lx = f32::from_le_bytes(data[0x1278..0x127C].try_into().unwrap());
            let ly = f32::from_le_bytes(data[0x127C..0x1280].try_into().unwrap());
            let rx = f32::from_le_bytes(data[0x1280..0x1284].try_into().unwrap());
            let ry = f32::from_le_bytes(data[0x1284..0x1288].try_into().unwrap());
            let in_bounds = |v: f32| v.is_finite() && (0.15..=0.85).contains(&v);
            if in_bounds(lx) && in_bounds(ly) && in_bounds(rx) && in_bounds(ry) && lx > rx {
                Some([[lx, ly], [rx, ry]])
            } else {
                None
            }
        } else {
            None
        };

        Ok(Self {
            version,
            contours,
            layer_transforms,
            eye_centers_v1,
        })
    }

    /// Normalized Y-up center of left eye (uses `ITOM` v1 anchor at `0x1278` when available,
    /// otherwise `contours[1]` centroid).
    pub fn left_eye_center(&self) -> [f32; 2] {
        self.eye_centers_v1
            .map(|c| c[0])
            .or_else(|| self.contours.get(1).and_then(ItomContour::centroid))
            .unwrap_or([0.58, 0.66])
    }

    /// Normalized Y-up center of right eye (uses `ITOM` v1 anchor at `0x1278` when available,
    /// otherwise `contours[2]` centroid).
    pub fn right_eye_center(&self) -> [f32; 2] {
        self.eye_centers_v1
            .map(|c| c[1])
            .or_else(|| self.contours.get(2).and_then(ItomContour::centroid))
            .unwrap_or([0.43, 0.66])
    }

    /// Normalized Y-up center of mouth contour (`contours[10]`).
    pub fn mouth_center(&self) -> [f32; 2] {
        self.contours
            .get(10)
            .and_then(ItomContour::centroid)
            .unwrap_or([0.50, 0.50])
    }
}

/// Parsed MotionPortrait `zmap.dat` non-uniform `33×33` 3D depth relief mesh for face & hair.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ZmapDepthGrid {
    pub cols: usize,
    pub rows: usize,
    /// Non-uniform normalized X coordinates (`cols + 1` = 33 entries, `0.0..=1.0`).
    pub grid_x: Vec<f32>,
    /// Non-uniform normalized Y coordinates (`rows + 1` = 33 entries, `1.0..=0.0`).
    pub grid_y: Vec<f32>,
    pub hi_width: u32,
    pub hi_height: u32,
    /// `33×33` floating-point Z-depth grid for the primary face surface (`face.gim`).
    pub face_z: Vec<f32>,
    /// `33×33` floating-point Z-depth grid for the front hair surface (`hair.gim`).
    pub hair_z: Vec<f32>,
}

impl ZmapDepthGrid {
    /// Parses a raw or gzipped `MP_*.dat/zmap.dat` binary depth map.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 0x2648 {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "zmap.dat too short ({} bytes, need >= 0x2648)",
                data.len()
            )));
        }

        let cols = u32::from_le_bytes(data[0..4].try_into().unwrap()) as usize;
        let rows = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        if cols != ZMAP_GRID_COLS || rows != ZMAP_GRID_ROWS {
            return Err(MotionPortraitError::InvalidMpBundle(format!(
                "unexpected zmap grid dimensions {cols}x{rows} (expected 32x32)"
            )));
        }

        let mut grid_x = Vec::with_capacity(ZMAP_VERTS_X);
        for i in 0..ZMAP_VERTS_X {
            let o = 8 + i * 4;
            grid_x.push(f32::from_le_bytes(data[o..o + 4].try_into().unwrap()));
        }
        let mut grid_y = Vec::with_capacity(ZMAP_VERTS_Y);
        for i in 0..ZMAP_VERTS_Y {
            let o = 8 + ZMAP_VERTS_X * 4 + i * 4;
            grid_y.push(f32::from_le_bytes(data[o..o + 4].try_into().unwrap()));
        }

        let hi_width = u32::from_le_bytes(data[0x438..0x43C].try_into().unwrap());
        let hi_height = u32::from_le_bytes(data[0x43C..0x440].try_into().unwrap());

        let mut face_z = Vec::with_capacity(ZMAP_SLICE_FLOATS);
        for i in 0..ZMAP_SLICE_FLOATS {
            let o = 0x440 + i * 4;
            let z = f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
            face_z.push(if z.is_finite() { z } else { 0.0 });
        }

        let mut hair_z = Vec::with_capacity(ZMAP_SLICE_FLOATS);
        for i in 0..ZMAP_SLICE_FLOATS {
            let o = 0x1544 + i * 4;
            let z = f32::from_le_bytes(data[o..o + 4].try_into().unwrap());
            hair_z.push(if z.is_finite() { z } else { 0.0 });
        }

        Ok(Self {
            cols,
            rows,
            grid_x,
            grid_y,
            hi_width,
            hi_height,
            face_z,
            hair_z,
        })
    }

    /// Builds a `33×33` `ZmapDepthGrid` from Gen 1.0 MotionPortrait v1 8-bit grayscale `.tga`
    /// depth maps (`Common_*/facez.tga` and optional `hairz.tga`).
    pub fn from_grayscale_tgas(facez_tga: &[u8], hairz_tga: Option<&[u8]>) -> Result<Self> {
        let decode_gray = |buf: &[u8]| -> Result<(usize, usize, Vec<u8>)> {
            if buf.len() < 18 {
                return Err(MotionPortraitError::InvalidMpBundle(
                    "MotionPortrait v1 TGA depth map shorter than 18 bytes".into(),
                ));
            }
            let id_len = buf[0] as usize;
            let img_type = buf[2];
            let w = u16::from_le_bytes([buf[12], buf[13]]) as usize;
            let h = u16::from_le_bytes([buf[14], buf[15]]) as usize;
            let bpp = buf[16];
            let top_origin = (buf[17] & 0x20) != 0;
            if img_type != 3 || bpp != 8 || w == 0 || h == 0 {
                return Err(MotionPortraitError::InvalidMpBundle(format!(
                    "expected 8-bit grayscale TGA (type=3,bpp=8), got type={img_type} bpp={bpp} {w}x{h}"
                )));
            }
            let start = 18 + id_len;
            if start + w * h > buf.len() {
                return Err(MotionPortraitError::InvalidMpBundle(
                    "MotionPortrait v1 TGA depth map truncated".into(),
                ));
            }
            let mut out = vec![0u8; w * h];
            for y in 0..h {
                let dst_y = if top_origin { y } else { h - 1 - y };
                out[dst_y * w..(dst_y + 1) * w]
                    .copy_from_slice(&buf[start + y * w..start + (y + 1) * w]);
            }
            Ok((w, h, out))
        };

        let (fw, fh, fpix) = decode_gray(facez_tga)?;
        let hair_decoded = hairz_tga.map(decode_gray).transpose()?;

        let sample_grid = |w: usize, h: usize, pix: &[u8], bias: f32| -> Vec<f32> {
            let mut out = Vec::with_capacity(ZMAP_SLICE_FLOATS);
            for r in 0..ZMAP_VERTS_Y {
                let v = r as f32 / ZMAP_GRID_ROWS as f32;
                let py = ((v * (h - 1) as f32).round() as usize).min(h - 1);
                for c in 0..ZMAP_VERTS_X {
                    let u = c as f32 / ZMAP_GRID_COLS as f32;
                    let px = ((u * (w - 1) as f32).round() as usize).min(w - 1);
                    let norm = f32::from(pix[py * w + px]) / 255.0;
                    out.push((norm - 0.5) * 0.7 + bias);
                }
            }
            out
        };

        let grid_x: Vec<f32> = (0..ZMAP_VERTS_X)
            .map(|i| i as f32 / ZMAP_GRID_COLS as f32)
            .collect();
        let grid_y: Vec<f32> = (0..ZMAP_VERTS_Y)
            .map(|i| 1.0 - (i as f32 / ZMAP_GRID_ROWS as f32))
            .collect();
        let face_z = sample_grid(fw, fh, &fpix, 0.0);
        let hair_z = match hair_decoded {
            Some((hw, hh, hpix)) => sample_grid(hw, hh, &hpix, 0.04),
            None => face_z.iter().map(|&z| z + 0.04).collect(),
        };

        Ok(Self {
            cols: ZMAP_GRID_COLS,
            rows: ZMAP_GRID_ROWS,
            grid_x,
            grid_y,
            hi_width: fw as u32,
            hi_height: fh as u32,
            face_z,
            hair_z,
        })
    }

    /// Samples the bilinearly interpolated face Z relief at normalized `(u, v_top_down)`.
    pub fn sample_face_z(&self, u: f32, v_top_down: f32) -> f32 {
        let u = u.clamp(0.0, 1.0);
        let y_up = (1.0 - v_top_down).clamp(0.0, 1.0);

        let ix = self
            .grid_x
            .partition_point(|&gx| gx < u)
            .clamp(1, self.cols)
            - 1;
        // grid_y descends from 1.0 to 0.0
        let mut iy = 0usize;
        for r in 0..self.rows {
            if y_up <= self.grid_y[r] && y_up >= self.grid_y[r + 1] {
                iy = r;
                break;
            }
            iy = r;
        }

        let x0 = self.grid_x[ix];
        let x1 = self.grid_x[ix + 1];
        let tx = if (x1 - x0).abs() > 1e-6 {
            ((u - x0) / (x1 - x0)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let y0 = self.grid_y[iy];
        let y1 = self.grid_y[iy + 1];
        let ty = if (y0 - y1).abs() > 1e-6 {
            ((y0 - y_up) / (y0 - y1)).clamp(0.0, 1.0)
        } else {
            0.0
        };

        let stride = self.cols + 1;
        let z00 = self.face_z[iy * stride + ix];
        let z10 = self.face_z[iy * stride + ix + 1];
        let z01 = self.face_z[(iy + 1) * stride + ix];
        let z11 = self.face_z[(iy + 1) * stride + ix + 1];
        let z0 = z00 + (z10 - z00) * tx;
        let z1 = z01 + (z11 - z01) * tx;
        z0 + (z1 - z0) * ty
    }
}

/// One 9-row expression preset inside `MP_*.dat/changelist.dat` selected by `OP 807`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct MpExpressionPreset {
    pub preset_index: usize,
    /// 9 layer slots matching `ItomFaceData::layer_transforms[0..9]`.
    /// Each slot holds 0..N `.gim` filenames (e.g. slot 7 holds `[kuti011.gim, kuti012.gim, kuti013.gim]`).
    pub layer_files: [Vec<String>; 9],
}

/// Parsed `MP_*.dat/changelist.dat` preset table.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MpChangeList {
    pub presets: Vec<MpExpressionPreset>,
}

impl MpChangeList {
    /// Parses `changelist.dat` (raw or gzipped Shift-JIS CSV grouped into 9-row presets).
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let (decoded, _, _) = SHIFT_JIS.decode(&raw);
        let rows: Vec<Vec<String>> = decoded
            .lines()
            .map(|line| {
                line.split(',')
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect()
            })
            .collect();

        // Group into 9-row expression preset blocks
        let mut presets = Vec::new();
        for (pi, chunk) in rows.chunks(9).enumerate() {
            if chunk.iter().all(Vec::is_empty) && chunk.len() < 9 {
                continue;
            }
            let mut layer_files: [Vec<String>; 9] = Default::default();
            for (slot, files) in chunk.iter().enumerate() {
                layer_files[slot] = files.clone();
            }
            presets.push(MpExpressionPreset {
                preset_index: pi,
                layer_files,
            });
        }

        Ok(Self { presets })
    }

    pub fn get_preset(&self, id: usize) -> Option<&MpExpressionPreset> {
        self.presets.get(id).or_else(|| self.presets.first())
    }
}

/// Parsed `_list.txt.gz` file list inside `MP_*.dat/base.dat` or `layer.dat`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MpLayerList {
    pub entries: Vec<(String, usize)>,
}

impl MpLayerList {
    pub fn parse(input: &[u8]) -> Result<Self> {
        let raw = maybe_gunzip(input)?;
        let (decoded, _, _) = SHIFT_JIS.decode(&raw);
        let mut entries = Vec::new();
        for line in decoded.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.len() >= 2 {
                if let Ok(idx) = parts[1].parse::<usize>() {
                    entries.push((parts[0].to_string(), idx));
                }
            }
        }
        Ok(Self { entries })
    }
}

/// Builds a synthetic `face.dat` (`ITOM`, 15,488 bytes) for unit testing.
pub fn build_synthetic_itom() -> Vec<u8> {
    let mut out = vec![0u8; ITOM_FILE_SIZE];
    out[0..4].copy_from_slice(ITOM_MAGIC);
    out[0x10..0x14].copy_from_slice(&2u32.to_le_bytes());

    // Populate left eye (contour 1), right eye (contour 2), and mouth (contour 10)
    let write_contour = |buf: &mut [u8], ci: usize, pts: &[[f32; 2]]| {
        let base = 0x30 + ci * 0x104;
        buf[base..base + 4].copy_from_slice(&(pts.len() as u32).to_le_bytes());
        for (i, p) in pts.iter().enumerate() {
            let po = base + 4 + i * 8;
            buf[po..po + 4].copy_from_slice(&p[0].to_le_bytes());
            buf[po + 4..po + 8].copy_from_slice(&p[1].to_le_bytes());
        }
    };
    write_contour(&mut out, 0, &[[0.35, 0.55], [0.65, 0.55], [0.50, 0.85]]);
    write_contour(&mut out, 1, &[[0.56, 0.66], [0.60, 0.66]]);
    write_contour(&mut out, 2, &[[0.40, 0.66], [0.44, 0.66]]);
    write_contour(&mut out, 10, &[[0.47, 0.50], [0.53, 0.50]]);

    // 9 layer transforms at 0x3A30
    out[0x3A30..0x3A34].copy_from_slice(&9u32.to_le_bytes());
    let scales = [1.0f32, 1.0, 1.0, 1.0, 0.25, 1.0, 0.25, 0.125, 0.5];
    let centers: [[f32; 2]; 9] = [
        [0.5, 0.5],
        [0.5, 0.25],
        [0.5, 0.5],
        [0.5, 0.7],
        [0.5, 0.65],
        [0.5, 0.5],
        [0.5, 0.65],
        [0.5, 0.5],
        [0.5, 0.54],
    ];
    for i in 0..9 {
        let base = 0x3A40 + i * 0x40;
        out[base..base + 4].copy_from_slice(&1u32.to_le_bytes());
        out[base + 4..base + 8].copy_from_slice(&(i as u32).to_le_bytes());
        out[base + 0x20..base + 0x24].copy_from_slice(&centers[i][0].to_le_bytes());
        out[base + 0x24..base + 0x28].copy_from_slice(&centers[i][1].to_le_bytes());
        out[base + 0x34..base + 0x38].copy_from_slice(&scales[i].to_le_bytes());
        out[base + 0x38..base + 0x3C].copy_from_slice(&scales[i].to_le_bytes());
    }
    out
}

/// Builds a synthetic `zmap.dat` (`32×32` dome depth map) for unit testing.
pub fn build_synthetic_zmap() -> Vec<u8> {
    let mut out = vec![0u8; 0x2648];
    out[0..4].copy_from_slice(&(ZMAP_GRID_COLS as u32).to_le_bytes());
    out[4..8].copy_from_slice(&(ZMAP_GRID_ROWS as u32).to_le_bytes());
    for i in 0..ZMAP_VERTS_X {
        let x = i as f32 / ZMAP_GRID_COLS as f32;
        let o = 8 + i * 4;
        out[o..o + 4].copy_from_slice(&x.to_le_bytes());
    }
    for i in 0..ZMAP_VERTS_Y {
        let y = 1.0 - (i as f32 / ZMAP_GRID_ROWS as f32);
        let o = 8 + ZMAP_VERTS_X * 4 + i * 4;
        out[o..o + 4].copy_from_slice(&y.to_le_bytes());
    }
    out[0x438..0x43C].copy_from_slice(&128u32.to_le_bytes());
    out[0x43C..0x440].copy_from_slice(&128u32.to_le_bytes());

    for r in 0..ZMAP_VERTS_Y {
        let y = 1.0 - (r as f32 / ZMAP_GRID_ROWS as f32);
        for c in 0..ZMAP_VERTS_X {
            let x = c as f32 / ZMAP_GRID_COLS as f32;
            let dx = x - 0.5;
            let dy = y - 0.5;
            let d2 = dx * dx + dy * dy;
            let z = (0.35 - d2 * 2.2).max(-0.5);
            let idx = r * ZMAP_VERTS_X + c;
            let fo = 0x440 + idx * 4;
            let ho = 0x1544 + idx * 4;
            out[fo..fo + 4].copy_from_slice(&z.to_le_bytes());
            out[ho..ho + 4].copy_from_slice(&(z + 0.04).to_le_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_itom_zmap_and_changelist() {
        let itom_raw = build_synthetic_itom();
        let face = ItomFaceData::parse(&itom_raw).unwrap();
        assert_eq!(face.version, 2);
        assert_eq!(face.contours.len(), 18);
        assert_eq!(face.layer_transforms.len(), 9);
        assert!((face.layer_transforms[7].scale[0] - 0.125).abs() < 1e-5);

        let zmap_raw = build_synthetic_zmap();
        let zmap = ZmapDepthGrid::parse(&zmap_raw).unwrap();
        assert_eq!(zmap.face_z.len(), ZMAP_SLICE_FLOATS);
        assert!(zmap.sample_face_z(0.5, 0.5) > 0.30);

        let cl_txt = "backhair.gim,,,,\r\nbody01.gim,,,,\r\n,,,,\r\n,,,,\r\nmayu01s.gim,,,,\r\n,,,,\r\nmayu01.gim,,,,\r\nkuti011.gim,kuti012.gim,kuti013.gim,,\r\nhoho.gim,,,,\r\n";
        let cl = MpChangeList::parse(cl_txt.as_bytes()).unwrap();
        assert_eq!(cl.presets.len(), 1);
        assert_eq!(cl.presets[0].layer_files[7].len(), 3);
    }

    #[test]
    fn parses_itom_v1_explicit_eye_centers() {
        let mut raw = vec![0u8; ITOM_V1_FILE_SIZE];
        raw[0..4].copy_from_slice(ITOM_MAGIC);
        raw[0x10..0x14].copy_from_slice(&1u32.to_le_bytes());
        for (i, v) in [0.616f32, 0.511, 0.426, 0.512].iter().enumerate() {
            let o = 0x1278 + i * 4;
            raw[o..o + 4].copy_from_slice(&v.to_le_bytes());
        }
        let face = ItomFaceData::parse(&raw).unwrap();
        assert_eq!(face.version, 1);
        assert!((face.left_eye_center()[0] - 0.616).abs() < 1e-4);
        assert!((face.right_eye_center()[0] - 0.426).abs() < 1e-4);
    }
}
