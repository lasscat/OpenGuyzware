use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};

use crate::error::{MotionPortraitError, Result};

pub const FGEO2_MAGIC: &[u8; 4] = b"GEO2";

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
    }
}
