use ogw_vfs::FontGfArchive;
use serde::{Deserialize, Serialize};

use crate::gim::{decode_gim, DecodedGim, GfxError, Result};

pub const PGF_MAGIC: &[u8; 4] = b"PGF0";

/// Parsed *Toaru Ensemble* `FONT.TAR` `.fnt` bitmap font.
#[derive(Debug, Clone)]
pub struct ToaruBitmapFont {
    pub glyph_width: u16,
    pub glyph_height: u16,
    pub bpp: u16,
    pub stride: u16,
    pub header_size: u16,
    pub pad: u16,
    pub data_size: u32,
    pub glyph_count: usize,
    raw_glyphs: Vec<u8>,
}

impl ToaruBitmapFont {
    /// Parses a `.fnt` bitmap font buffer (16-byte header + packed glyph bitmaps).
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 16 {
            return Err(GfxError::InvalidGim(
                ".fnt buffer shorter than 16 bytes".into(),
            ));
        }
        let glyph_width = u16::from_le_bytes([data[0], data[1]]);
        let glyph_height = u16::from_le_bytes([data[2], data[3]]);
        let bpp = u16::from_le_bytes([data[4], data[5]]);
        let stride = u16::from_le_bytes([data[6], data[7]]);
        let header_size = u16::from_le_bytes([data[8], data[9]]);
        let pad = u16::from_le_bytes([data[10], data[11]]);
        let data_size = u32::from_le_bytes(data[12..16].try_into().unwrap());

        if header_size < 16 || (header_size as usize) > data.len() {
            return Err(GfxError::InvalidGim(format!(
                ".fnt invalid header_size {header_size}"
            )));
        }
        if glyph_width == 0 || glyph_height == 0 || bpp == 0 || stride == 0 {
            return Err(GfxError::InvalidGim(format!(
                ".fnt invalid metrics ({glyph_width}x{glyph_height}, bpp={bpp}, stride={stride})"
            )));
        }
        if !matches!(bpp, 1 | 2 | 4 | 8) {
            return Err(GfxError::InvalidGim(format!(".fnt unsupported bpp={bpp}")));
        }

        let payload_end = (data_size as usize)
            .min(data.len())
            .max(header_size as usize);
        let payload = &data[header_size as usize..payload_end];
        let stride_sz = stride as usize;
        let glyph_count = payload.len() / stride_sz;

        Ok(Self {
            glyph_width,
            glyph_height,
            bpp,
            stride,
            header_size,
            pad,
            data_size,
            glyph_count,
            raw_glyphs: payload.to_vec(),
        })
    }

    /// Returns the raw packed bytes for `glyph_index`, if in bounds.
    pub fn glyph_bytes(&self, index: usize) -> Option<&[u8]> {
        let s = self.stride as usize;
        let start = index.checked_mul(s)?;
        let end = start.checked_add(s)?;
        self.raw_glyphs.get(start..end)
    }

    /// Renders a glyph into a tightly packed `glyph_width * glyph_height` 8-bit alpha mask (`0..=255`).
    pub fn render_glyph_alpha(&self, index: usize) -> Option<Vec<u8>> {
        let raw = self.glyph_bytes(index)?;
        let w = self.glyph_width as usize;
        let h = self.glyph_height as usize;
        let bpp = self.bpp as usize;
        let row_bytes = (w * bpp).div_ceil(8);
        let mask = (1u8 << bpp) - 1;
        let scale = 255u16 / (mask as u16);

        let mut out = vec![0u8; w * h];
        for y in 0..h {
            let row_off = y * row_bytes;
            for x in 0..w {
                let bit_off = x * bpp;
                let byte_idx = row_off + bit_off / 8;
                let bit_shift = bit_off % 8;
                if byte_idx >= raw.len() {
                    continue;
                }
                let val = (raw[byte_idx] >> bit_shift) & mask;
                out[y * w + x] = ((val as u16) * scale) as u8;
            }
        }
        Some(out)
    }
}

/// Parsed header of a Sony PSP `PGF0` font file (e.g. *Anohana*'s `FONT00.PGF`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PgfFontHeader {
    pub header_offset: u16,
    pub header_size: u16,
    pub revision: u32,
    pub version: u32,
    pub charmap_len: u32,
    pub charptr_len: u32,
    pub charmap_bpe: u32,
    pub charptr_bpe: u32,
    pub bpp: u8,
    pub h_size: u32,
    pub v_size: u32,
    pub h_res: u32,
    pub v_res: u32,
    pub font_name: String,
    pub font_style: String,
    pub first_glyph: u16,
    pub last_glyph: u16,
}

impl PgfFontHeader {
    /// Parses and validates a Sony PSP `PGF0` font header.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.len() < 0xB8 {
            return Err(GfxError::InvalidGim(
                "PGF0 header shorter than 0xB8 bytes".into(),
            ));
        }
        if &data[4..8] != PGF_MAGIC {
            return Err(GfxError::InvalidGim(format!(
                "expected PGF0 magic at offset 4, got {:02X?}",
                &data[4..8]
            )));
        }

        let header_offset = u16::from_le_bytes([data[0], data[1]]);
        let header_size = u16::from_le_bytes([data[2], data[3]]);
        let revision = u32::from_le_bytes(data[8..12].try_into().unwrap());
        let version = u32::from_le_bytes(data[12..16].try_into().unwrap());
        let charmap_len = u32::from_le_bytes(data[16..20].try_into().unwrap());
        let charptr_len = u32::from_le_bytes(data[20..24].try_into().unwrap());
        let charmap_bpe = u32::from_le_bytes(data[24..28].try_into().unwrap());
        let charptr_bpe = u32::from_le_bytes(data[28..32].try_into().unwrap());
        let bpp = data[34];
        let h_size = u32::from_le_bytes(data[36..40].try_into().unwrap());
        let v_size = u32::from_le_bytes(data[40..44].try_into().unwrap());
        let h_res = u32::from_le_bytes(data[44..48].try_into().unwrap());
        let v_res = u32::from_le_bytes(data[48..52].try_into().unwrap());

        let font_name = cstr_ascii(&data[0x35..0x75]);
        let font_style = cstr_ascii(&data[0x75..0xB5]);
        let first_glyph = u16::from_le_bytes([data[0xB6], data[0xB7]]);
        let last_glyph = if data.len() >= 0xBA {
            u16::from_le_bytes([data[0xB8], data[0xB9]])
        } else {
            0
        };

        Ok(Self {
            header_offset,
            header_size,
            revision,
            version,
            charmap_len,
            charptr_len,
            charmap_bpe,
            charptr_bpe,
            bpp,
            h_size,
            v_size,
            h_res,
            v_res,
            font_name,
            font_style,
            first_glyph,
            last_glyph,
        })
    }
}

fn cstr_ascii(slice: &[u8]) -> String {
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

/// Decoded atlas pages + glyph lookup table bridged from *Henneko*'s `USRDIR/Font.gf`.
#[derive(Debug, Clone)]
pub struct FontGfAtlasSet {
    pub atlases: Vec<DecodedGim>,
    pub glyphs: Vec<ogw_vfs::FontGfGlyph>,
}

impl FontGfAtlasSet {
    /// Decodes every `MIG.00.1PSP` or Sony PhyreEngine `PHYR` atlas page in `archive`
    /// and retains its glyph table.
    pub fn from_archive(archive: &FontGfArchive<'_>) -> Result<Self> {
        let mut atlases = Vec::with_capacity(archive.atlas_count());
        for page in 0..archive.atlas_count() {
            let bytes = archive.atlas_bytes(page)?;
            let decoded = if crate::phyre_tex::is_phyre(bytes) {
                crate::phyre_tex::decode_phyre_texture_as_gim(bytes)?
            } else if ogw_vfs::is_gzip(bytes) {
                let dec = ogw_vfs::maybe_gunzip(bytes)?;
                if crate::phyre_tex::is_phyre(&dec) {
                    crate::phyre_tex::decode_phyre_texture_as_gim(&dec)?
                } else {
                    decode_gim(&dec)?
                }
            } else {
                decode_gim(bytes)?
            };
            atlases.push(decoded);
        }
        Ok(Self {
            atlases,
            glyphs: archive.glyphs().to_vec(),
        })
    }

    /// Looks up a Unicode character, returning `(page, x, y, w, h, atlas)`.
    pub fn lookup(&self, ch: char) -> Option<(u16, u16, u16, u8, u8, &DecodedGim)> {
        let code = u16::try_from(ch as u32).ok()?;
        self.lookup_u16(code)
    }

    /// Looks up a UTF-16 code unit, returning `(page, x, y, w, h, atlas)`.
    pub fn lookup_u16(&self, code: u16) -> Option<(u16, u16, u16, u8, u8, &DecodedGim)> {
        let g = self
            .glyphs
            .binary_search_by_key(&code, |g| g.utf16_code)
            .ok()
            .map(|i| &self.glyphs[i])
            .or_else(|| self.glyphs.iter().find(|g| g.utf16_code == code))?;
        let atlas = self.atlases.get(g.page as usize)?;
        Some((g.page, g.x, g.y, g.width, g.height, atlas))
    }
}

/// Builds a synthetic *Toaru Ensemble* `.fnt` font buffer for ROM-free tests.
pub fn build_synthetic_toaru_font(
    w: u16,
    h: u16,
    bpp: u16,
    stride: u16,
    glyph_data: &[u8],
) -> Vec<u8> {
    let data_size = (16 + glyph_data.len()) as u32;
    let mut out = Vec::with_capacity(data_size as usize);
    out.extend_from_slice(&w.to_le_bytes());
    out.extend_from_slice(&h.to_le_bytes());
    out.extend_from_slice(&bpp.to_le_bytes());
    out.extend_from_slice(&stride.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(glyph_data);
    out
}

/// Builds a synthetic Sony `PGF0` font header buffer for ROM-free tests.
pub fn build_synthetic_pgf_header(
    revision: u32,
    version: u32,
    font_name: &str,
    font_style: &str,
    charmap_len: u32,
    charptr_len: u32,
) -> Vec<u8> {
    let mut buf = vec![0u8; 0x188];
    buf[2..4].copy_from_slice(&(0x188u16).to_le_bytes());
    buf[4..8].copy_from_slice(PGF_MAGIC);
    buf[8..12].copy_from_slice(&revision.to_le_bytes());
    buf[12..16].copy_from_slice(&version.to_le_bytes());
    buf[16..20].copy_from_slice(&charmap_len.to_le_bytes());
    buf[20..24].copy_from_slice(&charptr_len.to_le_bytes());
    buf[24..28].copy_from_slice(&13u32.to_le_bytes());
    buf[28..32].copy_from_slice(&18u32.to_le_bytes());
    buf[34] = 4;
    let nb = font_name.as_bytes();
    buf[0x35..0x35 + nb.len().min(63)].copy_from_slice(&nb[..nb.len().min(63)]);
    let sb = font_style.as_bytes();
    buf[0x75..0x75 + sb.len().min(63)].copy_from_slice(&sb[..sb.len().min(63)]);
    buf[0xB6..0xB8].copy_from_slice(&1u16.to_le_bytes());
    buf[0xB8..0xBA].copy_from_slice(&(charmap_len.min(u16::MAX as u32) as u16).to_le_bytes());
    buf
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_vfs::{build_synthetic_font_gf, FontGfGlyph};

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
    fn parses_toaru_bitmap_font_and_renders_alpha() {
        // 8x2 4bpp glyph (row stride = 4 B, total 8 B)
        let glyph = [0xF0, 0x05, 0x00, 0x00, 0x0A, 0x00, 0x00, 0x0F];
        let raw = build_synthetic_toaru_font(8, 2, 4, 8, &glyph);
        let font = ToaruBitmapFont::parse(&raw).unwrap();
        assert_eq!(font.glyph_count, 1);
        let alpha = font.render_glyph_alpha(0).unwrap();
        assert_eq!(alpha[0], 0);
        assert_eq!(alpha[1], 255);
        assert_eq!(alpha[2], 5 * 17);
        assert_eq!(alpha[8], 10 * 17);
        assert_eq!(alpha[14], 255);
        assert_eq!(alpha[15], 0);
    }

    #[test]
    fn parses_synthetic_pgf0_header() {
        let raw = build_synthetic_pgf_header(2, 6, "DFMinchoP-W5", "Regular", 65509, 7515);
        let hdr = PgfFontHeader::parse(&raw).unwrap();
        assert_eq!(hdr.revision, 2);
        assert_eq!(hdr.version, 6);
        assert_eq!(hdr.font_name, "DFMinchoP-W5");
        assert_eq!(hdr.font_style, "Regular");
        assert_eq!(hdr.charmap_len, 65509);
        assert_eq!(hdr.charptr_len, 7515);
        assert_eq!(hdr.bpp, 4);
    }

    #[test]
    fn bridges_font_gf_archive_to_decoded_atlases() {
        let atlas0 = make_rgba8888_gim(2, 2, [255, 255, 255, 255]);
        let glyphs = [FontGfGlyph {
            utf16_code: '猫' as u16,
            page: 0,
            x: 1,
            y: 0,
            width: 20,
            height: 20,
        }];
        let raw = build_synthetic_font_gf(&[&atlas0], &glyphs);
        let archive = FontGfArchive::parse(&raw).unwrap();
        let set = FontGfAtlasSet::from_archive(&archive).unwrap();
        let (page, x, y, w, h, atlas) = set.lookup('猫').unwrap();
        assert_eq!((page, x, y, w, h), (0, 1, 0, 20, 20));
        assert_eq!(atlas.width, 2);
        assert_eq!(atlas.height, 2);
    }

    #[test]
    fn bridges_font_gf_archive_with_phyre_dxt5_page() {
        // 4x4 DXT5 block: solid opaque red (a0=255, a1=255, all idx 0; c0=0xF800, c1=0xF800)
        let mut dxt5 = [0u8; 16];
        dxt5[0] = 255;
        dxt5[1] = 255;
        dxt5[8..10].copy_from_slice(&0xF800u16.to_le_bytes());
        dxt5[10..12].copy_from_slice(&0xF800u16.to_le_bytes());
        let atlas0 = crate::phyre_tex::build_synthetic_phyre_texture(
            4,
            4,
            crate::phyre_tex::CELL_GCM_TEXTURE_COMPRESSED_DXT45,
            0,
            0,
            "DXT5",
            &dxt5,
        );
        let glyphs = [FontGfGlyph {
            utf16_code: '犬' as u16,
            page: 0,
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        }];
        let raw = build_synthetic_font_gf(&[&atlas0], &glyphs);
        let archive = FontGfArchive::parse(&raw).unwrap();
        let set = FontGfAtlasSet::from_archive(&archive).unwrap();
        let (page, x, y, w, h, atlas) = set.lookup('犬').unwrap();
        assert_eq!((page, x, y, w, h), (0, 0, 0, 4, 4));
        assert_eq!(atlas.width, 4);
        assert_eq!(atlas.height, 4);
        assert_eq!(atlas.pixel_format, crate::gim::GimPixelFormat::Dxt5);
        assert_eq!(&atlas.rgba[0..4], &[255, 0, 0, 255]);
    }
}
