use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use serde::{Deserialize, Serialize};

use crate::gim::{DecodedGim, GimPixelFormat};
use crate::image_io::DecodedRgbaImage;

/// Maximum source dimension allowed for automatic PC-recomp UI upscaling.
/// Textures at or above this width or height (e.g. PS3 720p/1080p plates) pass through untouched.
const MAX_UPSCALE_SOURCE_DIM: u32 = 1024;
/// Maximum output dimension allowed after algorithmic scaling to avoid GPU texture bloat.
const MAX_UPSCALE_OUTPUT_DIM: u32 = 4096;
/// Maximum dimension allowed for externally authored loose HD replacement packs.
const MAX_HD_PACK_DIM: u32 = 4096;
/// Lanczos kernel lobe radius (`a = 3`).
const LANCZOS_RADIUS: f32 = 3.0;
/// Gentle edge-preserving unsharp mask strength.
const UNSHARP_STRENGTH: f32 = 0.35;
/// Unsharp mask threshold (`6 / 255`) to avoid amplifying subtle noise or ringing.
const UNSHARP_THRESHOLD: f32 = 6.0 / 255.0;
/// Smooth-gradient threshold used by `CrispAnime` to switch between bilinear smoothing and crisp edges.
const CRISP_ANIME_SMOOTH_THRESHOLD: f32 = 16.0;
/// Minimum diagonal gradient margin required before `CrispAnime` applies a corner bevel.
const CRISP_ANIME_EDGE_MARGIN: f32 = 4.0;

/// Upscaling strategy selector for Legacy native UI textures.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiUpscaleMethod {
    #[default]
    None,
    /// Premultiplied-alpha separable Lanczos-3 resampling with gentle edge-preserving unsharp mask.
    LanczosSharpen,
    /// Pure-Rust edge-preserving anime / pixel-art upscaler preserving sharp diagonal/curved edges
    /// and clean premultiplied-alpha boundaries without dark fringes (supports 2x, 3x, and 4x).
    CrispAnime,
    /// Load pre-authored loose HD replacement packs mapped by `slot_id` (no algorithmic fallback).
    ExternalHdPack,
    /// Prefer external loose HD replacement packs (when `allow_loose_hd_packs` is true),
    /// falling back to algorithmic upscaling (`LanczosSharpen`).
    Auto,
}

impl UiUpscaleMethod {
    /// UI cycle order for Settings selectors.
    pub const ALL: [Self; 5] = [
        Self::None,
        Self::Auto,
        Self::LanczosSharpen,
        Self::CrispAnime,
        Self::ExternalHdPack,
    ];

    /// Human-readable label for Settings overlays.
    pub fn label(self) -> &'static str {
        match self {
            Self::None => "Off (Native 1x)",
            Self::Auto => "Auto (HD Pack / Lanczos)",
            Self::LanczosSharpen => "Lanczos-3 + Sharpen",
            Self::CrispAnime => "Crisp Anime (Edge-Aware)",
            Self::ExternalHdPack => "External HD Pack Only",
        }
    }

    /// Compact label for status badges and HUD readouts.
    pub fn short_label(self) -> &'static str {
        match self {
            Self::None => "Off",
            Self::Auto => "Auto",
            Self::LanczosSharpen => "Lanczos",
            Self::CrispAnime => "Crisp",
            Self::ExternalHdPack => "HD Pack",
        }
    }

    /// Cycles through [`Self::ALL`] by `dir` (wrapping cleanly in both directions).
    pub fn cycle(self, dir: i32) -> Self {
        let len = Self::ALL.len() as i32;
        let idx = Self::ALL.iter().position(|&m| m == self).unwrap_or(0) as i32;
        let next = (idx + dir).rem_euclid(len) as usize;
        Self::ALL[next]
    }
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

const MAX_UPSCALE_CACHE_ENTRIES: usize = 64;
const MAX_UPSCALE_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_UPSCALE_CACHE_ITEM_BYTES: usize = 16 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct UpscaleCacheKey {
    src_w: u32,
    src_h: u32,
    scale: u32,
    method: UiUpscaleMethod,
    hash_lo: u64,
    hash_hi: u64,
}

#[derive(Default)]
struct RecompUpscaleCache {
    entries: HashMap<UpscaleCacheKey, DecodedRgbaImage>,
    order: VecDeque<UpscaleCacheKey>,
    total_bytes: usize,
}

impl RecompUpscaleCache {
    fn get(&self, key: &UpscaleCacheKey) -> Option<DecodedRgbaImage> {
        self.entries.get(key).cloned()
    }

    fn insert(&mut self, key: UpscaleCacheKey, image: DecodedRgbaImage) {
        let item_bytes = image.rgba.len();
        if item_bytes > MAX_UPSCALE_CACHE_ITEM_BYTES || self.entries.contains_key(&key) {
            return;
        }
        while self.entries.len() >= MAX_UPSCALE_CACHE_ENTRIES
            || self.total_bytes.saturating_add(item_bytes) > MAX_UPSCALE_CACHE_BYTES
        {
            let Some(evict_key) = self.order.pop_front() else {
                break;
            };
            if let Some(evicted) = self.entries.remove(&evict_key) {
                self.total_bytes = self.total_bytes.saturating_sub(evicted.rgba.len());
            }
        }
        self.total_bytes = self.total_bytes.saturating_add(item_bytes);
        self.order.push_back(key);
        self.entries.insert(key, image);
    }
}

fn global_upscale_cache() -> &'static Mutex<RecompUpscaleCache> {
    static CACHE: OnceLock<Mutex<RecompUpscaleCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(RecompUpscaleCache::default()))
}

fn hash_rgba_128(bytes: &[u8]) -> (u64, u64) {
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x9e37_79b9_7f4a_7c15;
    let (chunks, rem) = bytes.as_chunks::<8>();
    for chunk in chunks {
        let v = u64::from_le_bytes(*chunk);
        h1 = (h1 ^ v).wrapping_mul(0x0100_0000_01b3);
        h2 = h2.rotate_left(13) ^ v.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    }
    for &b in rem {
        let v = u64::from(b);
        h1 = (h1 ^ v).wrapping_mul(0x0100_0000_01b3);
        h2 = h2.rotate_left(7) ^ v.wrapping_mul(0x94d0_49bb_1331_11eb);
    }
    h1 ^= bytes.len() as u64;
    h2 ^= (bytes.len() as u64).rotate_left(32);
    (h1, h2)
}

/// Pure-Rust PC-recomp [`UiTextureUpscaler`] performing algorithmic premultiplied-alpha upscaling:
/// - [`UiUpscaleMethod::LanczosSharpen`] / [`UiUpscaleMethod::Auto`]: separable Lanczos-3 resampling
///   with a gentle alpha-weighted edge-preserving unsharp mask.
/// - [`UiUpscaleMethod::CrispAnime`]: edge-preserving directional bevel upscaler (xBR-inspired)
///   with subpixel SDF anti-aliasing for sharp diagonal and curved UI artwork at 2x, 3x, and 4x.
#[derive(Debug, Default, Clone, Copy)]
pub struct RecompUiUpscaler;

impl UiTextureUpscaler for RecompUiUpscaler {
    fn process_ui_texture(
        &self,
        _slot_id: &str,
        source: &DecodedGim,
        config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)> {
        if !config.enabled || config.target_scale <= 1 {
            return None;
        }
        match config.method {
            UiUpscaleMethod::LanczosSharpen
            | UiUpscaleMethod::Auto
            | UiUpscaleMethod::CrispAnime => {}
            UiUpscaleMethod::None | UiUpscaleMethod::ExternalHdPack => return None,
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

        let src_slice = &source.rgba[..expected_len];
        let (hash_lo, hash_hi) = hash_rgba_128(src_slice);
        let cache_key = UpscaleCacheKey {
            src_w,
            src_h,
            scale,
            method: config.method,
            hash_lo,
            hash_hi,
        };
        if let Some(cached) = global_upscale_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&cache_key)
        {
            let upscaled = DecodedGim {
                width: cached.width,
                height: cached.height,
                rgba: cached.rgba,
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
            return Some((upscaled, meta));
        }

        let rgba = match config.method {
            UiUpscaleMethod::CrispAnime => {
                upscale_crisp_anime(src_slice, src_w as usize, src_h as usize, scale as usize)
            }
            UiUpscaleMethod::LanczosSharpen | UiUpscaleMethod::Auto => upscale_lanczos_sharpen(
                src_slice,
                src_w as usize,
                src_h as usize,
                dst_w as usize,
                dst_h as usize,
                scale as f32,
            ),
            UiUpscaleMethod::None | UiUpscaleMethod::ExternalHdPack => unreachable!(),
        };
        global_upscale_cache()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(
                cache_key,
                DecodedRgbaImage {
                    width: dst_w,
                    height: dst_h,
                    rgba: rgba.clone(),
                },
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

/// Loads pre-authored loose HD UI texture replacements from mounted override directories.
///
/// Search order walks `override_dirs` from highest priority (`rev()`) and probes:
/// 1. `<dir>/<disc_id>/ui_hd`
/// 2. `<dir>/<disc_id_compact>/ui_hd` (skipped if identical to `disc_id`)
/// 3. `<dir>/<disc_id>/ui_skin`
/// 4. `<dir>/<disc_id_compact>/ui_skin`
/// 5. `<dir>/ui_hd`
/// 6. `<dir>/ui_skin`
///
/// Within each directory, `<slot_id>.png`, `<slot_id>.gim`, and `<slot_id>.gim.gz` are indexed
/// once at construction time; the highest-priority existing file wins.
#[derive(Debug, Clone)]
pub struct LooseHdPackUiUpscaler {
    index: HashMap<String, PathBuf>,
}

impl LooseHdPackUiUpscaler {
    pub fn new(override_dirs: Vec<PathBuf>, disc_id: impl Into<String>) -> Self {
        let disc_id = disc_id.into();
        let candidate_dirs = Self::candidate_dirs_for(&override_dirs, &disc_id);
        let mut index = HashMap::new();
        for dir in candidate_dirs {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut dir_hits: HashMap<String, (u8, PathBuf)> = HashMap::new();
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_file() {
                    continue;
                }
                let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                    continue;
                };
                let file_name_lower = file_name.to_ascii_lowercase();
                let (stem, rank) = if let Some(s) = file_name_lower.strip_suffix(".gim.gz") {
                    (s, 2u8)
                } else if let Some(s) = file_name_lower.strip_suffix(".gim") {
                    (s, 1u8)
                } else if let Some(s) = file_name_lower.strip_suffix(".png") {
                    (s, 0u8)
                } else {
                    continue;
                };
                if !is_valid_slot_id(stem) {
                    continue;
                }
                match dir_hits.get_mut(stem) {
                    Some((best_rank, best_path)) if rank < *best_rank => {
                        *best_rank = rank;
                        *best_path = path;
                    }
                    None => {
                        dir_hits.insert(stem.to_string(), (rank, path));
                    }
                    _ => {}
                }
            }
            for (stem, (_, path)) in dir_hits {
                index.entry(stem).or_insert(path);
            }
        }
        Self { index }
    }

    fn candidate_dirs_for(override_dirs: &[PathBuf], disc_id: &str) -> Vec<PathBuf> {
        let disc_id = disc_id.trim();
        let disc_compact = disc_id.replace('-', "");
        let has_compact = !disc_compact.is_empty() && disc_compact != disc_id;
        let mut dirs = Vec::new();
        for base in override_dirs.iter().rev() {
            if !disc_id.is_empty() {
                dirs.push(base.join(disc_id).join("ui_hd"));
                if has_compact {
                    dirs.push(base.join(&disc_compact).join("ui_hd"));
                }
                dirs.push(base.join(disc_id).join("ui_skin"));
                if has_compact {
                    dirs.push(base.join(&disc_compact).join("ui_skin"));
                }
            }
            dirs.push(base.join("ui_hd"));
            dirs.push(base.join("ui_skin"));
        }
        dirs
    }
}

fn is_valid_slot_id(slot_id: &str) -> bool {
    !slot_id.trim().is_empty()
        && !slot_id.contains('/')
        && !slot_id.contains('\\')
        && !slot_id.contains("..")
        && !slot_id.contains('\0')
}

impl UiTextureUpscaler for LooseHdPackUiUpscaler {
    fn process_ui_texture(
        &self,
        slot_id: &str,
        source: &DecodedGim,
        config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)> {
        let active = config.enabled
            && (config.method == UiUpscaleMethod::ExternalHdPack
                || (config.allow_loose_hd_packs && config.method != UiUpscaleMethod::None));
        if !active || self.index.is_empty() || !is_valid_slot_id(slot_id) {
            return None;
        }

        let lookup_key = slot_id.to_ascii_lowercase();
        let found_path = self.index.get(&lookup_key)?;

        let bytes = std::fs::read(found_path).ok()?;
        let decoded = crate::image_io::decode_image_rgba(&bytes).ok()?;
        if decoded.width == 0
            || decoded.height == 0
            || decoded.width > MAX_HD_PACK_DIM
            || decoded.height > MAX_HD_PACK_DIM
        {
            return None;
        }

        let sx = decoded.width as f32 / source.width.max(1) as f32;
        let sy = decoded.height as f32 / source.height.max(1) as f32;
        let effective_scale = (sx + sy) * 0.5;
        let img = DecodedGim {
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: source.file_info.clone(),
        };
        let meta = UiTextureMeta {
            source_width: source.width,
            source_height: source.height,
            effective_scale,
            is_upscaled: true,
        };
        Some((img, meta))
    }
}

/// Composite [`UiTextureUpscaler`] that checks [`LooseHdPackUiUpscaler`] first and falls back
/// to [`RecompUiUpscaler`] when no loose HD replacement matches `slot_id`.
#[derive(Debug, Clone)]
pub struct CompositeUiUpscaler {
    hd_pack: LooseHdPackUiUpscaler,
    recomp: RecompUiUpscaler,
}

impl CompositeUiUpscaler {
    pub fn new(override_dirs: Vec<PathBuf>, disc_id: impl Into<String>) -> Self {
        Self {
            hd_pack: LooseHdPackUiUpscaler::new(override_dirs, disc_id),
            recomp: RecompUiUpscaler,
        }
    }
}

impl UiTextureUpscaler for CompositeUiUpscaler {
    fn process_ui_texture(
        &self,
        slot_id: &str,
        source: &DecodedGim,
        config: &UiUpscaleConfig,
    ) -> Option<(DecodedGim, UiTextureMeta)> {
        self.hd_pack
            .process_ui_texture(slot_id, source, config)
            .or_else(|| self.recomp.process_ui_texture(slot_id, source, config))
    }
}

struct FlatLanczosTaps {
    entries: Vec<(usize, f32)>,
    ranges: Vec<(usize, usize, usize, usize)>,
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

fn build_lanczos_taps(src_len: usize, dst_len: usize, scale: f32) -> FlatLanczosTaps {
    let max_i = src_len.saturating_sub(1);
    let mut entries = Vec::with_capacity(dst_len * (LANCZOS_RADIUS as usize * 2 + 2));
    let mut ranges = Vec::with_capacity(dst_len);
    for dst_i in 0..dst_len {
        let center = (dst_i as f32 + 0.5) / scale - 0.5;
        let start = (center - LANCZOS_RADIUS).floor() as isize;
        let end = (center + LANCZOS_RADIUS).ceil() as isize;
        let entry_start = entries.len();
        let mut sum = 0.0f32;
        for k in start..=end {
            let w = lanczos3(center - k as f32);
            if w.abs() > 1e-7 {
                let idx = k.clamp(0, max_i as isize) as usize;
                entries.push((idx, w));
                sum += w;
            }
        }
        if sum.abs() > 1e-7 {
            let inv = 1.0 / sum;
            for (_, w) in &mut entries[entry_start..] {
                *w *= inv;
            }
        } else {
            let nearest = center.round().clamp(0.0, max_i as f32) as usize;
            entries.push((nearest, 1.0));
        }
        let i0 = center.floor().clamp(0.0, max_i as f32) as usize;
        let i1 = center.ceil().clamp(0.0, max_i as f32) as usize;
        ranges.push((entry_start, entries.len(), i0, i1));
    }
    FlatLanczosTaps { entries, ranges }
}

#[inline]
fn clamp_pair(v: f32, a: f32, b: f32) -> f32 {
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    v.clamp(lo, hi)
}

#[inline]
fn fill_horiz_box_sum_row(resampled: &[[f32; 4]], y: usize, w: usize, out_row: &mut [[f32; 4]]) {
    let src_row = &resampled[y * w..(y + 1) * w];
    for (x, slot) in out_row.iter_mut().enumerate().take(w) {
        let x_min = x.saturating_sub(1);
        let x_max = (x + 1).min(w - 1);
        let mut sum = [0.0f32; 4];
        for &np in &src_row[x_min..=x_max] {
            if np[3] > 1e-4 {
                sum[0] += np[0];
                sum[1] += np[1];
                sum[2] += np[2];
                sum[3] += np[3];
            }
        }
        *slot = sum;
    }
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
    for (dst, px) in premul_src.iter_mut().zip(src_rgba.as_chunks::<4>().0) {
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
        for (x, &(entry_start, entry_end, i0, i1)) in x_taps.ranges.iter().enumerate() {
            let mut acc = [0.0f32; 4];
            for &(sx, w) in &x_taps.entries[entry_start..entry_end] {
                let p = src_row[sx];
                acc[0] += p[0] * w;
                acc[1] += p[1] * w;
                acc[2] += p[2] * w;
                acc[3] += p[3] * w;
            }
            let p0 = src_row[i0];
            let p1 = src_row[i1];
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
    for (y, &(entry_start, entry_end, i0, i1)) in y_taps.ranges.iter().enumerate() {
        let dst_row = &mut resampled[y * dst_w..(y + 1) * dst_w];
        let row0 = &horiz[i0 * dst_w..(i0 + 1) * dst_w];
        let row1 = &horiz[i1 * dst_w..(i1 + 1) * dst_w];
        for x in 0..dst_w {
            let mut acc = [0.0f32; 4];
            for &(sy, w) in &y_taps.entries[entry_start..entry_end] {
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

    // 4. Separable (3-row rolling horizontal + vertical, 6 taps vs 9) alpha-weighted radius-1
    //    box-blur unsharp mask in straight RGB space (prevents dark fringe halos along
    //    transparent-to-opaque edges), then encode RGBA8.
    let mut out = vec![0u8; dst_w * dst_h * 4];
    if dst_w == 0 || dst_h == 0 {
        return out;
    }
    let mut h_ring = vec![[0.0f32; 4]; dst_w * 3];
    fill_horiz_box_sum_row(&resampled, 0, dst_w, &mut h_ring[..dst_w]);
    if dst_h > 1 {
        fill_horiz_box_sum_row(&resampled, 1, dst_w, &mut h_ring[dst_w..dst_w * 2]);
    }
    for y in 0..dst_h {
        let y_min = y.saturating_sub(1);
        let y_max = (y + 1).min(dst_h - 1);
        if y > 0 && y + 1 < dst_h {
            let slot = (y + 1) % 3;
            fill_horiz_box_sum_row(
                &resampled,
                y + 1,
                dst_w,
                &mut h_ring[slot * dst_w..(slot + 1) * dst_w],
            );
        }
        let r0 = &h_ring[(y_min % 3) * dst_w..((y_min % 3) + 1) * dst_w];
        let r1 = &h_ring[(y % 3) * dst_w..((y % 3) + 1) * dst_w];
        let r2 = &h_ring[(y_max % 3) * dst_w..((y_max % 3) + 1) * dst_w];
        let has_prev = y != y_min;
        let has_next = y != y_max;
        let src_row = &resampled[y * dst_w..(y + 1) * dst_w];

        for x in 0..dst_w {
            let p = src_row[x];
            let out_base = (y * dst_w + x) * 4;
            if p[3] <= 1e-4 {
                continue;
            }
            let a_u8 = (p[3] * 255.0).round().clamp(0.0, 255.0) as u8;
            if a_u8 == 0 {
                continue;
            }

            let mut sum_rgb = [r1[x][0], r1[x][1], r1[x][2]];
            let mut sum_a = r1[x][3];
            if has_prev {
                sum_rgb[0] += r0[x][0];
                sum_rgb[1] += r0[x][1];
                sum_rgb[2] += r0[x][2];
                sum_a += r0[x][3];
            }
            if has_next {
                sum_rgb[0] += r2[x][0];
                sum_rgb[1] += r2[x][1];
                sum_rgb[2] += r2[x][2];
                sum_a += r2[x][3];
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

#[inline]
fn to_premul_buffer(src_rgba: &[u8], count: usize) -> Vec<[f32; 4]> {
    let inv255 = 1.0 / 255.0;
    let mut premul = vec![[0.0f32; 4]; count];
    for (dst, px) in premul.iter_mut().zip(src_rgba.as_chunks::<4>().0) {
        let a = px[3] as f32 * inv255;
        if a > 0.0 {
            dst[0] = px[0] as f32 * inv255 * a;
            dst[1] = px[1] as f32 * inv255 * a;
            dst[2] = px[2] as f32 * inv255 * a;
            dst[3] = a;
        }
    }
    premul
}

#[inline]
fn sample_clamped(buf: &[[f32; 4]], w: usize, h: usize, x: isize, y: isize) -> [f32; 4] {
    let cx = x.clamp(0, w.saturating_sub(1) as isize) as usize;
    let cy = y.clamp(0, h.saturating_sub(1) as isize) as usize;
    buf[cy * w + cx]
}

#[inline]
fn premul_color_dist(p: [f32; 4], q: [f32; 4]) -> f32 {
    let dr = p[0] - q[0];
    let dg = p[1] - q[1];
    let db = p[2] - q[2];
    let da = p[3] - q[3];
    let y = 0.299 * dr + 0.587 * dg + 0.114 * db;
    let u = -0.169 * dr - 0.331 * dg + 0.500 * db;
    let v = 0.500 * dr - 0.419 * dg - 0.081 * db;
    48.0 * y.abs() + 7.0 * u.abs() + 6.0 * v.abs() + 64.0 * da.abs()
}

#[inline]
fn lerp_premul(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    let inv = 1.0 - t;
    [
        a[0] * inv + b[0] * t,
        a[1] * inv + b[1] * t,
        a[2] * inv + b[2] * t,
        a[3] * inv + b[3] * t,
    ]
}

#[inline]
fn encode_premul_pixel(p: [f32; 4], dst: &mut [u8]) {
    if p[3] <= 1e-4 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    let a = p[3].clamp(0.0, 1.0);
    let a_u8 = (a * 255.0).round().clamp(0.0, 255.0) as u8;
    if a_u8 == 0 {
        dst.copy_from_slice(&[0, 0, 0, 0]);
        return;
    }
    let inv_a = 1.0 / a;
    dst[0] = ((p[0] * inv_a).clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[1] = ((p[1] * inv_a).clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[2] = ((p[2] * inv_a).clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    dst[3] = a_u8;
}

#[derive(Clone, Copy)]
struct CornerBevel {
    active: bool,
    color: [f32; 4],
    left_slope: bool,
    up_slope: bool,
}

impl CornerBevel {
    const NONE: Self = Self {
        active: false,
        color: [0.0; 4],
        left_slope: false,
        up_slope: false,
    };

    /// Evaluates the directional xBR-inspired edge bevel for a single quadrant rotated so that
    /// `(E, F, H, I)` points toward the quadrant's outer corner.
    #[allow(clippy::too_many_arguments)]
    fn detect(
        e: [f32; 4],
        b: [f32; 4],
        c: [f32; 4],
        d: [f32; 4],
        f: [f32; 4],
        f4: [f32; 4],
        g: [f32; 4],
        h: [f32; 4],
        h5: [f32; 4],
        i: [f32; 4],
        i4: [f32; 4],
        i5: [f32; 4],
    ) -> Self {
        let df = premul_color_dist(e, f);
        let dh = premul_color_dist(e, h);
        if df < CRISP_ANIME_EDGE_MARGIN && dh < CRISP_ANIME_EDGE_MARGIN {
            return Self::NONE;
        }
        let wd1 = premul_color_dist(e, c)
            + premul_color_dist(e, g)
            + premul_color_dist(i, h5)
            + premul_color_dist(i, f4)
            + 4.0 * premul_color_dist(h, f);
        let wd2 = premul_color_dist(h, d)
            + premul_color_dist(h, i5)
            + premul_color_dist(f, b)
            + premul_color_dist(f, i4)
            + 4.0 * premul_color_dist(e, i);

        if wd1 + CRISP_ANIME_EDGE_MARGIN >= wd2 {
            return Self::NONE;
        }

        // Only bevel when the corner neighbor (`F` or `H`) actually forms a coherent side
        // distinct from `E` and compatible with the diagonal crossing `F`–`H`.
        let fg = premul_color_dist(f, g);
        let hc = premul_color_dist(h, c);
        let left_slope = fg * 2.0 <= hc && premul_color_dist(e, g) > CRISP_ANIME_EDGE_MARGIN;
        let up_slope = hc * 2.0 <= fg && premul_color_dist(e, c) > CRISP_ANIME_EDGE_MARGIN;
        let color = if df <= dh { f } else { h };
        Self {
            active: true,
            color,
            left_slope,
            up_slope,
        }
    }

    /// Computes subpixel coverage `[0.0..=1.0]` inside the local rotated pixel coordinates
    /// `(u, v) in [0, 1]^2`, where `(1, 1)` is the outer corner facing neighbor `I`.
    #[inline]
    fn coverage(self, u: f32, v: f32, scale: f32) -> f32 {
        if !self.active {
            return 0.0;
        }
        let aa = 0.5 / scale.max(1.0);
        let signed = if self.left_slope && !self.up_slope {
            // 2:1 shallow slope from (0.0, 1.0) to (1.0, 0.5)
            0.5 * u + v - 1.0
        } else if self.up_slope && !self.left_slope {
            // 1:2 steep slope from (0.5, 1.0) to (1.0, 0.0)
            u + 0.5 * v - 1.0
        } else {
            // Pure 45-degree diagonal from (0.5, 1.0) to (1.0, 0.5)
            u + v - 1.5
        };
        ((signed + aa) / (2.0 * aa)).clamp(0.0, 1.0)
    }
}

fn upscale_crisp_anime(src_rgba: &[u8], src_w: usize, src_h: usize, scale: usize) -> Vec<u8> {
    let premul = to_premul_buffer(src_rgba, src_w * src_h);
    let dst_w = src_w * scale;
    let dst_h = src_h * scale;
    let mut out = vec![0u8; dst_w * dst_h * 4];
    let scale_f = scale as f32;

    for y in 0..src_h {
        let yi = y as isize;
        for x in 0..src_w {
            let xi = x as isize;
            let e = premul[y * src_w + x];

            let b = sample_clamped(&premul, src_w, src_h, xi, yi - 1);
            let d = sample_clamped(&premul, src_w, src_h, xi - 1, yi);
            let f = sample_clamped(&premul, src_w, src_h, xi + 1, yi);
            let h = sample_clamped(&premul, src_w, src_h, xi, yi + 1);

            let max_card_diff = premul_color_dist(e, b)
                .max(premul_color_dist(e, d))
                .max(premul_color_dist(e, f))
                .max(premul_color_dist(e, h));

            // Fast path for flat regions (exact solid color preservation).
            if max_card_diff <= 1e-4 {
                let mut enc = [0u8; 4];
                encode_premul_pixel(e, &mut enc);
                for sy in 0..scale {
                    let row_start = ((y * scale + sy) * dst_w + x * scale) * 4;
                    for sx in 0..scale {
                        let base = row_start + sx * 4;
                        out[base..base + 4].copy_from_slice(&enc);
                    }
                }
                continue;
            }

            let a = sample_clamped(&premul, src_w, src_h, xi - 1, yi - 1);
            let c = sample_clamped(&premul, src_w, src_h, xi + 1, yi - 1);
            let g = sample_clamped(&premul, src_w, src_h, xi - 1, yi + 1);
            let i = sample_clamped(&premul, src_w, src_h, xi + 1, yi + 1);

            let a0 = sample_clamped(&premul, src_w, src_h, xi - 2, yi - 1);
            let a1 = sample_clamped(&premul, src_w, src_h, xi - 1, yi - 2);
            let b1 = sample_clamped(&premul, src_w, src_h, xi, yi - 2);
            let c1 = sample_clamped(&premul, src_w, src_h, xi + 1, yi - 2);
            let c4 = sample_clamped(&premul, src_w, src_h, xi + 2, yi - 1);
            let d0 = sample_clamped(&premul, src_w, src_h, xi - 2, yi);
            let f4 = sample_clamped(&premul, src_w, src_h, xi + 2, yi);
            let g0 = sample_clamped(&premul, src_w, src_h, xi - 2, yi + 1);
            let g5 = sample_clamped(&premul, src_w, src_h, xi - 1, yi + 2);
            let h5 = sample_clamped(&premul, src_w, src_h, xi, yi + 2);
            let i4 = sample_clamped(&premul, src_w, src_h, xi + 2, yi + 1);
            let i5 = sample_clamped(&premul, src_w, src_h, xi + 1, yi + 2);

            // Detect bevels for all 4 corners using rotated 21-tap xBR stencils:
            // BR: (B,C,D,F,F4,G,H,H5,I,I4,I5)
            let br = CornerBevel::detect(e, b, c, d, f, f4, g, h, h5, i, i4, i5);
            // BL (mirror X): C<->A, D<->F, F4<->D0, G<->I, I4<->G0, I5<->G5
            let bl = CornerBevel::detect(e, b, a, f, d, d0, i, h, h5, g, g0, g5);
            // TR (mirror Y): B<->H, C<->I, G<->A, H5<->B1, I4<->C4, I5<->C1
            let tr = CornerBevel::detect(e, h, i, d, f, f4, a, b, b1, c, c4, c1);
            // TL (rotate 180): B<->H, C<->G, D<->F, F4<->D0, H5<->B1, I<->A, I4<->A0, I5<->A1
            let tl = CornerBevel::detect(e, h, g, f, d, d0, c, b, b1, a, a0, a1);

            let has_any_bevel = br.active || bl.active || tr.active || tl.active;
            let is_smooth_interior = !has_any_bevel && max_card_diff < CRISP_ANIME_SMOOTH_THRESHOLD;

            for sy in 0..scale {
                let v = (sy as f32 + 0.5) / scale_f;
                let row_start = ((y * scale + sy) * dst_w + x * scale) * 4;
                for sx in 0..scale {
                    let u = (sx as f32 + 0.5) / scale_f;
                    let pixel = if has_any_bevel {
                        // Evaluate the local quadrant bevel(s); pick highest coverage cleanly.
                        let c_br = br.coverage(u, v, scale_f);
                        let c_bl = bl.coverage(1.0 - u, v, scale_f);
                        let c_tr = tr.coverage(u, 1.0 - v, scale_f);
                        let c_tl = tl.coverage(1.0 - u, 1.0 - v, scale_f);

                        let (mut best_cov, mut best_col) = (c_br, br.color);
                        if c_bl > best_cov {
                            best_cov = c_bl;
                            best_col = bl.color;
                        }
                        if c_tr > best_cov {
                            best_cov = c_tr;
                            best_col = tr.color;
                        }
                        if c_tl > best_cov {
                            best_cov = c_tl;
                            best_col = tl.color;
                        }
                        if best_cov > 0.0 {
                            lerp_premul(e, best_col, best_cov)
                        } else {
                            e
                        }
                    } else if is_smooth_interior {
                        // Smooth premultiplied bilinear interpolation inside gentle UI gradients.
                        let fx = u - 0.5;
                        let fy = v - 0.5;
                        let (tx, px) = if fx < 0.0 { (-fx, d) } else { (fx, f) };
                        let (ty, py) = if fy < 0.0 { (-fy, b) } else { (fy, h) };
                        let pxy = match (fx < 0.0, fy < 0.0) {
                            (true, true) => a,
                            (false, true) => c,
                            (true, false) => g,
                            (false, false) => i,
                        };
                        let top = lerp_premul(e, px, tx);
                        let bot = lerp_premul(py, pxy, tx);
                        lerp_premul(top, bot, ty)
                    } else {
                        // Hard horizontal/vertical step edge: keep crisp unblurred edge pixel.
                        e
                    };
                    let base = row_start + sx * 4;
                    encode_premul_pixel(pixel, &mut out[base..base + 4]);
                }
            }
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
        let (out_cached, meta_cached) = upscaler
            .process_ui_texture("dialogue_window_repeat", &sample, &cfg)
            .expect("expected cached 2x upscaled texture");
        assert_eq!(out_cached.rgba, out.rgba);
        assert_eq!(meta_cached, meta);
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
        for px in out.rgba.as_chunks::<4>().0 {
            if px[3] == 0 {
                saw_transparent = true;
                assert_eq!(*px, [0, 0, 0, 0]);
            } else {
                assert!(
                    px[0] >= 250 && px[1] >= 250 && px[2] >= 250,
                    "dark fringe detected along transparent-to-white edge: {px:?}"
                );
                if px[3] == 255 {
                    saw_opaque_white = true;
                    assert_eq!(*px, [255, 255, 255, 255]);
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
        for px in solid_out.rgba.as_chunks::<4>().0 {
            assert_eq!(*px, [64, 128, 220, 255]);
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

        // 1023 * 4 = 4092 passes, while 1024+ source is rejected (and > 4096 output guard holds).
        let cfg_4x = UiUpscaleConfig {
            enabled: true,
            target_scale: 4,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        let just_under = DecodedGim {
            width: 1023,
            height: 8,
            rgba: vec![255u8; 1023 * 8 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let (out, _) = upscaler
            .process_ui_texture("wide_bar_ok", &just_under, &cfg_4x)
            .expect("1023x4=4092 <= 4096 should upscale");
        assert_eq!((out.width, out.height), (4092, 32));

        let too_wide = DecodedGim {
            width: 1025,
            height: 8,
            rgba: vec![255u8; 1025 * 8 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        assert!(upscaler
            .process_ui_texture("wide_bar_skip", &too_wide, &cfg_4x)
            .is_none());
    }

    #[test]
    fn upscale_method_labels_and_cycle() {
        let expected_cycle = [
            UiUpscaleMethod::None,
            UiUpscaleMethod::Auto,
            UiUpscaleMethod::LanczosSharpen,
            UiUpscaleMethod::CrispAnime,
            UiUpscaleMethod::ExternalHdPack,
        ];
        let mut cur = UiUpscaleMethod::None;
        for &exp in &expected_cycle {
            assert_eq!(cur, exp);
            assert!(!cur.label().is_empty());
            assert!(!cur.short_label().is_empty());
            cur = cur.cycle(1);
        }
        assert_eq!(cur, UiUpscaleMethod::None);
        assert_eq!(
            UiUpscaleMethod::None.cycle(-1),
            UiUpscaleMethod::ExternalHdPack
        );
    }

    #[test]
    fn crisp_anime_upscales_2x_3x_4x_clean_alpha_and_sharp_diagonals() {
        let upscaler = RecompUiUpscaler;

        // 1. Solid color preservation across 2x, 3x, 4x
        let mut solid_rgba = Vec::with_capacity(8 * 8 * 4);
        for _ in 0..(8 * 8) {
            solid_rgba.extend_from_slice(&[52, 144, 212, 255]);
        }
        let solid = DecodedGim {
            width: 8,
            height: 8,
            rgba: solid_rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        for scale in [2u8, 3, 4] {
            let cfg = UiUpscaleConfig {
                enabled: true,
                target_scale: scale,
                method: UiUpscaleMethod::CrispAnime,
                allow_loose_hd_packs: false,
            };
            let (out, meta) = upscaler
                .process_ui_texture("solid", &solid, &cfg)
                .expect("crisp anime solid upscale");
            assert_eq!(
                (out.width, out.height),
                (8 * scale as u32, 8 * scale as u32)
            );
            assert!((meta.effective_scale - scale as f32).abs() < f32::EPSILON);
            assert!(meta.is_upscaled);
            for px in out.rgba.as_chunks::<4>().0 {
                assert_eq!(*px, [52, 144, 212, 255]);
            }
        }

        // 2. Transparent-to-white diagonal: zero dark fringes and sharp diagonal bevels at 4x.
        let size = 16usize;
        let mut diag_rgba = vec![0u8; size * size * 4];
        for y in 0..size {
            for x in 0..size {
                if x + y >= size {
                    let i = (y * size + x) * 4;
                    diag_rgba[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
                }
            }
        }
        let diag = DecodedGim {
            width: size as u32,
            height: size as u32,
            rgba: diag_rgba,
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let cfg_4x = UiUpscaleConfig {
            enabled: true,
            target_scale: 4,
            method: UiUpscaleMethod::CrispAnime,
            allow_loose_hd_packs: false,
        };
        let (diag_out, _) = upscaler
            .process_ui_texture("diag", &diag, &cfg_4x)
            .expect("crisp anime 4x diagonal");
        assert_eq!((diag_out.width, diag_out.height), (64, 64));
        for px in diag_out.rgba.as_chunks::<4>().0 {
            if px[3] == 0 {
                assert_eq!(*px, [0, 0, 0, 0]);
            } else {
                assert!(
                    px[0] >= 250 && px[1] >= 250 && px[2] >= 250,
                    "dark fringe detected in CrispAnime: {px:?}"
                );
            }
        }
        // Source pixel (8, 7) is transparent (8+7=15), facing opaque white at (9,7), (8,8), (9,8).
        // Its far bottom-right 4x subpixel (35, 31) should be beveled to opaque white!
        let br_idx = (31 * 64 + 35) * 4;
        assert_eq!(
            diag_out.rgba[br_idx + 3],
            255,
            "expected diagonal corner bevel to fill outer subpixel cleanly"
        );
        // Meanwhile its top-left subpixel (32, 28) stays cleanly transparent.
        let tl_idx = (28 * 64 + 32) * 4;
        assert_eq!(diag_out.rgba[tl_idx + 3], 0);
    }

    fn write_test_png(path: &std::path::Path, width: u32, height: u32, rgba: [u8; 4]) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).unwrap();
        }
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            pixels.extend_from_slice(&rgba);
        }
        let png = crate::image_io::encode_png_rgba(width, height, &pixels).unwrap();
        std::fs::write(path, png).unwrap();
    }

    #[test]
    fn loose_hd_pack_priority_sanitization_and_composite_fallback() {
        let base = std::env::temp_dir().join(format!(
            "ogw_hd_pack_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let low_dir = base.join("low");
        let high_dir = base.join("high");

        // Write packs at different priority levels:
        // Global low ui_skin
        write_test_png(
            &low_dir.join("ui_skin/shared.png"),
            16,
            16,
            [10, 10, 10, 255],
        );
        // Global low ui_hd beats low ui_skin
        write_test_png(&low_dir.join("ui_hd/shared.png"), 20, 20, [20, 20, 20, 255]);
        // Compact disc ID in low dir beats global
        write_test_png(
            &low_dir.join("NPJH50568/ui_hd/compact_only.png"),
            24,
            24,
            [30, 60, 90, 255],
        );
        // Disc-specific ui_skin in high dir beats low dir
        write_test_png(
            &high_dir.join("NPJH-50568/ui_skin/shared.png"),
            32,
            32,
            [100, 150, 200, 255],
        );
        // Large replacement for a 1024px+ source should NOT be rejected by MAX_UPSCALE_SOURCE_DIM.
        write_test_png(
            &high_dir.join("NPJH-50568/ui_hd/hd_plate.png"),
            1280,
            16,
            [200, 100, 50, 255],
        );
        // Mixed-case filename & lookup stem match case-insensitively.
        write_test_png(
            &high_dir.join("NPJH-50568/ui_hd/MixedCase_Slot.PNG"),
            16,
            16,
            [40, 80, 160, 255],
        );

        let src = DecodedGim {
            width: 8,
            height: 8,
            rgba: vec![255u8; 8 * 8 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };
        let hd_src = DecodedGim {
            width: 1024,
            height: 16,
            rgba: vec![255u8; 1024 * 16 * 4],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        };

        let pack_upscaler =
            LooseHdPackUiUpscaler::new(vec![low_dir.clone(), high_dir.clone()], "NPJH-50568");
        let auto_cfg = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::Auto,
            allow_loose_hd_packs: true,
        };

        // Highest override dir disc-specific ui_skin beats low dir global ui_hd
        let (out, meta) = pack_upscaler
            .process_ui_texture("shared", &src, &auto_cfg)
            .expect("expected high override dir pack");
        assert_eq!((out.width, out.height), (32, 32));
        assert_eq!(&out.rgba[..4], &[100, 150, 200, 255]);
        assert!((meta.effective_scale - 4.0).abs() < f32::EPSILON);
        assert!(meta.is_upscaled);

        // Compact disc ID works
        let (compact_out, _) = pack_upscaler
            .process_ui_texture("compact_only", &src, &auto_cfg)
            .expect("expected compact disc id pack");
        assert_eq!((compact_out.width, compact_out.height), (24, 24));

        // 1024px+ source accepted for external HD packs
        let (plate_out, plate_meta) = pack_upscaler
            .process_ui_texture("hd_plate", &hd_src, &auto_cfg)
            .expect("expected 1024px+ source replacement");
        assert_eq!((plate_out.width, plate_out.height), (1280, 16));
        assert_eq!(plate_meta.source_width, 1024);

        // Case-insensitive index lookup matches differing stem and extension casing
        let (mixed_out, _) = pack_upscaler
            .process_ui_texture("mixedcase_slot", &src, &auto_cfg)
            .expect("expected case-insensitive pack match");
        assert_eq!((mixed_out.width, mixed_out.height), (16, 16));
        assert_eq!(&mixed_out.rgba[..4], &[40, 80, 160, 255]);

        // Path traversal slot IDs rejected
        for bad in ["", " ", "../shared", "a/b", "a\\b", ".."] {
            assert!(
                pack_upscaler
                    .process_ui_texture(bad, &src, &auto_cfg)
                    .is_none(),
                "expected rejection for slot_id={bad:?}"
            );
        }

        // allow_loose_hd_packs: false blocks pack loading for Auto & LanczosSharpen...
        let no_pack_auto = UiUpscaleConfig {
            allow_loose_hd_packs: false,
            ..auto_cfg.clone()
        };
        assert!(pack_upscaler
            .process_ui_texture("shared", &src, &no_pack_auto)
            .is_none());

        // ...while ExternalHdPack loads pack even when allow_loose_hd_packs is false!
        let ext_only = UiUpscaleConfig {
            enabled: true,
            target_scale: 1,
            method: UiUpscaleMethod::ExternalHdPack,
            allow_loose_hd_packs: false,
        };
        let (ext_out, _) = pack_upscaler
            .process_ui_texture("shared", &src, &ext_only)
            .expect("ExternalHdPack should load even with allow_loose_hd_packs=false");
        assert_eq!((ext_out.width, ext_out.height), (32, 32));

        // CompositeUiUpscaler: prefers pack when present, falls back to algorithmic when absent,
        // and does NOT fall back when method == ExternalHdPack.
        let comp = CompositeUiUpscaler::new(vec![low_dir, high_dir], "NPJH-50568");
        let (comp_hit, _) = comp
            .process_ui_texture("shared", &src, &auto_cfg)
            .expect("composite prefers pack");
        assert_eq!((comp_hit.width, comp_hit.height), (32, 32));

        let (comp_fallback, meta_fb) = comp
            .process_ui_texture("missing_slot", &src, &auto_cfg)
            .expect("composite falls back to LanczosSharpen");
        assert_eq!((comp_fallback.width, comp_fallback.height), (16, 16));
        assert!((meta_fb.effective_scale - 2.0).abs() < f32::EPSILON);

        let crisp_cfg = UiUpscaleConfig {
            enabled: true,
            target_scale: 3,
            method: UiUpscaleMethod::CrispAnime,
            allow_loose_hd_packs: false,
        };
        let (comp_crisp, meta_crisp) = comp
            .process_ui_texture("shared", &src, &crisp_cfg)
            .expect("composite uses CrispAnime when packs disabled");
        assert_eq!((comp_crisp.width, comp_crisp.height), (24, 24));
        assert!((meta_crisp.effective_scale - 3.0).abs() < f32::EPSILON);

        assert!(comp
            .process_ui_texture("missing_slot", &src, &ext_only)
            .is_none());

        let _ = std::fs::remove_dir_all(&base);
    }
}
