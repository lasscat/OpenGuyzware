use serde::{Deserialize, Serialize};

use crate::gim::{GfxError, Result};

/// A single textured sprite quad layer within a Gen 1.0 `.pkg` sprite cell.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PkgSpriteLayer {
    pub offset_x: i16,
    pub offset_y: i16,
    pub flags: u16,
    pub texture_page: u16,
    pub u: u16,
    pub v: u16,
    pub width: u16,
    pub height: u16,
    pub rotation: i16,
    pub scale_x_pct: u16,
    pub scale_y_pct: u16,
    pub blend_mode: u16,
}

/// A composite sprite frame/cell referencing one or more sub-quads on its companion `.gim` sheet.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PkgSpriteCell {
    pub layers: Vec<PkgSpriteLayer>,
}

/// An animation frame entry inside section 2 of a Gen 1.0 `.pkg` file.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct PkgAnimStep {
    pub cell_index: u16,
    pub duration_frames: u16,
}

/// Parsed Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) `.pkg` 2D sprite layout & animation table.
///
/// Paired with companion `.gim` texture sheets across `data/bu/`, `data/map/`, `data/system/`,
/// `data/obj/`, `data/beach/`, `data/poker/`, and `data/tdos/`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PkgSpriteSheet {
    pub cell_table_offset: u32,
    pub anim_table_offset: u32,
    pub cells: Vec<PkgSpriteCell>,
    pub anim_steps: Vec<PkgAnimStep>,
}

impl PkgSpriteSheet {
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(GfxError::InvalidGim(
                "PKG sprite sheet shorter than 16-byte header".into(),
            ));
        }
        let cell_table_offset = u32::from_le_bytes(data[0..4].try_into().unwrap());
        let anim_table_offset = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let sec1_start = cell_table_offset as usize;
        let sec2_start = anim_table_offset as usize;
        if sec1_start < 16
            || sec1_start > data.len()
            || sec2_start < sec1_start
            || sec2_start > data.len()
        {
            return Err(GfxError::InvalidGim(format!(
                "invalid PKG section offsets ({cell_table_offset}, {anim_table_offset}) for len {}",
                data.len()
            )));
        }

        let sec1 = &data[sec1_start..sec2_start];
        let mut cells = Vec::new();
        if sec1.len() >= 2 {
            let first_rel = u16::from_le_bytes([sec1[0], sec1[1]]) as usize;
            if first_rel >= 2 && first_rel.is_multiple_of(2) && first_rel <= sec1.len() {
                let cell_count = first_rel / 2;
                for i in 0..cell_count {
                    let rel = u16::from_le_bytes([sec1[i * 2], sec1[i * 2 + 1]]) as usize;
                    if rel + 2 > sec1.len() {
                        break;
                    }
                    let layer_count = u16::from_le_bytes([sec1[rel], sec1[rel + 1]]) as usize;
                    let mut layers = Vec::with_capacity(layer_count);
                    let mut pos = rel + 2;
                    for _ in 0..layer_count {
                        if pos + 24 > sec1.len() {
                            break;
                        }
                        let w = |idx: usize| -> u16 {
                            u16::from_le_bytes([sec1[pos + idx * 2], sec1[pos + idx * 2 + 1]])
                        };
                        layers.push(PkgSpriteLayer {
                            offset_x: w(0) as i16,
                            offset_y: w(1) as i16,
                            flags: w(2),
                            texture_page: w(3),
                            u: w(4),
                            v: w(5),
                            width: w(6),
                            height: w(7),
                            rotation: w(8) as i16,
                            scale_x_pct: w(9),
                            scale_y_pct: w(10),
                            blend_mode: w(11),
                        });
                        pos += 24;
                    }
                    cells.push(PkgSpriteCell { layers });
                }
            }
        }

        let mut anim_steps = Vec::new();
        let sec2 = &data[sec2_start..];
        if sec2.len() >= 4 {
            let step_count = u16::from_le_bytes([sec2[2], sec2[3]]) as usize;
            let mut pos = 4usize;
            for _ in 0..step_count {
                if pos + 20 > sec2.len() {
                    break;
                }
                let cell_index = u16::from_le_bytes([sec2[pos], sec2[pos + 1]]);
                let duration_frames = u16::from_le_bytes([sec2[pos + 2], sec2[pos + 3]]);
                anim_steps.push(PkgAnimStep {
                    cell_index,
                    duration_frames,
                });
                pos += 20;
            }
        }

        Ok(Self {
            cell_table_offset,
            anim_table_offset,
            cells,
            anim_steps,
        })
    }

    /// Returns the bounding source rectangle `(u, v, w, h)` of the primary layer of `cell_idx`.
    pub fn primary_layer(&self, cell_idx: usize) -> Option<&PkgSpriteLayer> {
        self.cells.get(cell_idx).and_then(|c| c.layers.first())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_pkg_sprite_sheet() {
        let mut buf = Vec::new();
        // Header: sec1_off = 16, sec2_off = 16 + 2 + 26 = 44
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&44u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        buf.extend_from_slice(&0u32.to_le_bytes());
        // sec1: 1 cell offset = 2
        buf.extend_from_slice(&2u16.to_le_bytes());
        // cell 0: 1 layer
        buf.extend_from_slice(&1u16.to_le_bytes());
        for w in [16u16, 0, 0, 0, 0, 0, 80, 96, 0, 100, 100, 2] {
            buf.extend_from_slice(&w.to_le_bytes());
        }
        // sec2: header + 1 step (20 bytes)
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes());
        buf.extend_from_slice(&0u16.to_le_bytes()); // cell 0
        buf.extend_from_slice(&6u16.to_le_bytes()); // 6 frames
        buf.extend_from_slice(&[0u8; 16]);

        let pkg = PkgSpriteSheet::parse(&buf).unwrap();
        assert_eq!(pkg.cells.len(), 1);
        let l = pkg.primary_layer(0).unwrap();
        assert_eq!(
            (l.offset_x, l.width, l.height, l.scale_x_pct),
            (16, 80, 96, 100)
        );
        assert_eq!(pkg.anim_steps.len(), 1);
        assert_eq!(pkg.anim_steps[0].duration_frames, 6);
    }
}
