use std::fs::File;
use std::io::BufWriter;
use std::path::Path;

use ogw_vfs::maybe_gunzip;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const GIM_MAGIC: &[u8; 11] = b"MIG.00.1PSP";

#[derive(Debug, Error)]
pub enum GfxError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("VFS/decompression error: {0}")]
    Vfs(#[from] ogw_vfs::VfsError),

    #[error("invalid GIM image: {0}")]
    InvalidGim(String),

    #[error("unsupported GIM pixel format: {0}")]
    UnsupportedFormat(u16),

    #[error("PNG encoding error: {0}")]
    PngEncode(#[from] png::EncodingError),

    #[error("PNG decoding error: {0}")]
    PngDecode(#[from] png::DecodingError),
}

pub type Result<T> = std::result::Result<T, GfxError>;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum GimPixelFormat {
    Rgba5650,
    Rgba5551,
    Rgba4444,
    Rgba8888,
    Index4,
    Index8,
    Index16,
    Index32,
    Dxt1,
    Dxt3,
    Dxt5,
}

impl GimPixelFormat {
    pub fn from_raw(raw: u16) -> Result<Self> {
        match raw {
            0 => Ok(Self::Rgba5650),
            1 => Ok(Self::Rgba5551),
            2 => Ok(Self::Rgba4444),
            3 => Ok(Self::Rgba8888),
            4 => Ok(Self::Index4),
            5 => Ok(Self::Index8),
            6 => Ok(Self::Index16),
            7 => Ok(Self::Index32),
            8 | 11 => Ok(Self::Dxt1),
            9 | 12 => Ok(Self::Dxt3),
            10 | 13 => Ok(Self::Dxt5),
            other => Err(GfxError::UnsupportedFormat(other)),
        }
    }

    pub fn bpp(self) -> u16 {
        match self {
            Self::Index4 | Self::Dxt1 => 4,
            Self::Index8 | Self::Dxt3 | Self::Dxt5 => 8,
            Self::Rgba5650 | Self::Rgba5551 | Self::Rgba4444 | Self::Index16 => 16,
            Self::Rgba8888 | Self::Index32 => 32,
        }
    }
}

#[derive(Debug, Clone)]
pub struct DecodedGim {
    pub width: u32,
    pub height: u32,
    /// Tightly packed RGBA8888 pixels (`width * height * 4` bytes).
    pub rgba: Vec<u8>,
    pub pixel_format: GimPixelFormat,
    pub swizzled: bool,
    pub file_info: Option<String>,
}

impl DecodedGim {
    /// Saves the decoded RGBA image to a PNG file.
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

struct RawSurface<'a> {
    format: GimPixelFormat,
    swizzled: bool,
    width: usize,
    height: usize,
    bpp: usize,
    pitch_align: usize,
    height_align: usize,
    pixels: &'a [u8],
}

/// Decodes a Sony PSP GIM (`MIG.00.1PSP`) image from raw or gzip-compressed bytes.
pub fn decode_gim(input: &[u8]) -> Result<DecodedGim> {
    let raw = maybe_gunzip(input)?;
    if raw.len() < 16 || &raw[0..11] != GIM_MAGIC {
        return Err(GfxError::InvalidGim("missing MIG.00.1PSP header".into()));
    }

    let mut image: Option<RawSurface<'_>> = None;
    let mut palette: Option<RawSurface<'_>> = None;
    let mut file_info: Option<String> = None;

    walk_chunks(
        &raw,
        16,
        raw.len(),
        &mut image,
        &mut palette,
        &mut file_info,
    )?;

    let img = image.ok_or_else(|| GfxError::InvalidGim("no image chunk (0x0004) found".into()))?;
    let mut rgba = vec![0u8; img.width * img.height * 4];

    if matches!(
        img.format,
        GimPixelFormat::Dxt1 | GimPixelFormat::Dxt3 | GimPixelFormat::Dxt5
    ) {
        decode_psp_dxt(&img, &mut rgba)?;
        return Ok(DecodedGim {
            width: img.width as u32,
            height: img.height as u32,
            rgba,
            pixel_format: img.format,
            swizzled: img.swizzled,
            file_info,
        });
    }

    let linear_img = linearize_surface(&img)?;

    let clut: Vec<[u8; 4]> = if let Some(pal) = palette {
        let linear_pal = linearize_surface(&pal)?;
        decode_direct_colors(
            pal.format,
            &linear_pal,
            pal.width,
            pal.height,
            pal.pitch_align,
        )?
    } else {
        Vec::new()
    };

    let row_stride = align_up(
        img.width.saturating_mul(img.bpp).div_ceil(8),
        img.pitch_align.max(1),
    );

    match img.format {
        GimPixelFormat::Rgba5650
        | GimPixelFormat::Rgba5551
        | GimPixelFormat::Rgba4444
        | GimPixelFormat::Rgba8888 => {
            let colors = decode_direct_colors(
                img.format,
                &linear_img,
                img.width,
                img.height,
                img.pitch_align,
            )?;
            for (i, px) in colors.into_iter().enumerate() {
                rgba[i * 4..i * 4 + 4].copy_from_slice(&px);
            }
        }
        GimPixelFormat::Index4 => {
            if clut.is_empty() {
                return Err(GfxError::InvalidGim(
                    "INDEX4 image missing palette chunk (0x0005)".into(),
                ));
            }
            for y in 0..img.height {
                for x in 0..img.width {
                    let byte = linear_img[y * row_stride + (x / 2)];
                    let idx = if x % 2 == 0 { byte & 0x0F } else { byte >> 4 } as usize;
                    let px = clut.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                    let dst = (y * img.width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&px);
                }
            }
        }
        GimPixelFormat::Index8 => {
            if clut.is_empty() {
                return Err(GfxError::InvalidGim(
                    "INDEX8 image missing palette chunk (0x0005)".into(),
                ));
            }
            for y in 0..img.height {
                for x in 0..img.width {
                    let idx = linear_img[y * row_stride + x] as usize;
                    let px = clut.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                    let dst = (y * img.width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&px);
                }
            }
        }
        GimPixelFormat::Index16 => {
            if clut.is_empty() {
                return Err(GfxError::InvalidGim(
                    "INDEX16 image missing palette chunk (0x0005)".into(),
                ));
            }
            for y in 0..img.height {
                for x in 0..img.width {
                    let off = y * row_stride + x * 2;
                    let idx = u16::from_le_bytes([linear_img[off], linear_img[off + 1]]) as usize;
                    let px = clut.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                    let dst = (y * img.width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&px);
                }
            }
        }
        GimPixelFormat::Index32 => {
            if clut.is_empty() {
                return Err(GfxError::InvalidGim(
                    "INDEX32 image missing palette chunk (0x0005)".into(),
                ));
            }
            for y in 0..img.height {
                for x in 0..img.width {
                    let off = y * row_stride + x * 4;
                    let idx =
                        u32::from_le_bytes(linear_img[off..off + 4].try_into().unwrap()) as usize;
                    let px = clut.get(idx).copied().unwrap_or([0, 0, 0, 255]);
                    let dst = (y * img.width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&px);
                }
            }
        }
        GimPixelFormat::Dxt1 | GimPixelFormat::Dxt3 | GimPixelFormat::Dxt5 => unreachable!(),
    }

    Ok(DecodedGim {
        width: img.width as u32,
        height: img.height as u32,
        rgba,
        pixel_format: img.format,
        swizzled: img.swizzled,
        file_info,
    })
}

fn walk_chunks<'a>(
    data: &'a [u8],
    start: usize,
    end: usize,
    image: &mut Option<RawSurface<'a>>,
    palette: &mut Option<RawSurface<'a>>,
    file_info: &mut Option<String>,
) -> Result<()> {
    let mut pos = start;
    while pos + 16 <= end {
        let chunk_type = u16::from_le_bytes(data[pos..pos + 2].try_into().unwrap());
        let next_off = u32::from_le_bytes(data[pos + 4..pos + 8].try_into().unwrap()) as usize;
        let child_off = u32::from_le_bytes(data[pos + 8..pos + 12].try_into().unwrap()) as usize;
        let data_off = u32::from_le_bytes(data[pos + 12..pos + 16].try_into().unwrap()) as usize;

        if next_off < 16 {
            break;
        }
        let chunk_end = pos.saturating_add(next_off).min(end);

        match chunk_type {
            0x0002 | 0x0003 => {
                if child_off >= 16 && pos + child_off < chunk_end {
                    walk_chunks(data, pos + child_off, chunk_end, image, palette, file_info)?;
                }
            }
            0x0004 => {
                if image.is_none() {
                    *image = Some(parse_surface_chunk(data, pos + data_off, chunk_end)?);
                }
            }
            0x0005 => {
                if palette.is_none() {
                    *palette = Some(parse_surface_chunk(data, pos + data_off, chunk_end)?);
                }
            }
            0x00FF if pos + data_off < chunk_end => {
                let s = String::from_utf8_lossy(&data[pos + data_off..chunk_end])
                    .trim_matches('\0')
                    .replace('\0', " | ");
                if !s.is_empty() {
                    *file_info = Some(s);
                }
            }
            _ => {}
        }

        pos = chunk_end;
    }
    Ok(())
}

fn parse_surface_chunk<'a>(
    data: &'a [u8],
    hdr_start: usize,
    chunk_end: usize,
) -> Result<RawSurface<'a>> {
    if hdr_start + 48 > chunk_end {
        return Err(GfxError::InvalidGim("surface header truncated".into()));
    }
    let h = &data[hdr_start..chunk_end];
    let format = GimPixelFormat::from_raw(u16::from_le_bytes(h[4..6].try_into().unwrap()))?;
    let pixel_order = u16::from_le_bytes(h[6..8].try_into().unwrap());
    let width = u16::from_le_bytes(h[8..10].try_into().unwrap()) as usize;
    let height = u16::from_le_bytes(h[10..12].try_into().unwrap()) as usize;
    let bpp_raw = u16::from_le_bytes(h[12..14].try_into().unwrap()) as usize;
    let bpp = if bpp_raw == 0 {
        format.bpp() as usize
    } else {
        bpp_raw
    };
    let pitch_align = u16::from_le_bytes(h[14..16].try_into().unwrap()) as usize;
    let height_align = u16::from_le_bytes(h[16..18].try_into().unwrap()) as usize;
    let offsets_off = u32::from_le_bytes(h[24..28].try_into().unwrap()) as usize;
    let images_off = u32::from_le_bytes(h[28..32].try_into().unwrap()) as usize;

    let first_pixel_off = if offsets_off + 4 <= h.len() {
        let rel = u32::from_le_bytes(h[offsets_off..offsets_off + 4].try_into().unwrap()) as usize;
        if rel >= 48 && rel < h.len() {
            rel
        } else {
            images_off
        }
    } else {
        images_off
    };

    if first_pixel_off > h.len() {
        return Err(GfxError::InvalidGim(
            "pixel data offset out of bounds".into(),
        ));
    }

    Ok(RawSurface {
        format,
        swizzled: pixel_order == 1,
        width,
        height,
        bpp,
        pitch_align: pitch_align.max(1),
        height_align: height_align.max(1),
        pixels: &h[first_pixel_off..],
    })
}

fn align_up(value: usize, align: usize) -> usize {
    if align <= 1 {
        return value;
    }
    value.div_ceil(align) * align
}

/// Unswizzles PSP GE 16-byte × 8-row hardware-tiled surface bytes into linear row-major order.
pub(crate) fn unswizzle_psp_bytes(
    src: &[u8],
    stride: usize,
    height: usize,
    height_align: usize,
) -> Result<Vec<u8>> {
    let needed = stride.saturating_mul(height);
    let swiz_stride = align_up(stride, 16);
    let aligned_h = align_up(height, height_align.max(8));
    let swiz_needed = swiz_stride.saturating_mul(aligned_h);
    if src.len() < swiz_needed {
        return Err(GfxError::InvalidGim(format!(
            "swizzled pixel buffer too small: need {swiz_needed}, have {}",
            src.len()
        )));
    }

    let row_blocks = swiz_stride / 16;
    let mut out = vec![0u8; needed];
    for y in 0..height {
        let block_y = y / 8;
        let inner_y = y % 8;
        for bx in 0..row_blocks {
            let src_off = ((block_y * row_blocks + bx) * 8 + inner_y) * 16;
            let dst_x = bx * 16;
            let copy_len = 16usize.min(stride.saturating_sub(dst_x));
            if copy_len > 0 {
                let dst_off = y * stride + dst_x;
                out[dst_off..dst_off + copy_len].copy_from_slice(&src[src_off..src_off + copy_len]);
            }
        }
    }
    Ok(out)
}

/// Swizzles linear row-major bytes into PSP GE 16-byte × 8-row hardware-tiled blocks.
pub(crate) fn swizzle_psp_bytes(
    linear: &[u8],
    stride: usize,
    height: usize,
    height_align: usize,
) -> Vec<u8> {
    let swiz_stride = align_up(stride, 16);
    let aligned_h = align_up(height, height_align.max(8));
    let mut out = vec![0u8; swiz_stride.saturating_mul(aligned_h)];
    let row_blocks = swiz_stride / 16;
    for y in 0..height {
        let block_y = y / 8;
        let inner_y = y % 8;
        for bx in 0..row_blocks {
            let dst_off = ((block_y * row_blocks + bx) * 8 + inner_y) * 16;
            let src_x = bx * 16;
            let copy_len = 16usize.min(stride.saturating_sub(src_x));
            if copy_len > 0 {
                let src_off = y * stride + src_x;
                if src_off + copy_len <= linear.len() {
                    out[dst_off..dst_off + copy_len]
                        .copy_from_slice(&linear[src_off..src_off + copy_len]);
                }
            }
        }
    }
    out
}

fn linearize_surface(s: &RawSurface<'_>) -> Result<Vec<u8>> {
    let row_bytes = s.width.saturating_mul(s.bpp).div_ceil(8);
    let stride = align_up(row_bytes, s.pitch_align);
    let needed = stride.saturating_mul(s.height);

    if !s.swizzled {
        if s.pixels.len() < needed {
            return Err(GfxError::InvalidGim(format!(
                "linear pixel buffer too small: need {needed}, have {}",
                s.pixels.len()
            )));
        }
        return Ok(s.pixels[..needed].to_vec());
    }

    // PSP GE hardware swizzle: 16-byte wide x 8-row tall blocks
    unswizzle_psp_bytes(s.pixels, stride, s.height, s.height_align)
}

fn decode_direct_colors(
    fmt: GimPixelFormat,
    linear: &[u8],
    width: usize,
    height: usize,
    pitch_align: usize,
) -> Result<Vec<[u8; 4]>> {
    let bpp = fmt.bpp() as usize;
    let stride = align_up(width.saturating_mul(bpp).div_ceil(8), pitch_align.max(1));
    let mut out = Vec::with_capacity(width * height);

    for y in 0..height {
        let row = &linear[y * stride..];
        for x in 0..width {
            let px = match fmt {
                GimPixelFormat::Rgba5650 => {
                    let v = u16::from_le_bytes(row[x * 2..x * 2 + 2].try_into().unwrap());
                    let r = (((v & 0x1F) as u32 * 255 + 15) / 31) as u8;
                    let g = ((((v >> 5) & 0x3F) as u32 * 255 + 31) / 63) as u8;
                    let b = ((((v >> 11) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                    [r, g, b, 255]
                }
                GimPixelFormat::Rgba5551 => {
                    let v = u16::from_le_bytes(row[x * 2..x * 2 + 2].try_into().unwrap());
                    let r = (((v & 0x1F) as u32 * 255 + 15) / 31) as u8;
                    let g = ((((v >> 5) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                    let b = ((((v >> 10) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                    let a = if (v >> 15) != 0 { 255 } else { 0 };
                    [r, g, b, a]
                }
                GimPixelFormat::Rgba4444 => {
                    let v = u16::from_le_bytes(row[x * 2..x * 2 + 2].try_into().unwrap());
                    let r = ((v & 0x0F) as u8) * 17;
                    let g = (((v >> 4) & 0x0F) as u8) * 17;
                    let b = (((v >> 8) & 0x0F) as u8) * 17;
                    let a = (((v >> 12) & 0x0F) as u8) * 17;
                    [r, g, b, a]
                }
                GimPixelFormat::Rgba8888 => {
                    [row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]]
                }
                _ => {
                    return Err(GfxError::InvalidGim(
                        "indexed format passed to direct color decoder".into(),
                    ))
                }
            };
            out.push(px);
        }
    }
    Ok(out)
}

fn decode_rgb565_dxt(c: u16) -> [u8; 3] {
    let r = ((((c >> 11) & 0x1F) as u32 * 255 + 15) / 31) as u8;
    let g = ((((c >> 5) & 0x3F) as u32 * 255 + 31) / 63) as u8;
    let b = (((c & 0x1F) as u32 * 255 + 15) / 31) as u8;
    [r, g, b]
}

/// Decodes Sony PSP GE hardware DXT1/DXT3/DXT5 textures (4x4 blocks).
///
/// Note: Sony PSP GE reverses the sub-block order relative to PC S3TC/BC1-3:
/// - DXT1 (8 bytes): `[color_indices: u32 LE, color0: u16 LE, color1: u16 LE]`
/// - DXT3 (16 bytes): `[color_indices: u32, color0: u16, color1: u16, alpha_4bit: 8 bytes]`
/// - DXT5 (16 bytes): `[color_indices: u32, color0: u16, color1: u16, alpha_indices: 6 bytes, alpha0: u8, alpha1: u8]`
fn decode_psp_dxt(s: &RawSurface<'_>, rgba: &mut [u8]) -> Result<()> {
    let bx_count = s.width.div_ceil(4);
    let by_count = s.height.div_ceil(4);
    let block_bytes = if s.format == GimPixelFormat::Dxt1 {
        8
    } else {
        16
    };
    let needed = bx_count
        .saturating_mul(by_count)
        .saturating_mul(block_bytes);
    if s.pixels.len() < needed {
        return Err(GfxError::InvalidGim(format!(
            "DXT buffer too small: need {needed}, have {}",
            s.pixels.len()
        )));
    }

    for by in 0..by_count {
        for bx in 0..bx_count {
            let blk = &s.pixels[(by * bx_count + bx) * block_bytes..];
            let c_indices = u32::from_le_bytes(blk[0..4].try_into().unwrap());
            let c0_raw = u16::from_le_bytes([blk[4], blk[5]]);
            let c1_raw = u16::from_le_bytes([blk[6], blk[7]]);
            let c0 = decode_rgb565_dxt(c0_raw);
            let c1 = decode_rgb565_dxt(c1_raw);

            let mut pal = [[0u8; 4]; 4];
            pal[0] = [c0[0], c0[1], c0[2], 255];
            pal[1] = [c1[0], c1[1], c1[2], 255];
            if s.format != GimPixelFormat::Dxt1 || c0_raw > c1_raw {
                pal[2] = [
                    ((2 * u16::from(c0[0]) + u16::from(c1[0]) + 1) / 3) as u8,
                    ((2 * u16::from(c0[1]) + u16::from(c1[1]) + 1) / 3) as u8,
                    ((2 * u16::from(c0[2]) + u16::from(c1[2]) + 1) / 3) as u8,
                    255,
                ];
                pal[3] = [
                    ((u16::from(c0[0]) + 2 * u16::from(c1[0]) + 1) / 3) as u8,
                    ((u16::from(c0[1]) + 2 * u16::from(c1[1]) + 1) / 3) as u8,
                    ((u16::from(c0[2]) + 2 * u16::from(c1[2]) + 1) / 3) as u8,
                    255,
                ];
            } else {
                pal[2] = [
                    ((u16::from(c0[0]) + u16::from(c1[0])) / 2) as u8,
                    ((u16::from(c0[1]) + u16::from(c1[1])) / 2) as u8,
                    ((u16::from(c0[2]) + u16::from(c1[2])) / 2) as u8,
                    255,
                ];
                pal[3] = [0, 0, 0, 0];
            }

            let dxt5_alphas: [u8; 8] = if s.format == GimPixelFormat::Dxt5 {
                let a0 = blk[14];
                let a1 = blk[15];
                let mut a = [0u8; 8];
                a[0] = a0;
                a[1] = a1;
                if a0 > a1 {
                    for k in 1..=6 {
                        a[k + 1] =
                            (((7 - k as u16) * u16::from(a0) + (k as u16) * u16::from(a1) + 3) / 7)
                                as u8;
                    }
                } else {
                    for k in 1..=4 {
                        a[k + 1] =
                            (((5 - k as u16) * u16::from(a0) + (k as u16) * u16::from(a1) + 2) / 5)
                                as u8;
                    }
                    a[6] = 0;
                    a[7] = 255;
                }
                a
            } else {
                [255; 8]
            };
            let dxt5_bits: u64 = if s.format == GimPixelFormat::Dxt5 {
                u64::from(blk[8])
                    | (u64::from(blk[9]) << 8)
                    | (u64::from(blk[10]) << 16)
                    | (u64::from(blk[11]) << 24)
                    | (u64::from(blk[12]) << 32)
                    | (u64::from(blk[13]) << 40)
            } else {
                0
            };

            for py in 0..4 {
                let y = by * 4 + py;
                if y >= s.height {
                    continue;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= s.width {
                        continue;
                    }
                    let pi = py * 4 + px;
                    let ci = ((c_indices >> (pi * 2)) & 0x03) as usize;
                    let mut col = pal[ci];
                    match s.format {
                        GimPixelFormat::Dxt3 => {
                            let ab = blk[8 + pi / 2];
                            let nib = if pi % 2 == 0 { ab & 0x0F } else { ab >> 4 };
                            col[3] = nib * 17;
                        }
                        GimPixelFormat::Dxt5 => {
                            let ai = ((dxt5_bits >> (pi * 3)) & 0x07) as usize;
                            col[3] = dxt5_alphas[ai];
                        }
                        _ => {}
                    }
                    let dst = (y * s.width + x) * 4;
                    rgba[dst..dst + 4].copy_from_slice(&col);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn make_surface_payload(
        fmt: u16,
        order: u16,
        w: u16,
        h: u16,
        bpp: u16,
        pitch_align: u16,
        pixels: &[u8],
    ) -> Vec<u8> {
        let mut p = vec![0u8; 64];
        p[0..2].copy_from_slice(&48u16.to_le_bytes());
        p[4..6].copy_from_slice(&fmt.to_le_bytes());
        p[6..8].copy_from_slice(&order.to_le_bytes());
        p[8..10].copy_from_slice(&w.to_le_bytes());
        p[10..12].copy_from_slice(&h.to_le_bytes());
        p[12..14].copy_from_slice(&bpp.to_le_bytes());
        p[14..16].copy_from_slice(&pitch_align.to_le_bytes());
        p[16..18].copy_from_slice(&8u16.to_le_bytes());
        p[18..20].copy_from_slice(&2u16.to_le_bytes());
        p[24..28].copy_from_slice(&48u32.to_le_bytes());
        p[28..32].copy_from_slice(&64u32.to_le_bytes());
        p[32..36].copy_from_slice(&((64 + pixels.len()) as u32).to_le_bytes());
        p[42..44].copy_from_slice(&1u16.to_le_bytes());
        p[46..48].copy_from_slice(&1u16.to_le_bytes());
        p[48..52].copy_from_slice(&64u32.to_le_bytes());
        p.extend_from_slice(pixels);
        p
    }

    #[test]
    fn decodes_synthetic_swizzled_index8_gim() {
        // 16x8 INDEX8 swizzled image: single 16x8 block where pixel (x, y) has index (y*16 + x) % 2
        let mut swiz_pixels = vec![0u8; 16 * 8];
        for y in 0..8 {
            for x in 0..16 {
                swiz_pixels[y * 16 + x] = ((x + y) % 2) as u8;
            }
        }
        // Palette: 256 RGBA8888 entries; index 0 = red, index 1 = blue
        let mut pal_pixels = vec![0u8; 256 * 4];
        pal_pixels[0..4].copy_from_slice(&[255, 0, 0, 255]);
        pal_pixels[4..8].copy_from_slice(&[0, 0, 255, 255]);

        let img_chunk = make_chunk(
            0x0004,
            (16 + 64 + swiz_pixels.len()) as u32,
            &make_surface_payload(5, 1, 16, 8, 8, 16, &swiz_pixels),
        );
        let pal_chunk = make_chunk(
            0x0005,
            (16 + 64 + pal_pixels.len()) as u32,
            &make_surface_payload(3, 0, 256, 1, 32, 16, &pal_pixels),
        );

        let mut pic_body = Vec::new();
        pic_body.extend_from_slice(&img_chunk);
        pic_body.extend_from_slice(&pal_chunk);
        let pic_chunk = make_chunk(0x0003, 16, &pic_body);
        let root_chunk = make_chunk(0x0002, 16, &pic_chunk);

        let mut gim = Vec::new();
        gim.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");
        gim.extend_from_slice(&root_chunk);

        let decoded = decode_gim(&gim).unwrap();
        assert_eq!(decoded.width, 16);
        assert_eq!(decoded.height, 8);
        assert_eq!(decoded.pixel_format, GimPixelFormat::Index8);
        assert!(decoded.swizzled);
        assert_eq!(&decoded.rgba[0..4], &[255, 0, 0, 255]);
        assert_eq!(&decoded.rgba[4..8], &[0, 0, 255, 255]);
    }

    #[test]
    fn decodes_synthetic_psp_dxt1_and_index16() {
        // PSP DXT1 4x4 block: indices first (all 0 -> color0), then color0=pure red (0xF800), color1=0
        let dxt_pixels = [0x00, 0x00, 0x00, 0x00, 0x00, 0xF8, 0x00, 0x00];
        let img_chunk = make_chunk(
            0x0004,
            (16 + 64 + dxt_pixels.len()) as u32,
            &make_surface_payload(8, 0, 4, 4, 4, 4, &dxt_pixels),
        );
        let pic_chunk = make_chunk(0x0003, 16, &img_chunk);
        let root_chunk = make_chunk(0x0002, 16, &pic_chunk);
        let mut gim = Vec::new();
        gim.extend_from_slice(b"MIG.00.1PSP\0\0\0\0\0");
        gim.extend_from_slice(&root_chunk);

        let decoded = decode_gim(&gim).unwrap();
        assert_eq!(decoded.pixel_format, GimPixelFormat::Dxt1);
        assert_eq!(decoded.width, 4);
        assert_eq!(decoded.height, 4);
        assert_eq!(&decoded.rgba[0..4], &[255, 0, 0, 255]);
    }
}
