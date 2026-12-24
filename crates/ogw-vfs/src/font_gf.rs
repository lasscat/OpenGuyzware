use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};

pub const FONT_GF_MAGIC: &[u8; 4] = b"FONT";

/// Single 10-byte glyph entry inside a Gen 2.2 `USRDIR/Font.gf` archive.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct FontGfGlyph {
    pub utf16_code: u16,
    pub page: u16,
    pub x: u16,
    pub y: u16,
    pub width: u8,
    pub height: u8,
}

/// Pure-Rust reader for Gen 2.2 `PSP_GAME/USRDIR/Font.gf` (`FONT` magic).
///
/// Header (`0x00..`):
/// - `magic`: `b"FONT"`
/// - `total_size`: `u32le`
/// - `section_count`: `u32le`
/// - `reserved`: `u32le`
/// - `section_count` descriptors of `(offset: u32le, size: u32le)`
///
/// Sections `0..section_count - 1` contain uncompressed `MIG.00.1PSP` glyph atlas pages,
/// and the final section contains `10`-byte [`FontGfGlyph`] records.
#[derive(Debug, Clone)]
pub struct FontGfArchive<'a> {
    data: &'a [u8],
    pub total_size: u32,
    pub reserved: u32,
    atlas_ranges: Vec<(usize, usize)>,
    glyphs: Vec<FontGfGlyph>,
}

impl<'a> FontGfArchive<'a> {
    /// Returns true if `data` begins with the `FONT` magic header.
    pub fn is_font_gf(data: &[u8]) -> bool {
        data.len() >= 16 && &data[0..4] == FONT_GF_MAGIC
    }

    /// Parses a `Font.gf` archive from `data`.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(VfsError::InvalidFontGf(
                "buffer shorter than 16 bytes".into(),
            ));
        }
        if &data[0..4] != FONT_GF_MAGIC {
            return Err(VfsError::InvalidFontGf(format!(
                "expected FONT magic, got {:02X?}",
                &data[0..4]
            )));
        }

        let total_size = u32::from_le_bytes(data[4..8].try_into().unwrap());
        let section_count = u32::from_le_bytes(data[8..12].try_into().unwrap()) as usize;
        let reserved = u32::from_le_bytes(data[12..16].try_into().unwrap());

        if section_count == 0 {
            return Err(VfsError::InvalidFontGf("section_count is 0".into()));
        }

        let table_end = 16usize
            .checked_add(
                section_count
                    .checked_mul(8)
                    .ok_or_else(|| VfsError::InvalidFontGf("section table overflow".into()))?,
            )
            .ok_or_else(|| VfsError::InvalidFontGf("section table overflow".into()))?;
        if table_end > data.len() {
            return Err(VfsError::InvalidFontGf(format!(
                "section table end 0x{table_end:x} exceeds buffer len 0x{:x}",
                data.len()
            )));
        }

        let mut sections = Vec::with_capacity(section_count);
        for i in 0..section_count {
            let base = 16 + i * 8;
            let off = u32::from_le_bytes(data[base..base + 4].try_into().unwrap()) as usize;
            let size = u32::from_le_bytes(data[base + 4..base + 8].try_into().unwrap()) as usize;
            let end = off
                .checked_add(size)
                .ok_or_else(|| VfsError::InvalidFontGf("section offset overflow".into()))?;
            if end > data.len() {
                return Err(VfsError::InvalidFontGf(format!(
                    "section {i} [0x{off:x}..0x{end:x}] exceeds buffer len 0x{:x}",
                    data.len()
                )));
            }
            sections.push((off, size));
        }

        let (glyph_off, glyph_size) = sections.pop().unwrap();
        if glyph_size % 10 != 0 {
            return Err(VfsError::InvalidFontGf(format!(
                "glyph table size {glyph_size} is not a multiple of 10"
            )));
        }

        let glyph_count = glyph_size / 10;
        let mut glyphs = Vec::with_capacity(glyph_count);
        for i in 0..glyph_count {
            let base = glyph_off + i * 10;
            glyphs.push(FontGfGlyph {
                utf16_code: u16::from_le_bytes(data[base..base + 2].try_into().unwrap()),
                page: u16::from_le_bytes(data[base + 2..base + 4].try_into().unwrap()),
                x: u16::from_le_bytes(data[base + 4..base + 6].try_into().unwrap()),
                y: u16::from_le_bytes(data[base + 6..base + 8].try_into().unwrap()),
                width: data[base + 8],
                height: data[base + 9],
            });
        }

        Ok(Self {
            data,
            total_size,
            reserved,
            atlas_ranges: sections,
            glyphs,
        })
    }

    pub fn atlas_count(&self) -> usize {
        self.atlas_ranges.len()
    }

    pub fn section_count(&self) -> usize {
        self.atlas_ranges.len() + 1
    }

    pub fn atlas_bytes(&self, page: usize) -> Result<&'a [u8]> {
        let &(off, size) = self
            .atlas_ranges
            .get(page)
            .ok_or_else(|| VfsError::OutOfBounds(format!("Font.gf atlas page {page}")))?;
        Ok(&self.data[off..off + size])
    }

    pub fn atlases(&self) -> Vec<&'a [u8]> {
        self.atlas_ranges
            .iter()
            .map(|&(off, size)| &self.data[off..off + size])
            .collect()
    }

    pub fn glyphs(&self) -> &[FontGfGlyph] {
        &self.glyphs
    }

    pub fn find_glyph_u16(&self, code: u16) -> Option<&FontGfGlyph> {
        self.glyphs
            .binary_search_by_key(&code, |g| g.utf16_code)
            .ok()
            .map(|idx| &self.glyphs[idx])
            .or_else(|| self.glyphs.iter().find(|g| g.utf16_code == code))
    }

    pub fn find_glyph(&self, ch: char) -> Option<&FontGfGlyph> {
        let code = u16::try_from(ch as u32).ok()?;
        self.find_glyph_u16(code)
    }
}

/// Builds a synthetic `Font.gf` archive in memory (for unit tests).
pub fn build_synthetic_font_gf(atlases: &[&[u8]], glyphs: &[FontGfGlyph]) -> Vec<u8> {
    let section_count = atlases.len() + 1;
    let table_end = 16 + section_count * 8;
    let mut cursor = table_end.div_ceil(16) * 16;

    let mut descriptors = Vec::with_capacity(section_count);
    let mut body = Vec::new();
    let body_start = cursor;

    for atlas in atlases {
        descriptors.push((cursor as u32, atlas.len() as u32));
        body.extend_from_slice(atlas);
        cursor += atlas.len();
    }

    let glyph_bytes_len = glyphs.len() * 10;
    descriptors.push((cursor as u32, glyph_bytes_len as u32));
    for g in glyphs {
        body.extend_from_slice(&g.utf16_code.to_le_bytes());
        body.extend_from_slice(&g.page.to_le_bytes());
        body.extend_from_slice(&g.x.to_le_bytes());
        body.extend_from_slice(&g.y.to_le_bytes());
        body.push(g.width);
        body.push(g.height);
    }

    let total_size = body_start + body.len();
    let mut out = vec![0u8; total_size];
    out[0..4].copy_from_slice(FONT_GF_MAGIC);
    out[4..8].copy_from_slice(&(total_size as u32).to_le_bytes());
    out[8..12].copy_from_slice(&(section_count as u32).to_le_bytes());
    out[12..16].copy_from_slice(&0u32.to_le_bytes());

    for (i, (off, sz)) in descriptors.iter().enumerate() {
        let base = 16 + i * 8;
        out[base..base + 4].copy_from_slice(&off.to_le_bytes());
        out[base + 4..base + 8].copy_from_slice(&sz.to_le_bytes());
    }
    out[body_start..].copy_from_slice(&body);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_synthetic_font_gf() {
        let glyphs = vec![
            FontGfGlyph {
                utf16_code: b'A' as u16,
                page: 0,
                x: 0,
                y: 0,
                width: 10,
                height: 20,
            },
            FontGfGlyph {
                utf16_code: '猫' as u16,
                page: 1,
                x: 20,
                y: 40,
                width: 20,
                height: 20,
            },
        ];
        let raw = build_synthetic_font_gf(&[b"ATLAS0", b"ATLAS1"], &glyphs);
        let font = FontGfArchive::parse(&raw).unwrap();
        assert_eq!(font.section_count(), 3);
        assert_eq!(font.atlas_count(), 2);
        assert_eq!(font.atlas_bytes(0).unwrap(), b"ATLAS0");
        assert_eq!(font.atlas_bytes(1).unwrap(), b"ATLAS1");
        assert_eq!(font.glyphs().len(), 2);
        assert_eq!(font.find_glyph('A'), Some(&glyphs[0]));
        assert_eq!(font.find_glyph('猫'), Some(&glyphs[1]));
    }
}
