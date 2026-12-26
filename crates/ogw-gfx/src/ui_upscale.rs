use serde::{Deserialize, Serialize};

use crate::gim::{DecodedGim, GimPixelFormat};

/// Maximum source dimension allowed for automatic PC-recomp UI upscaling.
/// Textures at or above this width or height (e.g. PS3 720p/1080p plates) pass through untouched.
const MAX_UPSCALE_SOURCE_DIM: u32 = 1024;
/// Maximum output dimension allowed after scaling to avoid GPU texture bloat.
const MAX_UPSCALE_OUTPUT_DIM: u32 = 2048;
/// Lanczos kernel lobe radius (`a = 3`).
const LANCZOS_RADIUS: f32 = 3.0;
/// Gentle edge-preserving unsharp mask strength.
const UNSHARP_STRENGTH: f32 = 0.35;
/// Unsharp mask threshold (`6 / 255`) to avoid amplifying subtle noise or ringing.
const UNSHARP_THRESHOLD: f32 = 6.0 / 255.0;

/// Upscaling strategy selector for Legacy native UI textures.
///
/// Reserved future variants:
/// - `ExternalHdPack` — load pre-authored HD replacement packs mapped by slot ID
/// - `CrispAnime` — edge-preserving pixel-art / anime vectorization (e.g., xBRZ-class filter)
/// - `Auto` — prefer external HD packs, falling back to algorithmic upscaling
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiUpscaleMethod {
    #[default]
    None,
    /// Premultiplied-alpha separable Lanczos-3 resampling with gentle edge-preserving unsharp mask.
    LanczosSharpen,
}

/// Configuration for the optional Legacy UI texture upscaling pipeline stage.
///
/// Disabled by default so decoded native UI textures upload untouched at zero runtime cost.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiUpscaleConfig {
    pub enabled: bool,
    pub target_scale: u8,
    pub method: UiUpscaleMethod,
    pub allow_loose_hd_packs: bool,
}

impl Default for UiUpscaleConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            target_scale: 1,
            method: UiUpscaleMethod::None,
            allow_loose_hd_packs: false,
        }
    }
}

impl UiUpscaleConfig {
    /// Clamps `target_scale` into the safe `1..=4` range.
    pub fn sanitized(mut self) -> Self {
        self.target_scale = self.target_scale.clamp(1, 4);
        self
    }
}

/// Resolution and scaling metadata attached to a resolved Legacy UI texture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiTextureMeta {
    pub source_width: u32,
    pub source_height: u32,
    pub effective_scale: f32,
    pub is_upscaled: bool,
}

impl UiTextureMeta {
    /// Constructs metadata describing an unmodified native-resolution UI texture.
    pub fn native(width: u32, height: u32) -> Self {
        Self {
            source_width: width,
            source_height: height,
            effective_scale: 1.0,
            is_upscaled: false,
        }
    }
}

/// Extension trait for transforming decoded Legacy UI textures prior to GPU upload.
pub trait UiTextureUpscaler: Send + Sync {
    /// Optional pre-upload transform stage for Legacy UI textures.
    /// Returning `None` preserves the original decoded texture untouched.
    fn process_ui_texture(
        &self,
        slot_id: &str,
        source: &DecodedGim,
        config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)>;
}

/// Zero-overhead default [`UiTextureUpscaler`] that preserves every native texture unchanged.
#[derive(Debug, Default, Clone, Copy)]
pub struct PassthroughUiUpscaler;

impl UiTextureUpscaler for PassthroughUiUpscaler {
    fn process_ui_texture(
        &self,
        _slot_id: &str,
        _source: &DecodedGim,
        _config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)> {
        None
    }
}

/// Pure-Rust PC-recomp [`UiTextureUpscaler`] performing premultiplied-alpha separable Lanczos-3
/// resampling followed by a gentle alpha-weighted edge-preserving unsharp mask.
#[derive(Debug, Default, Clone, Copy)]
pub struct RecompUiUpscaler;

impl UiTextureUpscaler for RecompUiUpscaler {
    fn process_ui_texture(
        &self,
        _slot_id: &str,
        source: &DecodedGim,
        config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)> {
        if !config.enabled
            || config.method != UiUpscaleMethod::LanczosSharpen
            || config.target_scale <= 1
        {
            return None;
        }
        let src_w = source.width;
        let src_h = source.height;
        if src_w == 0 || src_h == 0 {
            return None;
        }
        let expected_len = (src_w as usize)
            .checked_mul(src_h as usize)?
            .checked_mul(4)?;
        if source.rgba.len() < expected_len {
            return None;
        }
        // Skip already-HD plates (e.g. PS3 720p/1080p UI textures).
        if src_w >= MAX_UPSCALE_SOURCE_DIM || src_h >= MAX_UPSCALE_SOURCE_DIM {
            return None;
        }
        let scale = u32::from(config.target_scale.clamp(2, 4));
        let dst_w = src_w.checked_mul(scale)?;
        let dst_h = src_h.checked_mul(scale)?;
        if dst_w > MAX_UPSCALE_OUTPUT_DIM || dst_h > MAX_UPSCALE_OUTPUT_DIM {
            return None;
        }

        let rgba = upscale_lanczos_sharpen(
            &source.rgba[..expected_len],
            src_w as usize,
            src_h as usize,
            dst_w as usize,
            dst_h as usize,
            scale as f32,
        );
        let upscaled = DecodedGim {
            width: dst_w,
            height: dst_h,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: source.file_info.clone(),
        };
        let meta = UiTextureMeta {
            source_width: src_w,
            source_height: src_h,
            effective_scale: scale as f32,
            is_upscaled: true,
        };
        Some((upscaled, meta))
    }
}

struct LanczosTap {
    weights: Vec<(usize, f32)>,
    i0: usize,
    i1: usize,
}

fn sinc(x: f32) -> f32 {
    if x.abs() < 1e-6 {
        1.0
    } else {
        let px = std::f32::consts::PI * x;
        px.sin() / px
    }
}

fn lanczos3(x: f32) -> f32 {
    let ax = x.abs();
    if ax >= LANCZOS_RADIUS {
        0.0
    } else {
        sinc(x) * sinc(x / LANCZOS_RADIUS)
    }
}

fn build_lanczos_taps(src_len: usize, dst_len: usize, scale: f32) -> Vec<LanczosTap> {
    let max_i = src_len.saturating_sub(1);
    let mut taps = Vec::with_capacity(dst_len);
    for dst_i in 0..dst_len {
        let center = (dst_i as f32 + 0.5) / scale - 0.5;
        let start = (center - LANCZOS_RADIUS).floor() as isize;
        let end = (center + LANCZOS_RADIUS).ceil() as isize;
        let mut weights = Vec::with_capacity((end - start + 1).max(0) as usize);
        let mut sum = 0.0f32;
        for k in start..=end {
            let w = lanczos3(center - k as f32);
            if w.abs() > 1e-7 {
                let idx = k.clamp(0, max_i as isize) as usize;
                weights.push((idx, w));
                sum += w;
            }
        }
        if sum.abs() > 1e-7 {
            let inv = 1.0 / sum;
            for (_, w) in &mut weights {
                *w *= inv;
            }
        } else {
            let nearest = center.round().clamp(0.0, max_i as f32) as usize;
            weights.push((nearest, 1.0));
        }
        let i0 = center.floor().clamp(0.0, max_i as f32) as usize;
        let i1 = center.ceil().clamp(0.0, max_i as f32) as usize;
        taps.push(LanczosTap { weights, i0, i1 });
    }
    taps
}

#[inline]
fn clamp_pair(v: f32, a: f32, b: f32) -> f32 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    v.clamp(lo, hi)
}

fn upscale_lanczos_sharpen(
    src_rgba: &[u8],
    src_w: usize,
    src_h: usize,
    dst_w: usize,
    dst_h: usize,
    scale: f32,
) -> Vec<u8> {
    // 1. Convert straight RGBA8 to premultiplied linear-ish float RGBA in 0.0..=1.0.
    let inv255 = 1.0 / 255.0;
    let mut premul_src = vec![[0.0f32; 4]; src_w * src_h];
    for (dst, px) in premul_src.iter_mut().zip(src_rgba.chunks_exact(4)) {
        let a = px[3] as f32 * inv255;
        if a > 0.0 {
            dst[0] = px[0] as f32 * inv255 * a;
            dst[1] = px[1] as f32 * inv255 * a;
            dst[2] = px[2] as f32 * inv255 * a;
            dst[3] = a;
        }
    }

    // 2. Separable Lanczos-3 horizontal pass with anti-ringing local bracketing clamp.
    let x_taps = build_lanczos_taps(src_w, dst_w, scale);
    let mut horiz = vec![[0.0f32; 4]; dst_w * src_h];
    for y in 0..src_h {
        let src_row = &premul_src[y * src_w..(y + 1) * src_w];
        let dst_row = &mut horiz[y * dst_w..(y + 1) * dst_w];
        for (x, tap) in x_taps.iter().enumerate() {
            let mut acc = [0.0f32; 4];
            for &(sx, w) in &tap.weights {
                let p = src_row[sx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let p0 = src_row[tap.i0];
            let p1 = src_row[tap.i1];
            let a = clamp_pair(acc[3], p0[3], p1[3]).clamp(0.0, 1.0);
            if a <= 1e-4 {
                dst_row[x] = [0.0; 4];
            } else {
                dst_row[x] = [
                    clamp_pair(acc[0], p0[0], p1[0]).clamp(0.0, a),
                    clamp_pair(acc[1], p0[1], p1[1]).clamp(0.0, a),
                    clamp_pair(acc[2], p0[2], p1[2]).clamp(0.0, a),
                    a,
                ];
            }
        }
    }

    // 3. Separable Lanczos-3 vertical pass with anti-ringing local bracketing clamp.
    let y_taps = build_lanczos_taps(src_h, dst_h, scale);
    let mut resampled = vec![[0.0f32; 4]; dst_w * dst_h];
    for (y, tap) in y_taps.iter().enumerate() {
        let dst_row = &mut resampled[y * dst_w..(y + 1) * dst_w];
        let row0 = &horiz[tap.i0 * dst_w..(tap.i0 + 1) * dst_w];
        let row1 = &horiz[tap.i1 * dst_w..(tap.i1 + 1) * dst_w];
        for x in 0..dst_w {
            let mut acc = [0.0f32; 4];
            for &(sy, w) in &tap.weights {
                let p = horiz[sy * dst_w + x];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let p0 = row0[x];
            let p1 = row1[x];
            let a = clamp_pair(acc[3], p0[3], p1[3]).clamp(0.0, 1.0);
            if a <= 1e-4 {
                dst_row[x] = [0.0; 4];
            } else {
                dst_row[x] = [
                    clamp_pair(acc[0], p0[0], p1[0]).clamp(0.0, a),
                    clamp_pair(acc[1], p0[1], p1[1]).clamp(0.0, a),
                    clamp_pair(acc[2], p0[2], p1[2]).clamp(0.0, a),
                    a,
                ];
            }
        }
    }

    // 4. Gentle alpha-weighted radius-1 box-blur unsharp mask in straight RGB space
    //    (prevents dark fringe halos along transparent-to-opaque edges), then encode RGBA8.
    let mut out = vec![0u8; dst_w * dst_h * 4];
    for y in 0..dst_h {
        let y_min = y.saturating_sub(1);
        let y_max = (y + 1).min(dst_h - 1);
        for x in 0..dst_w {
            let idx = y * dst_w + x;
            let p = resampled[idx];
            let out_base = idx * 4;
            if p[3] <= 1e-4 {
                continue;
            }
            let a_u8 = (p[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            if a_u8 == 0 {
                continue;
            }

            let x_min = x.saturating_sub(1);
            let x_max = (x + 1).min(dst_w - 1);
            let mut sum_rgb = [0.0f32; 3];
            let mut sum_a = 0.0f32;
            for ny in y_min..=y_max {
                let row = &resampled[ny * dst_w..(ny + 1) * dst_w];
                for &np in &row[x_min..=x_max] {
                    if np[3] > 1e-4 {
                        sum_rgb[0] += np[0];
                        sum_rgb[1] += np[1];
                        sum_rgb[2] += np[2];
                        sum_a += np[3];
                    }
                }
            }

            let inv_a = 1.0 / p[3];
            let inv_sum_a = if sum_a > 1e-5 { 1.0 / sum_a } else { 0.0 };
            for c in 0..3 {
                let straight = (p[c] * inv_a).clamp(0.0, 1.0);
                let blur = (sum_rgb[c] * inv_sum_a).clamp(0.0, 1.0);
                let diff = straight - blur;
                let final_c = if diff.abs() > UNSHARP_THRESHOLD {
                    (straight + diff * UNSHARP_STRENGTH).clamp(0.0, 1.0)
                } else {
                    straight
                };
                out[out_base + c] = (final_c * 255.0).round().clamp(0.0, 255.0) as u8;
            }
            out[out_base + 3] = a_u8;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gim::GimPixelFormat;

    #[test]
    fn upscale_config_defaults_and_sanitizes_scale() {
        let cfg = UiUpscaleConfig::default();
        assert!(!cfg.enabled);
        assert_eq!(cfg.target_scale, 1);
        assert_eq!(cfg.method, UiUpscaleMethod::None);
        assert!(!cfg.allow_loose_hd_packs);

        let low = UiUpscaleConfig {
            target_scale: 0,
            ..cfg.clone()
        }
        .sanitized();
        assert_eq!(low.target_scale, 1);

        let high = UiUpscaleConfig {
            target_scale: 9,
            ..cfg
        }
        .sanitized();
        assert_eq!(high.target_scale, 4);

        let mid = UiUpscaleConfig {
            target_scale: 3,
            ..UiUpscaleConfig::default()
        }
        .sanitized();
        assert_eq!(mid.target_scale, 3);
    }

    #[test]
    fn texture_meta_native_reports_unscaled_dimensions() {
        let meta = UiTextureMeta::native(512, 112);
        assert_eq!(meta.source_width, 512);
        assert_eq!(meta.source_height, 112);
        assert!((meta.effective_scale - 1.0).abs() < f32::EPSILON);
        assert!(!meta.is_upscaled);
    }

    #[test]
    fn passthrough_upscaler_always_returns_none() {
        let upscaler = PassthroughUiUpscaler;
        let sample = DecodedGim {
            width: 4,
            height: 4,
            rgba: vec![255u8; 4 * 4 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cfg = UiUpscaleConfig {
            enabled: true,
            target_scale: 4,
            method: UiUpscaleMethod::None,
            allow_loose_hd_packs: true,
        };
        assert!(upscaler
            .process_ui_texture("dialogue_window", &sample, &cfg)
            .is_none());
    }

    #[test]
    fn recomp_upscaler_returns_none_when_disabled_or_none_method_or_scale_one() {
        let upscaler = RecompUiUpscaler;
        let sample = DecodedGim {
            width: 8,
            height: 8,
            rgba: vec![200u8; 8 * 8 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let disabled = UiUpscaleConfig {
            enabled: false,
            target_scale: 2,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        assert!(upscaler
            .process_ui_texture("dialogue_window", &sample, &disabled)
            .is_none());

        let none_method = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::None,
            allow_loose_hd_packs: false,
        };
        assert!(upscaler
            .process_ui_texture("dialogue_window", &sample, &none_method)
            .is_none());

        let scale_one = UiUpscaleConfig {
            enabled: true,
            target_scale: 1,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        assert!(upscaler
            .process_ui_texture("dialogue_window", &sample, &scale_one)
            .is_none());
    }

    #[test]
    fn recomp_upscaler_doubles_dimensions_preserves_colors_and_avoids_dark_fringes() {
        let upscaler = RecompUiUpscaler;
        let w = 16u32;
        let h = 16u32;
        // Left half transparent black (0,0,0,0), right half solid pure white (255,255,255,255).
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in (w / 2)..w {
                let idx = ((y * w + x) * 4) as usize;
                rgba[idx..idx + 4].copy_from_slice(&[255, 255, 255, 255]);
            }
        }
        let sample = DecodedGim {
            width: w,
            height: h,
            rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cfg = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        let (out, meta) = upscaler
            .process_ui_texture("dialogue_window", &sample, &cfg)
            .expect("expected 2x upscaled texture");
        assert_eq!((out.width, out.height), (32, 32));
        assert_eq!(meta.source_width, 16);
        assert_eq!(meta.source_height, 16);
        assert!((meta.effective_scale - 2.0).abs() < f32::EPSILON);
        assert!(meta.is_upscaled);
        assert_eq!(out.rgba.len(), 32 * 32 * 4);

        // Verify transparent region stays cleanly transparent, opaque white stays pure white,
        // and semi-transparent edge pixels have zero dark fringe halos.
        let mut saw_transparent = false;
        let mut saw_opaque_white = false;
        for px in out.rgba.chunks_exact(4) {
            if px[3] == 0 {
                saw_transparent = true;
                assert_eq!(px, [0, 0, 0, 0]);
            } else {
                assert!(
                    px[0] >= 250 && px[1] >= 250 && px[2] >= 250,
                    "dark fringe detected along transparent-to-white edge: {px:?}"
                );
                if px[3] == 255 {
                    saw_opaque_white = true;
                    assert_eq!(px, [255, 255, 255, 255]);
                }
            }
        }
        assert!(saw_transparent);
        assert!(saw_opaque_white);

        // Verify solid non-white color is preserved accurately across the whole image.
        let mut solid_rgba = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..(8 * 8) {
            solid_rgba.extend_from_slice(&[64, 128, 220, 255]);
        }
        let solid = DecodedGim {
            width: 8,
            height: 8,
            rgba: solid_rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let (solid_out, _) = upscaler
            .process_ui_texture("solid_plate", &solid, &cfg)
            .expect("expected 2x solid plate");
        for px in solid_out.rgba.chunks_exact(4) {
            assert_eq!(px, [64, 128, 220, 255]);
        }
    }

    #[test]
    fn recomp_upscaler_skips_hd_and_oversized_outputs() {
        let upscaler = RecompUiUpscaler;
        let hd = DecodedGim {
            width: 1024,
            height: 64,
            rgba: vec![255u8; 1024 * 64 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cfg_2x = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        assert!(upscaler
            .process_ui_texture("ps3_plate", &hd, &cfg_2x)
            .is_none());

        // 600 * 4 = 2400 > 2048 -> skipped cleanly.
        let wide = DecodedGim {
            width: 600,
            height: 16,
            rgba: vec![255u8; 600 * 16 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cfg_4x = UiUpscaleConfig {
            enabled: true,
            target_scale: 4,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        assert!(upscaler
            .process_ui_texture("wide_bar", &wide, &cfg_4x)
            .is_none());
    }
}
