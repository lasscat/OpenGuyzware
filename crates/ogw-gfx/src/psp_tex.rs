use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::gim::{swizzle_psp_bytes, unswizzle_psp_bytes, GfxError, Result};

pub const PSP_TEX_HEADER_SIZE: usize = 16;

/// Pixel format codes used in *Anohana*'s custom `.PSP` swizzled texture files.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[repr(u16)]
pub enum PspTexFormat {
    /// Direct 16-bit `RGBA4444` (`ABGR4444` little-endian), no CLUT.
    Rgba4444 = 3,
    /// `INDEX8` with 512-byte `RGBA5551` (`ABGR1555` little-endian) CLUT.
    Index8Rgba5551 = 9,
    /// `INDEX8` with 1,024-byte `RGBA8888` CLUT.
    Index8Rgba8888 = 11,
}

impl PspTexFormat {
    pub fn from_raw(raw: u16) -> Result<Self> {
        match raw {
            3 => Ok(Self::Rgba4444),
            9 => Ok(Self::Index8Rgba5551),
            11 => Ok(Self::Index8Rgba8888),
            other => Err(GfxError::UnsupportedFormat(other)),
        }
    }

    pub fn clut_size(self) -> usize {
        match self {
            Self::Rgba4444 => 0,
            Self::Index8Rgba5551 => 512,
            Self::Index8Rgba8888 => 1024,
        }
    }

    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Rgba4444 => 2,
            Self::Index8Rgba5551 | Self::Index8Rgba8888 => 1,
        }
    }
}

/// Decoded *Anohana* custom `.PSP` texture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedPspTex {
    pub width: u32,
    pub height: u32,
    pub format: PspTexFormat,
    pub id_or_hash: u16,
    pub pad0: u32,
    pub pad1: u32,
    /// Tightly packed `RGBA8888` pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
}

impl DecodedPspTex {
    /// Returns a cropped sub-rectangle `(x, y, width, height)` in tightly packed `RGBA8888`.
    pub fn crop(&self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        let end_x = x
            .checked_add(width)
            .ok_or_else(|| GfxError::InvalidGim(".PSP crop X overflow".into()))?;
        let end_y = y
            .checked_add(height)
            .ok_or_else(|| GfxError::InvalidGim(".PSP crop Y overflow".into()))?;
        if width == 0 || height == 0 || end_x > self.width || end_y > self.height {
            return Err(GfxError::InvalidGim(format!(
                ".PSP crop ({x},{y},{width}x{height}) out of bounds for {}x{}",
                self.width, self.height
            )));
        }
        let src_stride = (self.width as usize) * 4;
        let dst_stride = (width as usize) * 4;
        let mut rgba = vec![0u8; dst_stride * (height as usize)];
        for row in 0..(height as usize) {
            let src_start = ((y as usize) + row) * src_stride + (x as usize) * 4;
            let dst_start = row * dst_stride;
            rgba[dst_start..dst_start + dst_stride]
                .copy_from_slice(&self.rgba[src_start..src_start + dst_stride]);
        }
        Ok(Self {
            width,
            height,
            format: self.format,
            id_or_hash: self.id_or_hash,
            pad0: self.pad0,
            pad1: self.pad1,
            rgba,
        })
    }

    pub fn save_png(&self, path: impl AsRef<Path>) -> Result<()> {
        let file = File::create(path)?;
        let writer = BufWriter::new(file);
        let mut encoder = png::Encoder::new(writer, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut png_writer = encoder.write_header()?;
        png_writer.write_image_data(&self.rgba)?;
        Ok(())
    }
}

/// Decodes an *Anohana* `.PSP` swizzled texture into tightly packed `RGBA8888` pixels.
///
/// Header (16 bytes): `u16le fmt`, `u16le width`, `u16le height`, `u16le id_or_hash`,
/// `u32le pad0`, `u32le pad1` (typically `0xCDCDCDCD`).
pub fn decode_psp_tex(data: &[u8]) -> Result<DecodedPspTex> {
    if data.len() < PSP_TEX_HEADER_SIZE {
        return Err(GfxError::InvalidGim(format!(
            ".PSP texture shorter than {PSP_TEX_HEADER_SIZE} bytes"
        )));
    }
    let fmt_raw = u16::from_le_bytes([data[0], data[1]]);
    let format = PspTexFormat::from_raw(fmt_raw)?;
    let width = u16::from_le_bytes([data[2], data[3]]) as usize;
    let height = u16::from_le_bytes([data[4], data[5]]) as usize;
    let id_or_hash = u16::from_le_bytes([data[6], data[7]]);
    let pad0 = u32::from_le_bytes(data[8..12].try_into().unwrap());
    let pad1 = u32::from_le_bytes(data[12..16].try_into().unwrap());

    if width == 0 || height == 0 {
        return Err(GfxError::InvalidGim(format!(
            ".PSP texture has zero dimension ({width}x{height})"
        )));
    }

    let clut_size = format.clut_size();
    let pix_off = PSP_TEX_HEADER_SIZE + clut_size;
    if data.len() < pix_off {
        return Err(GfxError::InvalidGim(format!(
            ".PSP texture truncated before pixel data (need {pix_off}, have {})",
            data.len()
        )));
    }

    let clut_raw = &data[PSP_TEX_HEADER_SIZE..pix_off];
    let swiz_pixels = &data[pix_off..];
    let stride = width
        .checked_mul(format.bytes_per_pixel())
        .ok_or_else(|| GfxError::InvalidGim(".PSP stride overflow".into()))?;
    let linear = unswizzle_psp_bytes(swiz_pixels, stride, height, 8)?;

    let mut rgba = vec![0u8; width * height * 4];
    match format {
        PspTexFormat::Rgba4444 => {
            for y in 0..height {
                for x in 0..width {
                    let src = y * stride + x * 2;
                    let p = u16::from_le_bytes([linear[src], linear[src + 1]]);
                    let dst = (y * width + x) * 4;
                    rgba[dst] = ((p & 0x0F) as u8) * 17;
                    rgba[dst + 1] = (((p >> 4) & 0x0F) as u8) * 17;
                    rgba[dst + 2] = (((p >> 8) & 0x0F) as u8) * 17;
                    rgba[dst + 3] = (((p >> 12) & 0x0F) as u8) * 17;
                }
            }
        }
        PspTexFormat::Index8Rgba5551 => {
            let mut pal = [[0u8; 4]; 256];
            for (i, entry) in pal.iter_mut().enumerate() {
                let c = u16::from_le_bytes([clut_raw[i * 2], clut_raw[i * 2 + 1]]);
                entry[0] = ((c & 0x1F) as u32 * 255 / 31) as u8;
                entry[1] = (((c >> 5) & 0x1F) as u32 * 255 / 31) as u8;
                entry[2] = (((c >> 10) & 0x1F) as u32 * 255 / 31) as u8;
                entry[3] = if (c & 0x8000) != 0 { 255 } else { 0 };
            }
            for y in 0..height {
                for x in 0..width {
                    let idx = linear[y * stride + x] as usize;
                    let dst = (y * width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&pal[idx]);
                }
            }
        }
        PspTexFormat::Index8Rgba8888 => {
            for y in 0..height {
                for x in 0..width {
                    let idx = linear[y * stride + x] as usize;
                    let dst = (y * width + x) * 4;
                    let p = idx * 4;
                    rgba[dst..dst + 4].copy_from_slice(&clut_raw[p..p + 4]);
                }
            }
        }
    }

    Ok(DecodedPspTex {
        width: width as u32,
        height: height as u32,
        format,
        id_or_hash,
        pad0,
        pad1,
        rgba,
    })
}

/// Builds a synthetic *Anohana* `.PSP` texture with PSP 16×8 hardware swizzling for ROM-free tests.
pub fn build_synthetic_psp_tex(
    format: PspTexFormat,
    width: u16,
    height: u16,
    id_or_hash: u16,
    clut: &[u8],
    linear_pixels: &[u8],
) -> Vec<u8> {
    let stride = (width as usize) * format.bytes_per_pixel();
    let swiz = swizzle_psp_bytes(linear_pixels, stride, height as usize, 8);
    let mut out = Vec::with_capacity(PSP_TEX_HEADER_SIZE + format.clut_size() + swiz.len());
    out.extend_from_slice(&(format as u16).to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&id_or_hash.to_le_bytes());
    out.extend_from_slice(&0xCDCD_CDCDu32.to_le_bytes());
    out.extend_from_slice(&0xCDCD_CDCDu32.to_le_bytes());
    let mut clut_buf = vec![0u8; format.clut_size()];
    let copy_len = clut.len().min(clut_buf.len());
    clut_buf[..copy_len].copy_from_slice(&clut[..copy_len]);
    out.extend_from_slice(&clut_buf);
    out.extend_from_slice(&swiz);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_synthetic_rgba4444() {
        let mut linear = vec![0u8; 8 * 8 * 2];
        // pixel (0,0): r=0xF, g=0x0, b=0x5, a=0xA -> 0xA50F
        linear[0..2].copy_from_slice(&0xA50Fu16.to_le_bytes());
        // pixel (7,7): r=0, g=0xF, b=0, a=0xF -> 0xF0F0
        let last = (7 * 8 + 7) * 2;
        linear[last..last + 2].copy_from_slice(&0xF0F0u16.to_le_bytes());

        let raw = build_synthetic_psp_tex(PspTexFormat::Rgba4444, 8, 8, 42, &[], &linear);
        let tex = decode_psp_tex(&raw).unwrap();
        assert_eq!(tex.format, PspTexFormat::Rgba4444);
        assert_eq!(tex.id_or_hash, 42);
        assert_eq!(tex.pad0, 0xCDCD_CDCD);
        assert_eq!(&tex.rgba[0..4], &[255, 0, 85, 170]);
        let end = (7 * 8 + 7) * 4;
        assert_eq!(&tex.rgba[end..end + 4], &[0, 255, 0, 255]);
    }

    #[test]
    fn decodes_synthetic_index8_rgba5551_and_rgba8888() {
        let mut clut5551 = vec![0u8; 512];
        // index 1 = opaque pure red (0x801F), index 2 = transparent green (0x03E0)
        clut5551[2..4].copy_from_slice(&0x801Fu16.to_le_bytes());
        clut5551[4..6].copy_from_slice(&0x03E0u16.to_le_bytes());

        let mut linear = vec![0u8; 16 * 8];
        linear[0] = 1;
        linear[1] = 2;
        let raw = build_synthetic_psp_tex(
            PspTexFormat::Index8Rgba5551,
            16,
            8,
            7,
            &clut5551,
            &linear,
        );
        let tex = decode_psp_tex(&raw).unwrap();
        assert_eq!(&tex.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&tex.rgba[4..8], &[0, 255, 0, 0]);

        let mut clut8888 = vec![0u8; 1024];
        clut8888[4..8].copy_from_slice(&[12, 34, 56, 200]);
        let raw2 = build_synthetic_psp_tex(
            PspTexFormat::Index8Rgba8888,
            16,
            8,
            99,
            &clut8888,
            &linear,
        );
        let tex2 = decode_psp_tex(&raw2).unwrap();
        assert_eq!(&tex2.rgba[0..4], &[12, 34, 56, 200]);
    }

    #[test]
    fn crops_psp_tex_subrect_and_rejects_oob() {
        let mut linear = vec![0u8; 8 * 8 * 2];
        // pixel (2, 1): r=0x1, g=0x2, b=0x3, a=0xF -> 0xF321
        let off = (8 + 2) * 2;
        linear[off..off + 2].copy_from_slice(&0xF321u16.to_le_bytes());
        let raw = build_synthetic_psp_tex(PspTexFormat::Rgba4444, 8, 8, 1, &[], &linear);
        let tex = decode_psp_tex(&raw).unwrap();
        let cropped = tex.crop(2, 1, 4, 3).unwrap();
        assert_eq!((cropped.width, cropped.height), (4, 3));
        assert_eq!(&cropped.rgba[0..4], &[17, 34, 51, 255]);
        assert!(tex.crop(6, 0, 4, 2).is_err());
        assert!(tex.crop(0, 0, 0, 2).is_err());
    }
}
