use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};
use crate::runtime::RenderMesh;

pub const FGEO2_MAGIC: &[u8; 4] = b"GEO2";
/// Sentinel texture key instructing `SceneCompositor` to bind its built-in 1×1 solid white texture.
pub const FGEO2_SOLID_TEXTURE_KEY: &str = "__ogw_solid_white__";

/// Single 2D line segment `[x0, y0, x1, y1]` inside `.fgeo2`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fgeo2Segment {
    pub x0: u16,
    pub y0: u16,
    pub x1: u16,
    pub y1: u16,
}

/// Parsed `.fgeo2` 2D geometry / stage collision file (471/471 verified in Toradora).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Fgeo2Geometry {
    pub version_bytes: [u8; 4],
    pub crc32: u32,
    pub segments: Vec<Fgeo2Segment>,
}

impl Fgeo2Geometry {
    /// Parses a raw or gzipped `.fgeo2` file.
    pub fn parse(input: &[u8]) -> Result<Self> {
        let data = maybe_gunzip(input)?;
        if data.len() < 24 {
            return Err(MotionPortraitError::InvalidFgeo2(format!(
                "file too short ({} bytes, need >= 24)",
                data.len()
            )));
        }
        if &data[0..4] != FGEO2_MAGIC {
            return Err(MotionPortraitError::InvalidFgeo2(format!(
                "invalid magic {:?}",
                &data[0..4]
            )));
        }

        let version_bytes: [u8; 4] = data[4..8].try_into().unwrap();
        let crc32 = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let payload_size = u32::from_le_bytes(data[12..16].try_into().unwrap()) as usize;
        let segment_count = u16::from_le_bytes(data[22..24].try_into().unwrap()) as usize;

        if 24 + payload_size != data.len() {
            return Err(MotionPortraitError::InvalidFgeo2(format!(
                "payload_size mismatch: header {payload_size}, actual {}",
                data.len() - 24
            )));
        }
        if segment_count * 8 != payload_size {
            return Err(MotionPortraitError::InvalidFgeo2(format!(
                "segment_count {segment_count} * 8 != payload_size {payload_size}"
            )));
        }

        let mut segments = Vec::with_capacity(segment_count);
        for i in 0..segment_count {
            let b = 24 + i * 8;
            segments.push(Fgeo2Segment {
                x0: u16::from_le_bytes(data[b..b + 2].try_into().unwrap()),
                y0: u16::from_le_bytes(data[b + 2..b + 4].try_into().unwrap()),
                x1: u16::from_le_bytes(data[b + 4..b + 6].try_into().unwrap()),
                y1: u16::from_le_bytes(data[b + 6..b + 8].try_into().unwrap()),
            });
        }

        Ok(Self {
            version_bytes,
            crc32,
            segments,
        })
    }

    /// Computes `[min_x, min_y, max_x, max_y]` bounding box of all segments.
    pub fn bounds(&self) -> Option<[u16; 4]> {
        let first = self.segments.first()?;
        let mut min_x = first.x0.min(first.x1);
        let mut min_y = first.y0.min(first.y1);
        let mut max_x = first.x0.max(first.x1);
        let mut max_y = first.y0.max(first.y1);
        for s in &self.segments[1..] {
            min_x = min_x.min(s.x0).min(s.x1);
            min_y = min_y.min(s.y0).min(s.y1);
            max_x = max_x.max(s.x0).max(s.x1);
            max_y = max_y.max(s.y0).max(s.y1);
        }
        Some([min_x, min_y, max_x, max_y])
    }

    /// Projects this `.fgeo2` 2D stage geometry onto a turntable-rotated perspective floor stage
    /// prop mesh inside `viewport` (`[x, y, w, h]` in virtual `480×272` space) ready to render
    /// behind 3D `.fmdl` character rigs in the Toradora Card Viewer and `OP 800..823` scenes.
    pub fn build_stage_prop_mesh(
        &self,
        name: &str,
        viewport: [f32; 4],
        orbit_yaw_deg: f32,
        distance: f32,
    ) -> RenderMesh {
        let mut positions = Vec::new();
        let mut depths = Vec::new();
        let mut uvs = Vec::new();
        let mut indices = Vec::new();

        let Some([min_x, min_y, max_x, max_y]) = self.bounds() else {
            return RenderMesh {
                name: name.to_string(),
                texture_key: FGEO2_SOLID_TEXTURE_KEY.to_string(),
                positions,
                depths,
                uvs,
                indices,
                draw_order: -100,
                opacity: 0.45,
                cull_backface: false,
                depth_test: true,
                depth_write: false,
            };
        };

        let span_x = (f32::from(max_x.saturating_sub(min_x))).max(1.0);
        let span_y = (f32::from(max_y.saturating_sub(min_y))).max(1.0);
        let mid_x = (f32::from(min_x) + f32::from(max_x)) * 0.5;
        let mid_y = (f32::from(min_y) + f32::from(max_y)) * 0.5;
        let norm_scale = 1.65 / span_x.max(span_y);

        let (sy, cy) = orbit_yaw_deg.to_radians().sin_cos();
        let [vp_x, vp_y, vp_w, vp_h] = viewport;
        let aspect = (vp_w / vp_h.max(1.0)).max(0.1);
        let fov_f = 1.0 / (36.0f32.to_radians() * 0.5).tan();
        let cam_dist = distance.clamp(1.2, 8.0);
        let target_y = 0.92f32;
        let near = 0.2f32;
        let far = 20.0f32;
        let half_thick = 1.25f32;

        let project = |gx: u16, gy: u16| -> Option<([f32; 2], f32)> {
            // Map 2D stage geometry onto horizontal floor plane (y = 0.0) around character feet
            let wx = (f32::from(gx) - mid_x) * norm_scale;
            let wz = (f32::from(gy) - mid_y) * norm_scale;
            let wy = 0.02f32;

            let rx = wx * cy + wz * sy;
            let rz = -wx * sy + wz * cy;
            let ry = wy - target_y;
            let cz = cam_dist - rz;
            if cz <= near + 0.05 {
                return None;
            }
            let ndc_x = (rx * fov_f / aspect) / cz;
            let ndc_y = (ry * fov_f) / cz;
            let sx = vp_x + (ndc_x * 0.5 + 0.5) * vp_w;
            let sy_px = vp_y + (0.5 - ndc_y * 0.5) * vp_h;
            let depth = ((cz - near) / (far - near)).clamp(0.0, 0.99);
            Some(([sx, sy_px], depth))
        };

        // Limit segments cleanly so u16 vertex index never overflows even on huge stage files
        for seg in self.segments.iter().take(4096) {
            let (Some((p0, d0)), Some((p1, d1))) =
                (project(seg.x0, seg.y0), project(seg.x1, seg.y1))
            else {
                continue;
            };
            let dx = p1[0] - p0[0];
            let dy = p1[1] - p0[1];
            let len = (dx * dx + dy * dy).sqrt();
            if len < 0.25 {
                continue;
            }
            let nx = (-dy / len) * half_thick;
            let ny = (dx / len) * half_thick;

            let base = positions.len() as u16;
            if base as usize + 4 >= u16::MAX as usize {
                break;
            }
            positions.extend_from_slice(&[
                [p0[0] + nx, p0[1] + ny],
                [p0[0] - nx, p0[1] - ny],
                [p1[0] - nx, p1[1] - ny],
                [p1[0] + nx, p1[1] + ny],
            ]);
            depths.extend_from_slice(&[d0, d0, d1, d1]);
            uvs.extend_from_slice(&[[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]]);
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }

        RenderMesh {
            name: name.to_string(),
            texture_key: FGEO2_SOLID_TEXTURE_KEY.to_string(),
            positions,
            depths,
            uvs,
            indices,
            draw_order: -100,
            opacity: 0.48,
            cull_backface: false,
            depth_test: true,
            depth_write: false,
        }
    }
}

/// Builds a synthetic `.fgeo2` buffer for unit testing.
pub fn build_synthetic_fgeo2(segments: &[Fgeo2Segment]) -> Vec<u8> {
    let payload_size = segments.len() * 8;
    let mut out = Vec::with_capacity(24 + payload_size);
    out.extend_from_slice(FGEO2_MAGIC);
    out.extend_from_slice(&[0x00, 0x56, 0xC2, 0x3E]);
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(payload_size as u32).to_le_bytes());
    out.extend_from_slice(&[0u8; 6]);
    out.extend_from_slice(&(segments.len() as u16).to_le_bytes());
    for s in segments {
        out.extend_from_slice(&s.x0.to_le_bytes());
        out.extend_from_slice(&s.y0.to_le_bytes());
        out.extend_from_slice(&s.x1.to_le_bytes());
        out.extend_from_slice(&s.y1.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_fgeo2_and_computes_bounds() {
        let segs = [
            Fgeo2Segment {
                x0: 0,
                y0: 10,
                x1: 200,
                y1: 10,
            },
            Fgeo2Segment {
                x0: 200,
                y0: 10,
                x1: 480,
                y1: 64,
            },
        ];
        let raw = build_synthetic_fgeo2(&segs);
        let geo = Fgeo2Geometry::parse(&raw).unwrap();
        assert_eq!(geo.segments.len(), 2);
        assert_eq!(geo.bounds(), Some([0, 10, 480, 64]));

        let mesh = geo.build_stage_prop_mesh("stage_prop", [40.0, 0.0, 400.0, 272.0], 25.0, 3.1);
        assert_eq!(mesh.texture_key, FGEO2_SOLID_TEXTURE_KEY);
        assert_eq!(mesh.positions.len(), 8);
        assert_eq!(mesh.indices.len(), 12);
        assert_eq!(mesh.draw_order, -100);
    }
}
