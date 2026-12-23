use std::io::Read;

use flate2::read::GzDecoder;
use serde::{Deserialize, Serialize};

use crate::error::{Live2dError, Result};

/// Named normalized hit rectangle (`[x, y, w, h]` in `0.0..=1.0` space) for optional O.I.S. metadata.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HitRegion {
    pub name: String,
    pub rect: [f32; 4],
}

/// Parsed `hit*.txt` hitbox / O.I.S. interaction mask.
///
/// Supports both:
/// - Oreimo's verified `32×33` ASCII binary hit-grid masks (`0`/`1` rows in `block_data/hit00..62.txt`).
/// - Optional named rectangular hit regions (`NAME=x,y,w,h`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HitMask {
    pub width: usize,
    pub height: usize,
    /// Row-major binary hit cells (`cells.len() == width * height`).
    pub cells: Vec<bool>,
    pub regions: Vec<HitRegion>,
}

impl HitMask {
    /// Parses a `hit*.txt` buffer (raw ASCII/UTF-8 or gzip-compressed).
    pub fn parse(data: &[u8]) -> Result<Self> {
        let owned;
        let bytes: &[u8] = if data.len() >= 2 && data[0] == 0x1F && data[1] == 0x8B {
            let mut dec = GzDecoder::new(data);
            let mut buf = Vec::new();
            dec.read_to_end(&mut buf)?;
            owned = buf;
            &owned
        } else {
            data
        };

        let text = std::str::from_utf8(bytes)
            .map_err(|e| Live2dError::InvalidHitFile(format!("invalid UTF-8: {e}")))?;

        let mut grid_rows: Vec<Vec<bool>> = Vec::new();
        let mut regions: Vec<HitRegion> = Vec::new();

        for (line_no, raw_line) in text.lines().enumerate() {
            let line = raw_line.trim().trim_start_matches('\u{FEFF}');
            if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
                continue;
            }
            if line.bytes().all(|b| b == b'0' || b == b'1') {
                grid_rows.push(line.bytes().map(|b| b == b'1').collect());
            } else if let Some((name, coords)) = line.split_once('=') {
                let nums: Vec<f32> = coords
                    .split(',')
                    .filter_map(|t| t.trim().parse::<f32>().ok())
                    .collect();
                if nums.len() == 4 {
                    regions.push(HitRegion {
                        name: name.trim().to_string(),
                        rect: [nums[0], nums[1], nums[2], nums[3]],
                    });
                } else {
                    return Err(Live2dError::InvalidHitFile(format!(
                        "line {}: expected 4 comma-separated floats for region {name:?}",
                        line_no + 1
                    )));
                }
            } else {
                return Err(Live2dError::InvalidHitFile(format!(
                    "line {}: unrecognized hit mask line {:?}",
                    line_no + 1,
                    line
                )));
            }
        }

        if grid_rows.is_empty() && regions.is_empty() {
            return Err(Live2dError::InvalidHitFile(
                "file contains neither binary hit-grid rows nor hit regions".into(),
            ));
        }

        let width = grid_rows.first().map_or(0, Vec::len);
        let height = grid_rows.len();
        let mut cells = Vec::with_capacity(width * height);
        for (row_idx, row) in grid_rows.into_iter().enumerate() {
            if row.len() != width {
                return Err(Live2dError::InvalidHitFile(format!(
                    "inconsistent hit-grid row {row_idx} width {} (expected {width})",
                    row.len()
                )));
            }
            cells.extend(row);
        }

        Ok(Self {
            width,
            height,
            cells,
            regions,
        })
    }

    /// Number of active (`'1'`) cells in the binary hit grid.
    pub fn active_count(&self) -> usize {
        self.cells.iter().filter(|&&c| c).count()
    }

    /// Queries an integer cell `(col, row)` in the hit grid.
    pub fn hit_test_grid(&self, col: usize, row: usize) -> bool {
        if col >= self.width || row >= self.height {
            return false;
        }
        self.cells[row * self.width + col]
    }

    /// Queries a normalized coordinate `(u, v)` in `0.0..=1.0` against the hit grid or regions.
    pub fn hit_test_normalized(&self, u: f32, v: f32) -> bool {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return false;
        }
        if self.width > 0 && self.height > 0 {
            let col = ((u * self.width as f32).floor() as usize).min(self.width - 1);
            let row = ((v * self.height as f32).floor() as usize).min(self.height - 1);
            if self.hit_test_grid(col, row) {
                return true;
            }
        }
        self.regions.iter().any(|r| {
            u >= r.rect[0]
                && u <= r.rect[0] + r.rect[2]
                && v >= r.rect[1]
                && v <= r.rect[1] + r.rect[3]
        })
    }

    /// Returns the normalized bounding box `[u_min, v_min, u_width, v_height]` of all active cells.
    pub fn bounding_box_normalized(&self) -> Option<[f32; 4]> {
        if self.width == 0 || self.height == 0 {
            return None;
        }
        let mut min_x = self.width;
        let mut max_x = 0usize;
        let mut min_y = self.height;
        let mut max_y = 0usize;
        let mut any = false;
        for y in 0..self.height {
            for x in 0..self.width {
                if self.cells[y * self.width + x] {
                    any = true;
                    min_x = min_x.min(x);
                    max_x = max_x.max(x);
                    min_y = min_y.min(y);
                    max_y = max_y.max(y);
                }
            }
        }
        if !any {
            return None;
        }
        let u0 = min_x as f32 / self.width as f32;
        let v0 = min_y as f32 / self.height as f32;
        let u1 = (max_x + 1) as f32 / self.width as f32;
        let v1 = (max_y + 1) as f32 / self.height as f32;
        Some([u0, v0, u1 - u0, v1 - v0])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_hit_grid_and_tests_coordinates() {
        let sample = b"0000\r\n0110\r\n0110\r\n0000\r\n";
        let mask = HitMask::parse(sample).unwrap();
        assert_eq!(mask.width, 4);
        assert_eq!(mask.height, 4);
        assert_eq!(mask.active_count(), 4);
        assert!(!mask.hit_test_normalized(0.1, 0.1));
        assert!(mask.hit_test_normalized(0.5, 0.5));
        assert_eq!(mask.bounding_box_normalized(), Some([0.25, 0.25, 0.5, 0.5]));
    }

    #[test]
    fn parses_named_hit_regions() {
        let sample = b"# OIS hit regions\nHEAD=0.25,0.10,0.50,0.35\nBODY=0.20,0.45,0.60,0.50\n";
        let mask = HitMask::parse(sample).unwrap();
        assert_eq!(mask.regions.len(), 2);
        assert!(mask.hit_test_normalized(0.5, 0.2));
        assert!(!mask.hit_test_normalized(0.05, 0.05));
    }
}
