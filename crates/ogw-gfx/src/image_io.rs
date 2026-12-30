use std::io::Cursor;

use crate::gim::{GfxError, Result};

/// Decoded tightly-packed RGBA8888 bitmap (used for PSP `ICON0.PNG` / `PIC1.PNG` cover art
/// and save slot PNG thumbnails).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedRgbaImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Decodes any standard PNG byte buffer (RGB, RGBA, Indexed/Palette, Grayscale, 16-bit)
/// into tightly packed `RGBA8888` pixels (`width * height * 4` bytes).
pub fn decode_png_rgba(bytes: &[u8]) -> Result<DecodedRgbaImage> {
    let mut decoder = png::Decoder::new(Cursor::new(bytes));
    decoder.set_transformations(
        png::Transformations::EXPAND | png::Transformations::STRIP_16 | png::Transformations::ALPHA,
    );
    let mut reader = decoder.read_info()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf)?;
    let frame = &buf[..info.buffer_size()];

    let width = info.width;
    let height = info.height;
    let expected_rgba = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);

    let mut rgba = match info.color_type {
        png::ColorType::Rgba => {
            buf.truncate(info.buffer_size());
            buf
        }
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity(expected_rgba);
            for px in frame.as_chunks::<3>().0 {
                out.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity(expected_rgba);
            for px in frame.as_chunks::<2>().0 {
                out.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity(expected_rgba);
            for &g in frame {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => {
            return Err(GfxError::InvalidGim(
                "unexpected unexpanded indexed PNG".into(),
            ));
        }
    };

    if rgba.len() < expected_rgba {
        return Err(GfxError::InvalidGim(format!(
            "decoded PNG buffer too small ({} < {})",
            rgba.len(),
            expected_rgba
        )));
    }
    rgba.truncate(expected_rgba);

    Ok(DecodedRgbaImage {
        width,
        height,
        rgba,
    })
}

/// Auto-detects PNG, Sony PhyreEngine `PHYR` (`GCM\0`), or PSP `MIG.00.1PSP` GIM bytes
/// (including gzip-compressed streams) and decodes them into tightly packed `RGBA8888`.
pub fn decode_image_rgba(bytes: &[u8]) -> Result<DecodedRgbaImage> {
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return decode_png_rgba(bytes);
    }
    if crate::phyre_tex::is_phyre(bytes) {
        return crate::phyre_tex::decode_phyre_texture(bytes);
    }
    if ogw_vfs::is_gzip(bytes) {
        let dec = ogw_vfs::maybe_gunzip(bytes)?;
        if crate::phyre_tex::is_phyre(&dec) {
            return crate::phyre_tex::decode_phyre_texture(&dec);
        }
        let gim = crate::gim::decode_gim(&dec)?;
        return Ok(DecodedRgbaImage {
            width: gim.width,
            height: gim.height,
            rgba: gim.rgba,
        });
    }
    let gim = crate::gim::decode_gim(bytes)?;
    Ok(DecodedRgbaImage {
        width: gim.width,
        height: gim.height,
        rgba: gim.rgba,
    })
}

/// Encodes tightly packed `RGBA8888` pixels into PNG bytes in memory.
pub fn encode_png_rgba(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>> {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    if width == 0 || height == 0 || rgba.len() < expected {
        return Err(GfxError::InvalidGim(format!(
            "invalid RGBA buffer for {}x{} PNG (len={})",
            width,
            height,
            rgba.len()
        )));
    }
    let mut out = Vec::with_capacity(expected / 2);
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header()?;
        writer.write_image_data(&rgba[..expected])?;
    }
    Ok(out)
}

/// Resizes an `RGBA8888` buffer cleanly using box/bilinear sampling (used for `160×90` save thumbnails).
pub fn downscale_rgba_bilinear(
    src_w: u32,
    src_h: u32,
    src_rgba: &[u8],
    dst_w: u32,
    dst_h: u32,
) -> Vec<u8> {
    let dw = dst_w.max(1) as usize;
    let dh = dst_h.max(1) as usize;
    let mut out = vec![0u8; dw * dh * 4];
    let sw = src_w as usize;
    let sh = src_h as usize;
    if sw == 0 || sh == 0 || src_rgba.len() < sw * sh * 4 {
        return out;
    }
    if sw == dw && sh == dh {
        out.copy_from_slice(&src_rgba[..dw * dh * 4]);
        return out;
    }

    let scale_x = sw as f32 / dw as f32;
    let scale_y = sh as f32 / dh as f32;

    for dy in 0..dh {
        let sy0 = (dy as f32 * scale_y).floor() as usize;
        let sy1 = (((dy + 1) as f32 * scale_y).ceil() as usize).clamp(sy0 + 1, sh);
        for dx in 0..dw {
            let sx0 = (dx as f32 * scale_x).floor() as usize;
            let sx1 = (((dx + 1) as f32 * scale_x).ceil() as usize).clamp(sx0 + 1, sw);

            let mut acc = [0u32; 4];
            let mut count = 0u32;
            for sy in sy0..sy1 {
                let row_off = sy * sw * 4;
                for sx in sx0..sx1 {
                    let off = row_off + sx * 4;
                    acc[0] += u32::from(src_rgba[off]);
                    acc[1] += u32::from(src_rgba[off + 1]);
                    acc[2] += u32::from(src_rgba[off + 2]);
                    acc[3] += u32::from(src_rgba[off + 3]);
                    count += 1;
                }
            }
            let dst_off = (dy * dw + dx) * 4;
            let denom = count.max(1);
            out[dst_off] = (acc[0] / denom) as u8;
            out[dst_off + 1] = (acc[1] / denom) as u8;
            out[dst_off + 2] = (acc[2] / denom) as u8;
            out[dst_off + 3] = (acc[3] / denom) as u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_decodes_and_downscales_rgba_png_roundtrip() {
        let sw = 320u32;
        let sh = 180u32;
        let mut src = vec![0u8; (sw * sh * 4) as usize];
        for y in 0..sh {
            for x in 0..sw {
                let off = ((y * sw + x) * 4) as usize;
                src[off] = ((x * 255) / sw) as u8;
                src[off + 1] = ((y * 255) / sh) as u8;
                src[off + 2] = 180;
                src[off + 3] = 255;
            }
        }

        let thumb = downscale_rgba_bilinear(sw, sh, &src, 160, 90);
        assert_eq!(thumb.len(), 160 * 90 * 4);

        let png_bytes = encode_png_rgba(160, 90, &thumb).unwrap();
        assert_eq!(&png_bytes[0..8], b"\x89PNG\r\n\x1a\n");

        let decoded = decode_png_rgba(&png_bytes).unwrap();
        assert_eq!(decoded.width, 160);
        assert_eq!(decoded.height, 90);
        assert_eq!(decoded.rgba, thumb);
    }

    #[test]
    fn decodes_indexed_palette_png_to_rgba8888() {
        // PSP ICON0.PNG files frequently use 8-bit indexed palettes
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 2, 2);
            enc.set_color(png::ColorType::Indexed);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_palette(vec![255, 0, 0, 0, 255, 0]);
            enc.set_trns(vec![255, 128]);
            let mut w = enc.write_header().unwrap();
            w.write_image_data(&[0, 1, 1, 0]).unwrap();
        }
        let img = decode_png_rgba(&png_bytes).unwrap();
        assert_eq!(img.width, 2);
        assert_eq!(img.height, 2);
        assert_eq!(
            img.rgba,
            vec![255, 0, 0, 255, 0, 255, 0, 128, 0, 255, 0, 128, 255, 0, 0, 255]
        );
    }
}
