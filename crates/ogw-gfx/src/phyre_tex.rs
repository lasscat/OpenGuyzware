use ogw_vfs::maybe_gunzip;

use crate::gim::{DecodedGim, GfxError, GimPixelFormat, Result};
use crate::image_io::DecodedRgbaImage;

pub const PHYR_MAGIC: &[u8; 4] = b"PHYR";
pub const PHYR_PLATFORM_GCM: &[u8; 4] = b"GCM\0";
pub const PHYR_HEADER_MIN_SIZE: usize = 0x58;

const PTEXTURE2D_MARKER: &[u8] = b"PTexture2D\0";
const GCM_TEX_OFFSET_BEFORE_MARKER: usize = 0x6c;
const GCM_TEX_STRUCT_SIZE: usize = 0x18;

/// PS3 `CellGcmTexture` format codes supported by the PhyreEngine decoder.
pub const CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED: u8 = 0x85;
pub const CELL_GCM_TEXTURE_A8R8G8B8_LINEAR: u8 = 0xa5;
pub const CELL_GCM_TEXTURE_COMPRESSED_DXT1: u8 = 0x86;
pub const CELL_GCM_TEXTURE_COMPRESSED_DXT1_LINEAR: u8 = 0xa6;
pub const CELL_GCM_TEXTURE_COMPRESSED_DXT45: u8 = 0x88;
pub const CELL_GCM_TEXTURE_COMPRESSED_DXT45_LINEAR: u8 = 0xa8;

/// Parsed header metadata from a Sony PhyreEngine `PHYR` (`GCM\0`) `PTexture2D` asset.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhyreTextureHeader {
    pub width: u16,
    pub height: u16,
    pub mipmap: u8,
    pub gcm_format: u8,
    pub remap: u32,
    pub pitch: u32,
    pub format_name: String,
    pub vram_buffer_size: u32,
}

/// Returns `true` if `data` starts with a raw PhyreEngine `PHYR` header (`>= 0x58` bytes).
pub fn is_phyre(data: &[u8]) -> bool {
    data.len() >= PHYR_HEADER_MIN_SIZE && &data[0..4] == PHYR_MAGIC
}

/// Parses a `PHYR` (`GCM\0`) `PTexture2D` header and returns `(header, pixel_data_offset)`.
fn parse_phyre_texture_header(dec: &[u8]) -> Result<(PhyreTextureHeader, usize)> {
    if dec.len() < PHYR_HEADER_MIN_SIZE || &dec[0..4] != PHYR_MAGIC {
        return Err(GfxError::InvalidGim("missing PHYR magic header".into()));
    }
    let header_size = read_u32_be(dec, 0x04) as usize;
    if header_size < PHYR_HEADER_MIN_SIZE || header_size > dec.len() {
        return Err(GfxError::InvalidGim(format!(
            "invalid PHYR header_size 0x{header_size:x} (len=0x{:x})",
            dec.len()
        )));
    }
    let namespace_size = read_u32_be(dec, 0x08) as usize;
    if &dec[0x0c..0x10] != PHYR_PLATFORM_GCM {
        return Err(GfxError::InvalidGim(format!(
            "unsupported PHYR platform {:?} (expected GCM\\0)",
            &dec[0x0c..0x10]
        )));
    }
    let vram_buffer_size = read_u32_be(dec, 0x48);
    let vram_len = vram_buffer_size as usize;
    if vram_len == 0 || vram_len > dec.len() - header_size {
        return Err(GfxError::InvalidGim(format!(
            "invalid PHYR vram_buffer_size {vram_len} (header=0x{header_size:x}, len=0x{:x})",
            dec.len()
        )));
    }

    let meta_end = dec.len() - vram_len;
    // Skip the packed namespace string table (which also contains "PTexture2D\0")
    // so we match the actual PTexture2D instance payload after the namespace.
    let search_start = header_size
        .saturating_add(namespace_size)
        .max(PHYR_HEADER_MIN_SIZE)
        .min(meta_end);
    let rel_idx = find_subslice(&dec[search_start..meta_end], PTEXTURE2D_MARKER)
        .ok_or_else(|| GfxError::InvalidGim("PHYR PTexture2D marker not found".into()))?;
    let marker_idx = search_start + rel_idx;

    if marker_idx < GCM_TEX_OFFSET_BEFORE_MARKER {
        return Err(GfxError::InvalidGim(
            "PHYR CellGcmTexture offset underflows buffer start".into(),
        ));
    }
    let tex_off = marker_idx - GCM_TEX_OFFSET_BEFORE_MARKER;
    if tex_off + GCM_TEX_STRUCT_SIZE > meta_end {
        return Err(GfxError::InvalidGim(
            "PHYR CellGcmTexture struct truncated".into(),
        ));
    }

    let tex = &dec[tex_off..tex_off + GCM_TEX_STRUCT_SIZE];
    let gcm_format = tex[0x00];
    let mipmap = tex[0x01];
    let remap = read_u32_be(tex, 0x04);
    let width = read_u16_be(tex, 0x08);
    let height = read_u16_be(tex, 0x0a);
    let pitch = read_u32_be(tex, 0x10);

    if width == 0 || height == 0 {
        return Err(GfxError::InvalidGim(format!(
            "PHYR texture has zero dimensions ({width}x{height})"
        )));
    }

    let fmt_str_start = marker_idx + PTEXTURE2D_MARKER.len();
    let format_name = if fmt_str_start < meta_end {
        let rest = &dec[fmt_str_start..meta_end];
        let end = rest.iter().position(|&b| b == 0).unwrap_or(rest.len());
        let name_bytes = &rest[..end.min(64)];
        if name_bytes.iter().all(|b| b.is_ascii_graphic()) {
            String::from_utf8_lossy(name_bytes).into_owned()
        } else {
            String::new()
        }
    } else {
        String::new()
    };

    Ok((
        PhyreTextureHeader {
            width,
            height,
            mipmap,
            gcm_format,
            remap,
            pitch,
            format_name,
            vram_buffer_size,
        },
        meta_end,
    ))
}

/// Decodes a Sony PhyreEngine `PHYR` (`GCM\0`) `PTexture2D` asset (raw or gzipped)
/// into tightly packed `RGBA8888` pixels together with its parsed [`PhyreTextureHeader`].
pub fn decode_phyre_texture_with_header(
    data: &[u8],
) -> Result<(PhyreTextureHeader, DecodedRgbaImage)> {
    let dec = maybe_gunzip(data)?;
    let (hdr, vram_off) = parse_phyre_texture_header(&dec)?;
    let vram = &dec[vram_off..];
    let w = hdr.width as usize;
    let h = hdr.height as usize;

    let mut rgba = match hdr.gcm_format {
        CELL_GCM_TEXTURE_A8R8G8B8_LINEAR => decode_argb8_linear(vram, w, h, hdr.pitch, hdr.remap)?,
        CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED => decode_argb8_swizzled(vram, w, h, hdr.remap)?,
        CELL_GCM_TEXTURE_COMPRESSED_DXT1 | CELL_GCM_TEXTURE_COMPRESSED_DXT1_LINEAR => {
            decode_bc1(vram, w, h)?
        }
        CELL_GCM_TEXTURE_COMPRESSED_DXT45 | CELL_GCM_TEXTURE_COMPRESSED_DXT45_LINEAR => {
            decode_bc3(vram, w, h)?
        }
        other => {
            return Err(GfxError::UnsupportedFormat(u16::from(other)));
        }
    };
    // PS3 PhyreEngine `PTexture2D` (`GCM\0`) stores rows bottom-up (row 0 = bottom);
    // flip vertically into standard top-down RGBA8888 so all 2D textures and FONT.GF
    // atlases render right-side up (3D meshes pair with `flip_v = true`).
    flip_rgba_vertical_in_place(&mut rgba, w, h);

    Ok((
        hdr,
        DecodedRgbaImage {
            width: w as u32,
            height: h as u32,
            rgba,
        },
    ))
}

#[inline]
fn flip_rgba_vertical_in_place(rgba: &mut [u8], width: usize, height: usize) {
    if height <= 1 || width == 0 {
        return;
    }
    let row_bytes = width * 4;
    for y in 0..height / 2 {
        let top = y * row_bytes;
        let bot = (height - 1 - y) * row_bytes;
        let (head, tail) = rgba.split_at_mut(bot);
        head[top..top + row_bytes].swap_with_slice(&mut tail[..row_bytes]);
    }
}

/// Decodes a Sony PhyreEngine `PHYR` (`GCM\0`) `PTexture2D` asset (raw or gzipped)
/// into a tightly packed `RGBA8888` [`DecodedRgbaImage`].
pub fn decode_phyre_texture(data: &[u8]) -> Result<DecodedRgbaImage> {
    decode_phyre_texture_with_header(data).map(|(_, img)| img)
}

/// Decodes a Sony PhyreEngine `PHYR` (`GCM\0`) texture directly into a [`DecodedGim`]
/// container for unified atlas consumers such as [`crate::bitmap_font::FontGfAtlasSet`].
pub fn decode_phyre_texture_as_gim(data: &[u8]) -> Result<DecodedGim> {
    let (hdr, img) = decode_phyre_texture_with_header(data)?;
    let pixel_format = match hdr.gcm_format {
        CELL_GCM_TEXTURE_COMPRESSED_DXT1 | CELL_GCM_TEXTURE_COMPRESSED_DXT1_LINEAR => {
            GimPixelFormat::Dxt1
        }
        CELL_GCM_TEXTURE_COMPRESSED_DXT45 | CELL_GCM_TEXTURE_COMPRESSED_DXT45_LINEAR => {
            GimPixelFormat::Dxt5
        }
        _ => GimPixelFormat::Rgba8888,
    };
    let info = if hdr.format_name.is_empty() {
        format!("PHYR:0x{:02x}", hdr.gcm_format)
    } else {
        format!("PHYR:{}:0x{:02x}", hdr.format_name, hdr.gcm_format)
    };
    Ok(DecodedGim {
        width: img.width,
        height: img.height,
        rgba: img.rgba,
        pixel_format,
        swizzled: hdr.gcm_format == CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED,
        file_info: Some(info),
    })
}

/// Applies PS3 RSX `CellGcmTexture` channel remap to a 4-byte pixel.
///
/// RSX remap layout:
/// - `CROSS_B=[15:14]`, `CROSS_G=[13:12]`, `CROSS_R=[11:10]`, `CROSS_A=[9:8]`
///   (`0 = ZERO`, `1 = ONE`, `2 = REMAP`)
/// - `OUT_B=[7:6]`, `OUT_G=[5:4]`, `OUT_R=[3:2]`, `OUT_A=[1:0]`
///   (`0 = byte0`, `1 = byte1`, `2 = byte2`, `3 = byte3`)
///
/// Common presets:
/// - `0x0000aa1b`: `[B, G, R, A]` -> `[R, G, B, A]`
/// - `0x0000aa93`: `[R, G, B, A]` -> `[R, G, B, A]`
/// - `0x0000aae4`: `[A, R, G, B]` -> `[R, G, B, A]`
#[inline]
fn remap_argb8(px: [u8; 4], remap: u32) -> [u8; 4] {
    let r = if remap == 0 { 0x0000_aae4 } else { remap };
    let select = |cross_shift: u32, out_shift: u32| -> u8 {
        match (r >> cross_shift) & 0x03 {
            0 => 0,
            1 => 255,
            _ => px[((r >> out_shift) & 0x03) as usize],
        }
    };
    [
        select(10, 2), // R
        select(12, 4), // G
        select(14, 6), // B
        select(8, 0),  // A
    ]
}

fn decode_argb8_linear(
    vram: &[u8],
    width: usize,
    height: usize,
    pitch: u32,
    remap: u32,
) -> Result<Vec<u8>> {
    let row_bytes = width
        .checked_mul(4)
        .ok_or_else(|| GfxError::InvalidGim("PHYR texture width overflow".into()))?;
    let stride = if pitch == 0 {
        row_bytes
    } else {
        pitch as usize
    };
    if stride < row_bytes {
        return Err(GfxError::InvalidGim(format!(
            "PHYR pitch {stride} smaller than row width {row_bytes}"
        )));
    }
    let last_row_end = height
        .saturating_sub(1)
        .checked_mul(stride)
        .and_then(|o| o.checked_add(row_bytes))
        .ok_or_else(|| GfxError::InvalidGim("PHYR buffer size overflow".into()))?;
    if vram.len() < last_row_end {
        return Err(GfxError::InvalidGim(format!(
            "PHYR linear ARGB8 buffer too small: need {last_row_end}, have {}",
            vram.len()
        )));
    }

    let mut out = vec![0u8; row_bytes * height];
    for y in 0..height {
        let src_row = &vram[y * stride..];
        let dst_row = &mut out[y * row_bytes..];
        for x in 0..width {
            let s = x * 4;
            let px = [src_row[s], src_row[s + 1], src_row[s + 2], src_row[s + 3]];
            dst_row[s..s + 4].copy_from_slice(&remap_argb8(px, remap));
        }
    }
    Ok(out)
}

/// Computes the linear RSX/NV40 2D Morton Z-order pixel index for `(x, y)` inside `w_pot x h_pot`.
#[inline]
fn morton_index_2d(mut x: usize, mut y: usize, mut w_pot: usize, mut h_pot: usize) -> usize {
    let mut idx = 0usize;
    let mut shift = 0usize;
    while w_pot > 1 || h_pot > 1 {
        if w_pot > 1 {
            idx |= (x & 1) << shift;
            x >>= 1;
            shift += 1;
            w_pot >>= 1;
        }
        if h_pot > 1 {
            idx |= (y & 1) << shift;
            y >>= 1;
            shift += 1;
            h_pot >>= 1;
        }
    }
    idx
}

fn decode_argb8_swizzled(vram: &[u8], width: usize, height: usize, remap: u32) -> Result<Vec<u8>> {
    let w_pot = width.next_power_of_two();
    let h_pot = height.next_power_of_two();
    let needed = w_pot
        .checked_mul(h_pot)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| GfxError::InvalidGim("PHYR swizzled buffer size overflow".into()))?;
    if vram.len() < needed {
        return Err(GfxError::InvalidGim(format!(
            "PHYR swizzled ARGB8 buffer too small: need {needed}, have {}",
            vram.len()
        )));
    }

    let mut out = vec![0u8; width * height * 4];
    for y in 0..height {
        for x in 0..width {
            let src = morton_index_2d(x, y, w_pot, h_pot) * 4;
            let px = [vram[src], vram[src + 1], vram[src + 2], vram[src + 3]];
            let dst = (y * width + x) * 4;
            out[dst..dst + 4].copy_from_slice(&remap_argb8(px, remap));
        }
    }
    Ok(out)
}

#[inline]
fn decode_rgb565(c: u16) -> [u8; 3] {
    let r = ((((c >> 11) & 0x1f) as u32 * 255 + 15) / 31) as u8;
    let g = ((((c >> 5) & 0x3f) as u32 * 255 + 31) / 63) as u8;
    let b = (((c & 0x1f) as u32 * 255 + 15) / 31) as u8;
    [r, g, b]
}

fn decode_bc1_color_block(blk: &[u8], allow_transparent: bool) -> ([[u8; 4]; 4], u32) {
    let c0_raw = u16::from_le_bytes([blk[0], blk[1]]);
    let c1_raw = u16::from_le_bytes([blk[2], blk[3]]);
    let indices = u32::from_le_bytes([blk[4], blk[5], blk[6], blk[7]]);
    let c0 = decode_rgb565(c0_raw);
    let c1 = decode_rgb565(c1_raw);

    let mut pal = [[0u8; 4]; 4];
    pal[0] = [c0[0], c0[1], c0[2], 255];
    pal[1] = [c1[0], c1[1], c1[2], 255];
    if !allow_transparent || c0_raw > c1_raw {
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
    (pal, indices)
}

fn decode_bc1(vram: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let bx_count = width.div_ceil(4);
    let by_count = height.div_ceil(4);
    let needed = bx_count
        .checked_mul(by_count)
        .and_then(|n| n.checked_mul(8))
        .ok_or_else(|| GfxError::InvalidGim("PHYR DXT1 buffer size overflow".into()))?;
    if vram.len() < needed {
        return Err(GfxError::InvalidGim(format!(
            "PHYR DXT1 buffer too small: need {needed}, have {}",
            vram.len()
        )));
    }

    let mut out = vec![0u8; width * height * 4];
    for by in 0..by_count {
        for bx in 0..bx_count {
            let blk = &vram[(by * bx_count + bx) * 8..];
            let (pal, indices) = decode_bc1_color_block(blk, true);
            for py in 0..4 {
                let y = by * 4 + py;
                if y >= height {
                    continue;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= width {
                        continue;
                    }
                    let pi = py * 4 + px;
                    let ci = ((indices >> (pi * 2)) & 0x03) as usize;
                    let dst = (y * width + x) * 4;
                    out[dst..dst + 4].copy_from_slice(&pal[ci]);
                }
            }
        }
    }
    Ok(out)
}

fn decode_bc3(vram: &[u8], width: usize, height: usize) -> Result<Vec<u8>> {
    let bx_count = width.div_ceil(4);
    let by_count = height.div_ceil(4);
    let needed = bx_count
        .checked_mul(by_count)
        .and_then(|n| n.checked_mul(16))
        .ok_or_else(|| GfxError::InvalidGim("PHYR DXT5 buffer size overflow".into()))?;
    if vram.len() < needed {
        return Err(GfxError::InvalidGim(format!(
            "PHYR DXT5 buffer too small: need {needed}, have {}",
            vram.len()
        )));
    }

    let mut out = vec![0u8; width * height * 4];
    for by in 0..by_count {
        for bx in 0..bx_count {
            let blk = &vram[(by * bx_count + bx) * 16..];
            let a0 = blk[0];
            let a1 = blk[1];
            let mut alphas = [0u8; 8];
            alphas[0] = a0;
            alphas[1] = a1;
            if a0 > a1 {
                for k in 1..=6 {
                    alphas[k + 1] =
                        (((7 - k as u16) * u16::from(a0) + (k as u16) * u16::from(a1) + 3) / 7)
                            as u8;
                }
            } else {
                for k in 1..=4 {
                    alphas[k + 1] =
                        (((5 - k as u16) * u16::from(a0) + (k as u16) * u16::from(a1) + 2) / 5)
                            as u8;
                }
                alphas[6] = 0;
                alphas[7] = 255;
            }
            let alpha_bits = u64::from(blk[2])
                | (u64::from(blk[3]) << 8)
                | (u64::from(blk[4]) << 16)
                | (u64::from(blk[5]) << 24)
                | (u64::from(blk[6]) << 32)
                | (u64::from(blk[7]) << 40);

            let (pal, c_indices) = decode_bc1_color_block(&blk[8..16], false);
            for py in 0..4 {
                let y = by * 4 + py;
                if y >= height {
                    continue;
                }
                for px in 0..4 {
                    let x = bx * 4 + px;
                    if x >= width {
                        continue;
                    }
                    let pi = py * 4 + px;
                    let ci = ((c_indices >> (pi * 2)) & 0x03) as usize;
                    let ai = ((alpha_bits >> (pi * 3)) & 0x07) as usize;
                    let mut col = pal[ci];
                    col[3] = alphas[ai];
                    let dst = (y * width + x) * 4;
                    out[dst..dst + 4].copy_from_slice(&col);
                }
            }
        }
    }
    Ok(out)
}

#[inline]
fn read_u16_be(data: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([data[off], data[off + 1]])
}

#[inline]
fn read_u32_be(data: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([data[off], data[off + 1], data[off + 2], data[off + 3]])
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

/// Builds a synthetic `PHYR` (`GCM\0`) `PTexture2D` buffer for ROM-free unit tests.
pub fn build_synthetic_phyre_texture(
    width: u16,
    height: u16,
    gcm_format: u8,
    remap: u32,
    pitch: u32,
    format_name: &str,
    vram_pixels: &[u8],
) -> Vec<u8> {
    let tex_off = PHYR_HEADER_MIN_SIZE;
    let marker_off = tex_off + GCM_TEX_OFFSET_BEFORE_MARKER;
    let fmt_bytes = format_name.as_bytes();
    let meta_len = marker_off + PTEXTURE2D_MARKER.len() + fmt_bytes.len() + 1;
    let mut out = vec![0u8; meta_len + vram_pixels.len()];

    out[0x00..0x04].copy_from_slice(PHYR_MAGIC);
    out[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
    out[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
    out[0x48..0x4c].copy_from_slice(&(vram_pixels.len() as u32).to_be_bytes());

    out[tex_off] = gcm_format;
    out[tex_off + 1] = 1; // mipmap count
    out[tex_off + 2] = 2; // 2D
    out[tex_off + 0x04..tex_off + 0x08].copy_from_slice(&remap.to_be_bytes());
    out[tex_off + 0x08..tex_off + 0x0a].copy_from_slice(&width.to_be_bytes());
    out[tex_off + 0x0a..tex_off + 0x0c].copy_from_slice(&height.to_be_bytes());
    out[tex_off + 0x0c..tex_off + 0x0e].copy_from_slice(&1u16.to_be_bytes()); // depth
    out[tex_off + 0x10..tex_off + 0x14].copy_from_slice(&pitch.to_be_bytes());

    out[marker_off..marker_off + PTEXTURE2D_MARKER.len()].copy_from_slice(PTEXTURE2D_MARKER);
    let fmt_off = marker_off + PTEXTURE2D_MARKER.len();
    out[fmt_off..fmt_off + fmt_bytes.len()].copy_from_slice(fmt_bytes);
    out[fmt_off + fmt_bytes.len()] = 0;

    out[meta_len..].copy_from_slice(vram_pixels);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minimal stored (uncompressed DEFLATE) gzip wrapper so unit tests avoid adding flate2.
    fn wrap_gzip_stored(payload: &[u8]) -> Vec<u8> {
        let mut out = vec![
            0x1f, 0x8b, 0x08, 0x00, // magic, deflate, flags
            0x00, 0x00, 0x00, 0x00, // mtime
            0x00, 0x03, // xfl, os
        ];
        // Split into <= 65535-byte stored DEFLATE blocks
        let mut pos = 0;
        while pos < payload.len() || payload.is_empty() {
            let chunk_len = (payload.len() - pos).min(65535);
            let is_final = pos + chunk_len >= payload.len();
            out.push(if is_final { 0x01 } else { 0x00 });
            let len = chunk_len as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(&payload[pos..pos + chunk_len]);
            pos += chunk_len;
            if is_final {
                break;
            }
        }
        let crc = crc32_ieee(payload);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out
    }

    fn crc32_ieee(bytes: &[u8]) -> u32 {
        let mut crc = !0u32;
        for &b in bytes {
            crc ^= u32::from(b);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xedb8_8320 & mask);
            }
        }
        !crc
    }

    #[test]
    fn decodes_linear_bgra8_with_pitch_and_remap() {
        // 2x2 linear BGRA8 with padded row stride = 12 bytes
        let vram = [
            10, 20, 30, 255, 40, 50, 60, 128, 0, 0, 0, 0, // row 0 + pad
            70, 80, 90, 200, 100, 110, 120, 255, 0, 0, 0, 0, // row 1 + pad
        ];
        let raw = build_synthetic_phyre_texture(
            2,
            2,
            CELL_GCM_TEXTURE_A8R8G8B8_LINEAR,
            0x0000_aa1b,
            12,
            "ARGB8",
            &vram,
        );
        assert!(is_phyre(&raw));
        let (hdr, img) = decode_phyre_texture_with_header(&raw).unwrap();
        assert_eq!(hdr.width, 2);
        assert_eq!(hdr.height, 2);
        assert_eq!(hdr.pitch, 12);
        assert_eq!(hdr.format_name, "ARGB8");
        assert_eq!(
            img.rgba,
            vec![
                90, 80, 70, 200, 120, 110, 100, 255, // top row (from GCM row 1)
                30, 20, 10, 255, 60, 50, 40, 128, // bottom row (from GCM row 0)
            ]
        );
    }

    #[test]
    fn decodes_swizzled_bgra8_and_rgba8_and_argb8_remaps() {
        // 4x2 non-square texture: Morton indices for (x, y)
        let w = 4usize;
        let h = 2usize;
        let mut vram_bgra = vec![0u8; w * h * 4];
        let mut vram_rgba = vec![0u8; w * h * 4];
        let mut vram_argb = vec![0u8; w * h * 4];
        let mut expected = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let r = (x * 60) as u8;
                let g = (y * 120) as u8;
                let b = (x * 20 + y * 50) as u8;
                let a = (100 + x * 30) as u8;
                let m = morton_index_2d(x, y, w, h) * 4;
                vram_bgra[m..m + 4].copy_from_slice(&[b, g, r, a]);
                vram_rgba[m..m + 4].copy_from_slice(&[r, g, b, a]);
                vram_argb[m..m + 4].copy_from_slice(&[a, r, g, b]);
                let d = ((h - 1 - y) * w + x) * 4;
                expected[d..d + 4].copy_from_slice(&[r, g, b, a]);
            }
        }

        let raw_bgra = build_synthetic_phyre_texture(
            4,
            2,
            CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED,
            0x0000_aa1b,
            0,
            "ARGB8",
            &vram_bgra,
        );
        assert_eq!(decode_phyre_texture(&raw_bgra).unwrap().rgba, expected);

        let raw_rgba = build_synthetic_phyre_texture(
            4,
            2,
            CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED,
            0x0000_aa93,
            0,
            "RGBA8",
            &vram_rgba,
        );
        assert_eq!(decode_phyre_texture(&raw_rgba).unwrap().rgba, expected);

        let raw_argb = build_synthetic_phyre_texture(
            4,
            2,
            CELL_GCM_TEXTURE_A8R8G8B8_SWIZZLED,
            0x0000_aae4,
            0,
            "ARGB8",
            &vram_argb,
        );
        assert_eq!(decode_phyre_texture(&raw_argb).unwrap().rgba, expected);
    }

    #[test]
    fn decodes_bc1_dxt1_opaque_and_transparent_modes() {
        // 6x3 non-multiple-of-4 DXT1 texture (2x1 blocks):
        // Block 0: c0=0xF800 (red), c1=0x001F (blue), c0 > c1 -> 4-color mode
        //   indices: px(0,0)=0(red), px(1,0)=1(blue), px(2,0)=2(2/3 red, 1/3 blue), px(3,0)=3(1/3 red, 2/3 blue)
        let mut vram = Vec::new();
        vram.extend_from_slice(&0xF800u16.to_le_bytes());
        vram.extend_from_slice(&0x001Fu16.to_le_bytes());
        vram.extend_from_slice(&0x0000_00e4u32.to_le_bytes());
        // Block 1: c0=0x0000 (black), c1=0x07E0 (green), c0 <= c1 -> 1-bit alpha mode
        //   indices: row0 = 0(black,255), 1(green,255), 2(half green,255), 3(transparent)
        vram.extend_from_slice(&0x0000u16.to_le_bytes());
        vram.extend_from_slice(&0x07E0u16.to_le_bytes());
        vram.extend_from_slice(&0x0000_00e4u32.to_le_bytes());

        let raw = build_synthetic_phyre_texture(
            6,
            3,
            CELL_GCM_TEXTURE_COMPRESSED_DXT1,
            0,
            0,
            "DXT1",
            &vram,
        );
        let img = decode_phyre_texture(&raw).unwrap();
        assert_eq!(img.width, 6);
        assert_eq!(img.height, 3);
        // GCM row 0 lands at top-down row `height - 1 = 2` (byte offset 2 * 6 * 4 = 48).
        let row_bottom = 2 * 6 * 4;
        assert_eq!(&img.rgba[row_bottom..row_bottom + 4], &[255, 0, 0, 255]);
        assert_eq!(&img.rgba[row_bottom + 4..row_bottom + 8], &[0, 0, 255, 255]);
        assert_eq!(
            &img.rgba[row_bottom + 8..row_bottom + 12],
            &[170, 0, 85, 255]
        );
        assert_eq!(
            &img.rgba[row_bottom + 12..row_bottom + 16],
            &[85, 0, 170, 255]
        );
        // Second block GCM row 0 -> bottom row x=4 (idx 0), x=5 (idx 1)
        assert_eq!(&img.rgba[row_bottom + 16..row_bottom + 20], &[0, 0, 0, 255]);
        assert_eq!(
            &img.rgba[row_bottom + 20..row_bottom + 24],
            &[0, 255, 0, 255]
        );
    }

    #[test]
    fn decodes_bc1_transparent_index_3() {
        let mut vram = Vec::new();
        vram.extend_from_slice(&0x0000u16.to_le_bytes());
        vram.extend_from_slice(&0x07E0u16.to_le_bytes());
        vram.extend_from_slice(&0x0000_00e4u32.to_le_bytes());
        let raw = build_synthetic_phyre_texture(
            4,
            1,
            CELL_GCM_TEXTURE_COMPRESSED_DXT1,
            0,
            0,
            "DXT1",
            &vram,
        );
        let img = decode_phyre_texture(&raw).unwrap();
        assert_eq!(&img.rgba[12..16], &[0, 0, 0, 0]);
        assert_eq!(&img.rgba[8..12], &[0, 127, 0, 255]);
    }

    #[test]
    fn decodes_bc3_dxt5_both_alpha_modes_and_gzip() {
        // Block 0: a0=255 > a1=0 (8-value mode), pixel 0=idx0(255), pixel 1=idx1(0), pixel 2=idx2(219)
        let mut vram = vec![0u8; 32];
        vram[0] = 255;
        vram[1] = 0;
        let alpha_bits0: u64 = (1 << 3) | (2 << 6); // pixel 0 = idx 0, pixel 1 = idx 1, pixel 2 = idx 2
        vram[2..8].copy_from_slice(&alpha_bits0.to_le_bytes()[..6]);
        // Color sub-block: c0=0x0000 <= c1=0xFFFF (BC3 always uses 4-color mode!)
        vram[8..10].copy_from_slice(&0x0000u16.to_le_bytes());
        vram[10..12].copy_from_slice(&0xFFFFu16.to_le_bytes());
        vram[12..16].copy_from_slice(&0x0000_00e4u32.to_le_bytes()); // 0,1,2,3

        // Block 1: a0=50 <= a1=150 (6-value + 0/255 mode):
        //   pixel 0=idx6(0), pixel 1=idx7(255), pixel 2=idx2(70)
        vram[16] = 50;
        vram[17] = 150;
        let alpha_bits1: u64 = 6 | (7 << 3) | (2 << 6);
        vram[18..24].copy_from_slice(&alpha_bits1.to_le_bytes()[..6]);
        vram[24..26].copy_from_slice(&0xF800u16.to_le_bytes());
        vram[26..28].copy_from_slice(&0xF800u16.to_le_bytes());
        vram[28..32].copy_from_slice(&0u32.to_le_bytes());

        let raw = build_synthetic_phyre_texture(
            8,
            4,
            CELL_GCM_TEXTURE_COMPRESSED_DXT45,
            0,
            0,
            "DXT5",
            &vram,
        );
        let gz = wrap_gzip_stored(&raw);
        let img = decode_phyre_texture(&gz).unwrap();
        assert_eq!(img.width, 8);
        assert_eq!(img.height, 4);
        // GCM row 0 lands at top-down row `height - 1 = 3` (byte offset 3 * 8 * 4 = 96).
        let rb = 3 * 8 * 4;
        assert_eq!(&img.rgba[rb..rb + 4], &[0, 0, 0, 255]);
        assert_eq!(&img.rgba[rb + 4..rb + 8], &[255, 255, 255, 0]);
        // idx 2 in 4-color mode between 0 and 255 -> 85; alpha idx 2 -> (6*255+3)/7 = 219
        assert_eq!(&img.rgba[rb + 8..rb + 12], &[85, 85, 85, 219]);
        // idx 3 in 4-color mode between 0 and 255 -> 170
        assert_eq!(&img.rgba[rb + 12..rb + 16], &[170, 170, 170, 255]);
        // Block 1 at x=4,5,6 (byte offsets rb+16, rb+20, rb+24)
        assert_eq!(&img.rgba[rb + 16..rb + 20], &[255, 0, 0, 0]);
        assert_eq!(&img.rgba[rb + 20..rb + 24], &[255, 0, 0, 255]);
        assert_eq!(&img.rgba[rb + 24..rb + 28], &[255, 0, 0, 70]);
    }

    #[test]
    fn skips_ptexture2d_marker_inside_packed_namespace() {
        let mut fake_ns = vec![0u8; 0x80];
        // Place decoy "PTexture2D\0PTexture2DBase\0" inside namespace bytes with ASCII 'C' at -0x6c
        fake_ns[0x04] = b'C';
        let decoy = b"PTexture2D\0PTexture2DBase\0";
        fake_ns[0x70..0x70 + decoy.len() - 10].copy_from_slice(&decoy[..decoy.len() - 10]);

        let vram = [10, 20, 30, 255];
        let tex_off = PHYR_HEADER_MIN_SIZE + fake_ns.len();
        let marker_off = tex_off + GCM_TEX_OFFSET_BEFORE_MARKER;
        let fmt = b"ARGB8\0";
        let meta_len = marker_off + PTEXTURE2D_MARKER.len() + fmt.len();
        let mut raw = vec![0u8; meta_len + vram.len()];

        raw[0x00..0x04].copy_from_slice(PHYR_MAGIC);
        raw[0x04..0x08].copy_from_slice(&(PHYR_HEADER_MIN_SIZE as u32).to_be_bytes());
        raw[0x08..0x0c].copy_from_slice(&(fake_ns.len() as u32).to_be_bytes());
        raw[0x0c..0x10].copy_from_slice(PHYR_PLATFORM_GCM);
        raw[0x48..0x4c].copy_from_slice(&(vram.len() as u32).to_be_bytes());
        raw[PHYR_HEADER_MIN_SIZE..tex_off].copy_from_slice(&fake_ns);

        raw[tex_off] = CELL_GCM_TEXTURE_A8R8G8B8_LINEAR;
        raw[tex_off + 0x04..tex_off + 0x08].copy_from_slice(&0x0000_aa1bu32.to_be_bytes());
        raw[tex_off + 0x08..tex_off + 0x0a].copy_from_slice(&1u16.to_be_bytes());
        raw[tex_off + 0x0a..tex_off + 0x0c].copy_from_slice(&1u16.to_be_bytes());
        raw[tex_off + 0x10..tex_off + 0x14].copy_from_slice(&4u32.to_be_bytes());
        raw[marker_off..marker_off + PTEXTURE2D_MARKER.len()].copy_from_slice(PTEXTURE2D_MARKER);
        raw[marker_off + PTEXTURE2D_MARKER.len()..meta_len].copy_from_slice(fmt);
        raw[meta_len..].copy_from_slice(&vram);

        let (hdr, img) = decode_phyre_texture_with_header(&raw).unwrap();
        assert_eq!(hdr.format_name, "ARGB8");
        assert_eq!(img.width, 1);
        assert_eq!(img.height, 1);
        assert_eq!(img.rgba, vec![30, 20, 10, 255]);
    }
}
