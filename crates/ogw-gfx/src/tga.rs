use crate::gim::{GfxError, Result};
use crate::image_io::DecodedRgbaImage;

/// Decoded 8-bit grayscale image (used for Gen 1.0 MotionPortrait v1 TGA depth/weight maps
/// such as `facez.tga`, `hairz.tga`, and `torso_factor.tga`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedGrayscaleImage {
    pub width: u32,
    pub height: u32,
    /// Row-major top-to-bottom 8-bit intensity values (`width * height` bytes).
    pub data: Vec<u8>,
}

impl DecodedGrayscaleImage {
    /// Samples normalized depth/weight (`0.0..=1.0`) at normalized `(u, v)` (`v = 0` at top).
    pub fn sample_bilinear(&self, u: f32, v: f32) -> f32 {
        if self.width == 0 || self.height == 0 || self.data.is_empty() {
            return 0.0;
        }
        let fx = (u.clamp(0.0, 1.0) * (self.width - 1) as f32).clamp(0.0, (self.width - 1) as f32);
        let fy =
            (v.clamp(0.0, 1.0) * (self.height - 1) as f32).clamp(0.0, (self.height - 1) as f32);
        let x0 = fx.floor() as usize;
        let y0 = fy.floor() as usize;
        let x1 = (x0 + 1).min(self.width as usize - 1);
        let y1 = (y0 + 1).min(self.height as usize - 1);
        let tx = fx - x0 as f32;
        let ty = fy - y0 as f32;
        let w = self.width as usize;

        let p00 = f32::from(self.data[y0 * w + x0]) / 255.0;
        let p10 = f32::from(self.data[y0 * w + x1]) / 255.0;
        let p01 = f32::from(self.data[y1 * w + x0]) / 255.0;
        let p11 = f32::from(self.data[y1 * w + x1]) / 255.0;
        let top = p00 + (p10 - p00) * tx;
        let bot = p01 + (p11 - p01) * tx;
        top + (bot - top) * ty
    }

    pub fn to_rgba(&self) -> DecodedRgbaImage {
        let mut rgba = Vec::with_capacity(self.data.len() * 4);
        for &g in &self.data {
            rgba.extend_from_slice(&[g, g, g, 255]);
        }
        DecodedRgbaImage {
            width: self.width,
            height: self.height,
            rgba,
        }
    }
}

/// Decodes a Truevision TGA image into top-to-bottom 8-bit grayscale (`img_type = 3` uncompressed
/// or `img_type = 11` RLE, 8 bpp; or luminance-converted truecolor).
pub fn decode_tga_grayscale(bytes: &[u8]) -> Result<DecodedGrayscaleImage> {
    if bytes.len() < 18 {
        return Err(GfxError::InvalidGim(
            "TGA buffer shorter than 18-byte header".into(),
        ));
    }
    let id_len = bytes[0] as usize;
    let cmap_type = bytes[1];
    let img_type = bytes[2];
    let cmap_len = u16::from_le_bytes([bytes[5], bytes[6]]) as usize;
    let cmap_entry_bits = bytes[7] as usize;
    let width = u16::from_le_bytes([bytes[12], bytes[13]]) as usize;
    let height = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
    let bpp = bytes[16];
    let desc = bytes[17];
    let top_origin = (desc & 0x20) != 0;

    if width == 0 || height == 0 {
        return Err(GfxError::InvalidGim("TGA has zero dimensions".into()));
    }
    let cmap_bytes = if cmap_type != 0 {
        cmap_len * cmap_entry_bits.div_ceil(8)
    } else {
        0
    };
    let data_start = 18 + id_len + cmap_bytes;
    if data_start > bytes.len() {
        return Err(GfxError::InvalidGim(
            "TGA header exceeds file length".into(),
        ));
    }
    let payload = &bytes[data_start..];
    let pixel_count = width * height;

    match (img_type, bpp) {
        (3, 8) => {
            if payload.len() < pixel_count {
                return Err(GfxError::InvalidGim(format!(
                    "TGA 8-bit grayscale payload truncated ({} < {pixel_count})",
                    payload.len()
                )));
            }
            let mut out = vec![0u8; pixel_count];
            for y in 0..height {
                let dst_y = if top_origin { y } else { height - 1 - y };
                out[dst_y * width..(dst_y + 1) * width]
                    .copy_from_slice(&payload[y * width..(y + 1) * width]);
            }
            Ok(DecodedGrayscaleImage {
                width: width as u32,
                height: height as u32,
                data: out,
            })
        }
        (11, 8) => {
            let mut raw = Vec::with_capacity(pixel_count);
            let mut pos = 0usize;
            while raw.len() < pixel_count && pos < payload.len() {
                let hdr = payload[pos];
                pos += 1;
                let count = ((hdr & 0x7F) as usize) + 1;
                if (hdr & 0x80) != 0 {
                    if pos >= payload.len() {
                        return Err(GfxError::InvalidGim("truncated RLE TGA packet".into()));
                    }
                    let val = payload[pos];
                    pos += 1;
                    raw.extend(std::iter::repeat_n(val, count.min(pixel_count - raw.len())));
                } else {
                    let take = count.min(pixel_count - raw.len());
                    if pos + take > payload.len() {
                        return Err(GfxError::InvalidGim("truncated raw TGA packet".into()));
                    }
                    raw.extend_from_slice(&payload[pos..pos + take]);
                    pos += count;
                }
            }
            if raw.len() < pixel_count {
                return Err(GfxError::InvalidGim(
                    "RLE TGA ended before all pixels decoded".into(),
                ));
            }
            let mut out = vec![0u8; pixel_count];
            for y in 0..height {
                let dst_y = if top_origin { y } else { height - 1 - y };
                out[dst_y * width..(dst_y + 1) * width]
                    .copy_from_slice(&raw[y * width..(y + 1) * width]);
            }
            Ok(DecodedGrayscaleImage {
                width: width as u32,
                height: height as u32,
                data: out,
            })
        }
        (2, 24) | (2, 32) => {
            let rgba = decode_tga_rgba(bytes)?;
            let mut data = Vec::with_capacity(pixel_count);
            for px in rgba.rgba.as_chunks::<4>().0 {
                let luma =
                    (u32::from(px[0]) * 77 + u32::from(px[1]) * 150 + u32::from(px[2]) * 29) >> 8;
                data.push(luma as u8);
            }
            Ok(DecodedGrayscaleImage {
                width: width as u32,
                height: height as u32,
                data,
            })
        }
        _ => Err(GfxError::InvalidGim(format!(
            "unsupported TGA format img_type={img_type}, bpp={bpp}"
        ))),
    }
}

/// Decodes a Truevision TGA image (8-bit grayscale or 24/32-bit truecolor) into RGBA8888.
pub fn decode_tga_rgba(bytes: &[u8]) -> Result<DecodedRgbaImage> {
    if bytes.len() < 18 {
        return Err(GfxError::InvalidGim(
            "TGA buffer shorter than 18-byte header".into(),
        ));
    }
    let id_len = bytes[0] as usize;
    let cmap_type = bytes[1];
    let img_type = bytes[2];
    let cmap_len = u16::from_le_bytes([bytes[5], bytes[6]]) as usize;
    let cmap_entry_bits = bytes[7] as usize;
    let width = u16::from_le_bytes([bytes[12], bytes[13]]) as usize;
    let height = u16::from_le_bytes([bytes[14], bytes[15]]) as usize;
    let bpp = bytes[16];
    let desc = bytes[17];
    let top_origin = (desc & 0x20) != 0;

    if matches!(img_type, 3 | 11) && bpp == 8 {
        return Ok(decode_tga_grayscale(bytes)?.to_rgba());
    }
    if img_type != 2 || !matches!(bpp, 24 | 32) {
        return Err(GfxError::InvalidGim(format!(
            "unsupported TGA RGBA format img_type={img_type}, bpp={bpp}"
        )));
    }
    if width == 0 || height == 0 {
        return Err(GfxError::InvalidGim("TGA has zero dimensions".into()));
    }
    let cmap_bytes = if cmap_type != 0 {
        cmap_len * cmap_entry_bits.div_ceil(8)
    } else {
        0
    };
    let data_start = 18 + id_len + cmap_bytes;
    let step = (bpp / 8) as usize;
    let needed = width * height * step;
    if data_start + needed > bytes.len() {
        return Err(GfxError::InvalidGim(
            "TGA truecolor payload truncated".into(),
        ));
    }
    let payload = &bytes[data_start..data_start + needed];
    let mut rgba = vec![0u8; width * height * 4];
    for y in 0..height {
        let dst_y = if top_origin { y } else { height - 1 - y };
        for x in 0..width {
            let src_off = (y * width + x) * step;
            let dst_off = (dst_y * width + x) * 4;
            rgba[dst_off] = payload[src_off + 2];
            rgba[dst_off + 1] = payload[src_off + 1];
            rgba[dst_off + 2] = payload[src_off];
            rgba[dst_off + 3] = if step == 4 { payload[src_off + 3] } else { 255 };
        }
    }
    Ok(DecodedRgbaImage {
        width: width as u32,
        height: height as u32,
        rgba,
    })
}

/// Builds a synthetic uncompressed 8-bit grayscale TGA buffer (for unit tests).
pub fn build_synthetic_grayscale_tga(width: u16, height: u16, pixels: &[u8]) -> Vec<u8> {
    let mut out = vec![0u8; 18];
    out[2] = 3; // uncompressed grayscale
    out[12..14].copy_from_slice(&width.to_le_bytes());
    out[14..16].copy_from_slice(&height.to_le_bytes());
    out[16] = 8;
    out[17] = 0x20; // top-left origin
    out.extend_from_slice(pixels);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_grayscale_tga_and_samples_bilinear() {
        let pixels = vec![0u8, 255, 64, 192];
        let tga = build_synthetic_grayscale_tga(2, 2, &pixels);
        let gray = decode_tga_grayscale(&tga).unwrap();
        assert_eq!(gray.width, 2);
        assert_eq!(gray.height, 2);
        assert_eq!(gray.data, pixels);
        assert!((gray.sample_bilinear(0.0, 0.0) - 0.0).abs() < 1e-4);
        assert!((gray.sample_bilinear(1.0, 0.0) - 1.0).abs() < 1e-4);
        let rgba = decode_tga_rgba(&tga).unwrap();
        assert_eq!(rgba.rgba[0..4], [0, 0, 0, 255]);
        assert_eq!(rgba.rgba[4..8], [255, 255, 255, 255]);
    }

    #[test]
    fn flips_bottom_origin_grayscale_tga() {
        let mut tga = vec![0u8; 18];
        tga[2] = 3;
        tga[12..14].copy_from_slice(&2u16.to_le_bytes());
        tga[14..16].copy_from_slice(&2u16.to_le_bytes());
        tga[16] = 8;
        tga[17] = 0x08; // bottom-left origin (as used by Haruhi Yakusoku TGA depth maps)
        tga.extend_from_slice(&[10, 20, 30, 40]); // row 0 = bottom, row 1 = top
        let gray = decode_tga_grayscale(&tga).unwrap();
        assert_eq!(gray.data, vec![30, 40, 10, 20]);
    }
}
