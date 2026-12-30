use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use ogw_script::{DialogueLine, TextSegment};
use serde::{Deserialize, Serialize};

use crate::compositor::QuadCommand;

const ATLAS_SIZE: u32 = 2048;
const ATLAS_PAD: u32 = 2;

/// Preferred Japanese typeface family for crisp PC-recomp dialogue and UI typography.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontStylePreference {
    /// Rounded Japanese gothic matching PSP/PS3 anime VNs (FOT-Seurat / NewRodin style).
    #[default]
    VnRounded,
    /// Clean contemporary neo-grotesque gothic.
    SharpGothic,
    /// High-contrast Mincho serif for dramatic or literary presentation.
    Mincho,
}

impl FontStylePreference {
    pub const ALL: [Self; 3] = [Self::VnRounded, Self::SharpGothic, Self::Mincho];

    pub fn label(self) -> &'static str {
        match self {
            Self::VnRounded => "VN Rounded (PSP/PS3)",
            Self::SharpGothic => "Sharp Gothic",
            Self::Mincho => "Mincho Serif",
        }
    }

    pub fn cycle(self, delta: isize) -> Self {
        let len = Self::ALL.len() as isize;
        let idx = Self::ALL.iter().position(|&s| s == self).unwrap_or(0) as isize;
        let next = (idx + delta).rem_euclid(len) as usize;
        Self::ALL[next]
    }
}

/// Clean-room hook allowing optional game-bundled bitmap font providers to supply glyph
/// metrics and alpha bitmaps without coupling `ogw-gfx` to any specific title.
pub trait BitmapGlyphProvider: Send + Sync {
    fn advance_px(&self, ch: char, px_size: f32) -> Option<f32>;
    fn ascent_px(&self, px_size: f32) -> Option<f32>;
    fn rasterize_px(&self, ch: char, px_size: f32) -> Option<RasterizedGlyph>;
}

/// Configurable layout options for rich dialogue text rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextRenderOptions {
    pub show_ruby: bool,
    pub ruby_scale: f32,
    pub line_height_mult: f32,
    pub font_scale: f32,
    /// Optional RGBA outline/drop-shadow tint (alpha multiplied by foreground glyph alpha).
    /// Pass `None` for crisp shadowless ink on light surfaces.
    pub shadow_color: Option<[f32; 4]>,
}

impl Default for TextRenderOptions {
    fn default() -> Self {
        Self {
            show_ruby: true,
            ruby_scale: 0.48,
            line_height_mult: 1.22,
            font_scale: 1.0,
            shadow_color: Some([0.0, 0.0, 0.0, 0.72]),
        }
    }
}

/// Pure-Rust Japanese font loader backed by `ab_glyph` with automatic cross-platform system font
/// discovery (macOS Hiragino, Windows Meiryo/Yu Gothic/MS Gothic, Linux/Android Noto Sans CJK)
/// and a clean built-in procedural fallback when no system font is present.
pub struct JapaneseFont {
    font: Option<FontVec>,
    pub source_label: String,
}

impl JapaneseFont {
    /// Loads a user-specified `.ttf`/`.otf`/`.ttc` font when provided and readable,
    /// otherwise falls back cleanly to automatic Japanese system font discovery using
    /// [`FontStylePreference::VnRounded`].
    pub fn load_preferred(custom_path: Option<&Path>) -> Self {
        Self::load_preferred_with_style(custom_path, FontStylePreference::VnRounded)
    }

    /// Loads a user-specified `.ttf`/`.otf`/`.ttc` font when provided and readable,
    /// otherwise falls back cleanly to automatic Japanese system font discovery for `style`.
    pub fn load_preferred_with_style(
        custom_path: Option<&Path>,
        style: FontStylePreference,
    ) -> Self {
        if let Some(path) = custom_path {
            if path.is_file() {
                if let Ok(loaded) = Self::from_file(path) {
                    return loaded;
                }
            }
        }
        Self::discover_system_for_style(style)
    }

    /// Attempts automatic Japanese system font discovery across macOS, Windows, Linux, and Android
    /// preferring rounded VN gothic (`FontStylePreference::VnRounded`), falling back cleanly to the
    /// procedural bitmap font if none is available.
    pub fn discover_system() -> Self {
        Self::discover_system_for_style(FontStylePreference::VnRounded)
    }

    /// Attempts automatic Japanese system font discovery tuned for `style` across macOS, Windows,
    /// Linux, and Android, falling back cleanly to the procedural bitmap font if none is available.
    pub fn discover_system_for_style(style: FontStylePreference) -> Self {
        for candidate in system_japanese_font_candidates_for_style(style) {
            if candidate.is_file() {
                if let Ok(loaded) = Self::from_file(&candidate) {
                    return loaded;
                }
            }
        }
        Self::fallback()
    }

    /// Loads a TrueType/OpenType/TTC font file from disk.
    pub fn from_file(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        Self::from_bytes(bytes, path.display().to_string())
    }

    /// Loads a TrueType/OpenType/TTC font from in-memory bytes.
    pub fn from_bytes(bytes: Vec<u8>, label: String) -> Result<Self, String> {
        // Try index 0 first (works for .ttf, .otf, and primary face of .ttc collections).
        let font = FontVec::try_from_vec_and_index(bytes, 0)
            .map_err(|e| format!("failed to parse font {label}: {e}"))?;
        Ok(Self {
            font: Some(font),
            source_label: label,
        })
    }

    /// Procedural fallback font (zero external files required; safe for headless CI environments).
    pub fn fallback() -> Self {
        Self {
            font: None,
            source_label: "procedural-fallback".to_string(),
        }
    }

    pub fn has_system_font(&self) -> bool {
        self.font.is_some()
    }

    /// Measures horizontal advance of `ch` at physical pixel height `px_size`.
    pub fn advance_px(&self, ch: char, px_size: f32) -> f32 {
        if let Some(ref f) = self.font {
            let scaled = f.as_scaled(PxScale::from(px_size));
            let gid = scaled.glyph_id(ch);
            if gid.0 != 0 || ch.is_whitespace() {
                return scaled.h_advance(gid);
            }
        }
        if ch.is_ascii() {
            px_size * 0.56
        } else {
            px_size * 0.96
        }
    }

    /// Returns font ascent in physical pixels at `px_size`.
    pub fn ascent_px(&self, px_size: f32) -> f32 {
        if let Some(ref f) = self.font {
            f.as_scaled(PxScale::from(px_size)).ascent()
        } else {
            px_size * 0.82
        }
    }

    /// Rasterizes `ch` at physical pixel height `px_size` into `(width, height, bearing_x, bearing_y, alpha_bytes)`.
    pub fn rasterize_px(&self, ch: char, px_size: f32) -> RasterizedGlyph {
        if ch.is_whitespace() {
            return RasterizedGlyph {
                width: 0,
                height: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                advance: self.advance_px(ch, px_size),
                alpha: Vec::new(),
            };
        }

        if let Some(ref f) = self.font {
            let scaled = f.as_scaled(PxScale::from(px_size));
            let gid = scaled.glyph_id(ch);
            let advance = scaled.h_advance(gid);
            let glyph =
                gid.with_scale_and_position(PxScale::from(px_size), ab_glyph::point(0.0, 0.0));
            if let Some(outlined) = f.outline_glyph(glyph) {
                let bounds = outlined.px_bounds();
                let w = bounds.width().ceil().max(0.0) as u32;
                let h = bounds.height().ceil().max(0.0) as u32;
                if w > 0 && h > 0 {
                    let mut alpha = vec![0u8; (w * h) as usize];
                    outlined.draw(|x, y, cov| {
                        let idx = (y * w + x) as usize;
                        if idx < alpha.len() {
                            alpha[idx] = (cov.clamp(0.0, 1.0) * 255.0).round() as u8;
                        }
                    });
                    return RasterizedGlyph {
                        width: w,
                        height: h,
                        offset_x: bounds.min.x,
                        offset_y: bounds.min.y,
                        advance,
                        alpha,
                    };
                }
            }
            return RasterizedGlyph {
                width: 0,
                height: 0,
                offset_x: 0.0,
                offset_y: 0.0,
                advance,
                alpha: Vec::new(),
            };
        }

        // Clean procedural fallback glyph (small crisp outline box for CJK / minimal block for ASCII)
        let w = (self.advance_px(ch, px_size) * 0.8)
            .round()
            .clamp(3.0, 64.0) as u32;
        let h = (px_size * 0.78).round().clamp(4.0, 64.0) as u32;
        let mut alpha = vec![0u8; (w * h) as usize];
        let hash = (ch as u32).wrapping_mul(2654435761);
        for y in 0..h {
            for x in 0..w {
                let border = x == 0 || y == 0 || x + 1 == w || y + 1 == h;
                let inner = (x > 1 && x + 2 < w && y > 1 && y + 2 < h)
                    && (((hash >> ((x + y * 3) % 24)) & 1) == 1);
                if border || inner {
                    alpha[(y * w + x) as usize] = if border { 220 } else { 180 };
                }
            }
        }
        RasterizedGlyph {
            width: w,
            height: h,
            offset_x: 0.0,
            offset_y: -(h as f32),
            advance: self.advance_px(ch, px_size),
            alpha,
        }
    }
}

pub struct RasterizedGlyph {
    pub width: u32,
    pub height: u32,
    pub offset_x: f32,
    pub offset_y: f32,
    pub advance: f32,
    pub alpha: Vec<u8>,
}

#[derive(Debug, Clone, Copy, Hash, PartialEq, Eq)]
struct GlyphCacheKey {
    ch: char,
    px_tenths: u32,
}

#[derive(Debug, Clone, Copy)]
struct CachedGlyph {
    uv: [f32; 4],
    width: f32,
    height: f32,
    offset_x: f32,
    offset_y: f32,
    advance: f32,
}

/// Dynamic HiDPI RGBA8888 glyph atlas rasterizing Japanese & ASCII glyphs on demand at native pixel scale.
pub struct GlyphAtlas {
    font: JapaneseFont,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
    cursor_x: u32,
    cursor_y: u32,
    shelf_h: u32,
    cache: HashMap<GlyphCacheKey, CachedGlyph>,
    advance_cache: Mutex<HashMap<(char, u32), f32>>,
    dirty: bool,
    dirty_y_range: Option<(u32, u32)>,
    pending_reset: bool,
}

impl GlyphAtlas {
    pub fn new(font: JapaneseFont) -> Self {
        Self {
            font,
            width: ATLAS_SIZE,
            height: ATLAS_SIZE,
            rgba: vec![0u8; (ATLAS_SIZE * ATLAS_SIZE * 4) as usize],
            cursor_x: ATLAS_PAD,
            cursor_y: ATLAS_PAD,
            shelf_h: 0,
            cache: HashMap::new(),
            advance_cache: Mutex::new(HashMap::new()),
            dirty: true,
            dirty_y_range: Some((0, ATLAS_SIZE)),
            pending_reset: false,
        }
    }

    pub fn font(&self) -> &JapaneseFont {
        &self.font
    }

    /// Replaces the active font at runtime (e.g. from `--font` or Settings), clearing the glyph
    /// shelf packer and marking the GPU atlas dirty for upload on the next frame.
    pub fn set_font(&mut self, font: JapaneseFont) {
        self.font = font;
        self.advance_cache
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        self.reset_atlas();
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn rgba_bytes(&self) -> &[u8] {
        &self.rgba
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Returns the dirty vertical row range `(y_min, y_max)` (inclusive start, exclusive end)
    /// modified since the last upload, or `None` when the atlas is clean.
    pub fn dirty_y_range(&self) -> Option<(u32, u32)> {
        self.dirty_y_range
    }

    /// Marks the atlas as uploaded. If a mid-frame overflow was deferred to avoid invalidating
    /// live quad UVs, resets the shelf packer now so the next frame repacks cleanly.
    pub fn clear_dirty(&mut self) {
        self.dirty = false;
        self.dirty_y_range = None;
        if self.pending_reset {
            self.reset_atlas();
        }
    }

    /// Alias for [`Self::clear_dirty`] clearing the dirty flag and dirty row range.
    pub fn mark_clean(&mut self) {
        self.clear_dirty();
    }

    /// Explicitly begins a new frame, applying any deferred atlas reset before new quads are built.
    pub fn begin_frame(&mut self) {
        if self.pending_reset {
            self.reset_atlas();
        }
    }

    /// Resets the shelf packer when the atlas fills up (rare at 2048×2048 even on HiDPI displays).
    fn reset_atlas(&mut self) {
        self.rgba.fill(0);
        self.cursor_x = ATLAS_PAD;
        self.cursor_y = ATLAS_PAD;
        self.shelf_h = 0;
        self.cache.clear();
        self.dirty = true;
        self.dirty_y_range = Some((0, self.height));
        self.pending_reset = false;
    }

    fn get_or_rasterize(&mut self, ch: char, px_size: f32) -> CachedGlyph {
        let clamped_px = px_size.clamp(6.0, 128.0);
        let key = GlyphCacheKey {
            ch,
            px_tenths: (clamped_px * 2.0).round() as u32,
        };
        if let Some(&cached) = self.cache.get(&key) {
            return cached;
        }

        let r = self.font.rasterize_px(ch, clamped_px);
        if r.width == 0 || r.height == 0 {
            let entry = CachedGlyph {
                uv: [0.0; 4],
                width: 0.0,
                height: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                advance: r.advance,
            };
            self.cache.insert(key, entry);
            return entry;
        }

        if self.cursor_x + r.width + ATLAS_PAD > self.width {
            self.cursor_x = ATLAS_PAD;
            self.cursor_y += self.shelf_h + ATLAS_PAD;
            self.shelf_h = 0;
        }
        if self.cursor_y + r.height + ATLAS_PAD > self.height {
            // Defer clearing until after the current frame finishes uploading so already-emitted
            // quad UVs remain valid for this frame instead of garbling live screen text.
            self.pending_reset = true;
            return CachedGlyph {
                uv: [0.0; 4],
                width: 0.0,
                height: 0.0,
                offset_x: 0.0,
                offset_y: 0.0,
                advance: r.advance,
            };
        }

        let dst_x = self.cursor_x;
        let dst_y = self.cursor_y;
        self.cursor_x += r.width + ATLAS_PAD;
        self.shelf_h = self.shelf_h.max(r.height);

        let row_stride = self.width as usize * 4;
        for gy in 0..r.height as usize {
            let src_off = gy * r.width as usize;
            let dst_off = (dst_y as usize + gy) * row_stride + dst_x as usize * 4;
            for gx in 0..r.width as usize {
                let a = r.alpha[src_off + gx];
                let p = dst_off + gx * 4;
                self.rgba[p] = 255;
                self.rgba[p + 1] = 255;
                self.rgba[p + 2] = 255;
                self.rgba[p + 3] = a;
            }
        }
        let y0 = dst_y.min(self.height);
        let y1 = dst_y.saturating_add(r.height).min(self.height);
        if y1 > y0 {
            self.dirty_y_range = Some(match self.dirty_y_range {
                Some((min_y, max_y)) => (min_y.min(y0), max_y.max(y1)),
                None => (y0, y1),
            });
        }
        self.dirty = true;

        let inv_w = 1.0 / self.width as f32;
        let inv_h = 1.0 / self.height as f32;
        let entry = CachedGlyph {
            uv: [
                dst_x as f32 * inv_w,
                dst_y as f32 * inv_h,
                (dst_x + r.width) as f32 * inv_w,
                (dst_y + r.height) as f32 * inv_h,
            ],
            width: r.width as f32,
            height: r.height as f32,
            offset_x: r.offset_x,
            offset_y: r.offset_y,
            advance: r.advance,
        };
        self.cache.insert(key, entry);
        entry
    }

    /// Measures the width of a plain string in virtual `480×272` pixels at virtual height `virtual_size`.
    pub fn measure_plain_width(&self, text: &str, virtual_size: f32, viewport_scale: f32) -> f32 {
        let scale = viewport_scale.max(0.5);
        let px_size = virtual_size * scale;
        let mut cache = self.advance_cache.lock().unwrap_or_else(|e| e.into_inner());
        let total_px: f32 = text
            .chars()
            .map(|ch| cached_advance_with(&self.font, &mut cache, ch, px_size))
            .sum();
        total_px / scale
    }

    /// Truncates `text` to fit cleanly within `max_width` virtual `480×272` pixels,
    /// appending `…` when characters are omitted.
    pub fn truncate_plain_text(
        &self,
        text: &str,
        max_width: f32,
        virtual_size: f32,
        viewport_scale: f32,
    ) -> String {
        if max_width <= 0.0 || text.is_empty() {
            return String::new();
        }
        let scale = viewport_scale.max(0.5);
        let px_size = virtual_size * scale;
        let mut cache = self.advance_cache.lock().unwrap_or_else(|e| e.into_inner());
        let ellipsis_w = cached_advance_with(&self.font, &mut cache, '…', px_size) / scale;
        let mut remaining = max_width;
        let mut end = 0usize;
        for (i, ch) in text.char_indices() {
            if ch.is_control() {
                if end == 0 && text.starts_with(ch) {
                    return String::new();
                }
                return format!("{}…", &text[..end]);
            }
            let adv = cached_advance_with(&self.font, &mut cache, ch, px_size) / scale;
            remaining -= adv;
            if remaining < 0.0 {
                return if max_width >= ellipsis_w {
                    format!("{}…", &text[..end])
                } else {
                    String::new()
                };
            }
            if remaining >= ellipsis_w {
                end = i + ch.len_utf8();
            }
        }
        text.to_string()
    }

    /// Emits crisp HiDPI quads (with an 8-direction outline halo & directional drop shadow when
    /// `shadow` is true) for a single-line plain text string anchored at virtual `(x, y)`
    /// (top-left of line box).
    #[allow(clippy::too_many_arguments)]
    pub fn push_plain_text(
        &mut self,
        out: &mut Vec<QuadCommand>,
        text: &str,
        x: f32,
        y: f32,
        virtual_size: f32,
        viewport_scale: f32,
        color: [f32; 4],
        shadow: bool,
    ) -> f32 {
        let shadow_color = if shadow {
            Some([0.0, 0.0, 0.0, 0.72])
        } else {
            None
        };
        self.push_plain_text_styled(
            out,
            text,
            x,
            y,
            virtual_size,
            viewport_scale,
            color,
            shadow_color,
        )
    }

    /// Emits crisp HiDPI quads for a single-line plain text string with an optional customizable
    /// outline/drop-shadow color (multiplied by `color[3]`, skipped when `None`).
    #[allow(clippy::too_many_arguments)]
    pub fn push_plain_text_styled(
        &mut self,
        out: &mut Vec<QuadCommand>,
        text: &str,
        x: f32,
        y: f32,
        font_size: f32,
        viewport_scale: f32,
        color: [f32; 4],
        shadow_color: Option<[f32; 4]>,
    ) -> f32 {
        let scale = viewport_scale.max(0.5);
        let px_size = font_size * scale;
        let ascent_v = self.font.ascent_px(px_size) / scale;
        let baseline_y = y + ascent_v;
        let mut cursor_x = x;

        for ch in text.chars() {
            let g = self.get_or_rasterize(ch, px_size);
            if g.width > 0.0 && g.height > 0.0 {
                let gx = cursor_x + g.offset_x / scale;
                let gy = baseline_y + g.offset_y / scale;
                let gw = g.width / scale;
                let gh = g.height / scale;
                push_outlined_glyph(
                    out,
                    gx,
                    gy,
                    gw,
                    gh,
                    g.uv,
                    color,
                    font_size,
                    shadow_color,
                    1.0,
                );
            }
            cursor_x += g.advance / scale;
        }
        cursor_x - x
    }

    /// Lays out and emits HiDPI quads for a rich `DialogueLine` using default [`TextRenderOptions`].
    ///
    /// Returns the total rendered height in virtual `480×272` coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn push_dialogue_line(
        &mut self,
        out: &mut Vec<QuadCommand>,
        line: &DialogueLine,
        x: f32,
        y: f32,
        max_width: f32,
        base_virtual_size: f32,
        viewport_scale: f32,
        base_color: [f32; 4],
        revealed_chars: Option<usize>,
    ) -> f32 {
        self.push_dialogue_line_with_options(
            out,
            line,
            x,
            y,
            max_width,
            base_virtual_size,
            viewport_scale,
            base_color,
            revealed_chars,
            TextRenderOptions::default(),
        )
    }

    /// Lays out and emits HiDPI quads for a rich `DialogueLine` supporting:
    /// - Explicit line breaks (`＿`/`_`/`\n`) + automatic wrapping at `max_width`
    /// - Clean **word-boundary wrapping for Latin/English text** alongside CJK character wrapping
    /// - Japanese **kinsoku shori** rules (`、。！？）」』）》】ー…・` never start a line;
    ///   `（「『《【` never end a line)
    /// - Inline ruby / furigana (`《base：reading》`) with **per-line ruby headroom**
    /// - Emphasis tags (`≪...≫`) in highlight color & inline `<color=#RRGGBB>` tags
    /// - Non-reflowing typewriter reveal (`revealed_chars`) with crisp whole-word ruby reveal
    ///
    /// Returns the total rendered height in virtual `480×272` coordinates.
    #[allow(clippy::too_many_arguments)]
    pub fn push_dialogue_line_with_options(
        &mut self,
        out: &mut Vec<QuadCommand>,
        line: &DialogueLine,
        x: f32,
        y: f32,
        max_width: f32,
        base_virtual_size: f32,
        viewport_scale: f32,
        base_color: [f32; 4],
        revealed_chars: Option<usize>,
        options: TextRenderOptions,
    ) -> f32 {
        let scale = viewport_scale.max(0.5);
        let eff_size = (base_virtual_size * options.font_scale.clamp(0.5, 2.0)).max(4.0);
        let base_px = eff_size * scale;
        let ruby_vsize = (eff_size * options.ruby_scale.clamp(0.32, 0.72)).max(4.2);
        let ruby_px = ruby_vsize * scale;
        let line_mult = options.line_height_mult.clamp(1.0, 2.0);
        let max_w = max_width.max(eff_size);

        let base_ascent_v = self.font.ascent_px(base_px) / scale;
        let ruby_ascent_v = self.font.ascent_px(ruby_px) / scale;
        let limit = revealed_chars.unwrap_or(usize::MAX);

        let base_luma = 0.2126 * base_color[0] + 0.7152 * base_color[1] + 0.0722 * base_color[2];
        let is_dark_text = base_luma < 0.45;
        let emphasis_color = if is_dark_text {
            [0.72, 0.24, 0.06, base_color[3]]
        } else {
            [1.0, 0.88, 0.42, base_color[3]]
        };
        let ruby_color = if is_dark_text {
            [
                (base_color[0] * 1.15).clamp(0.0, 0.42),
                (base_color[1] * 1.15).clamp(0.0, 0.42),
                (base_color[2] * 1.15).clamp(0.0, 0.48),
                base_color[3] * 0.96,
            ]
        } else {
            [0.92, 0.96, 1.0, base_color[3] * 0.96]
        };

        // 1. Flatten segments into measurable layout units with stable typewriter indices.
        let mut units: Vec<LayoutUnit<'_>> = Vec::new();
        let mut active_color = base_color;
        let mut next_idx = 0usize;
        let adv_cache = self
            .advance_cache
            .get_mut()
            .unwrap_or_else(|e| e.into_inner());

        for seg in &line.segments {
            match seg {
                TextSegment::LineBreak => units.push(LayoutUnit::LineBreak),
                TextSegment::Color { code } => {
                    if let Some(rgb) = parse_hex_rgb(code) {
                        active_color = [rgb[0], rgb[1], rgb[2], base_color[3]];
                    }
                }
                TextSegment::Text(text) => {
                    push_units_for_run_cached(
                        &self.font,
                        adv_cache,
                        &mut units,
                        text,
                        base_px,
                        scale,
                        active_color,
                        1.0,
                        &mut next_idx,
                    );
                }
                TextSegment::Tag { content, .. } => {
                    push_units_for_run_cached(
                        &self.font,
                        adv_cache,
                        &mut units,
                        content,
                        base_px,
                        scale,
                        emphasis_color,
                        1.05,
                        &mut next_idx,
                    );
                }
                TextSegment::Ruby { base, reading } => {
                    let base_w: f32 = base
                        .chars()
                        .map(|c| cached_advance_with(&self.font, adv_cache, c, base_px) / scale)
                        .sum();
                    let read_w: f32 = if options.show_ruby {
                        reading
                            .chars()
                            .map(|c| cached_advance_with(&self.font, adv_cache, c, ruby_px) / scale)
                            .sum()
                    } else {
                        0.0
                    };
                    let slot_w = base_w.max(read_w);
                    let start_idx = next_idx;
                    next_idx += base.chars().count();
                    units.push(LayoutUnit::Ruby {
                        base,
                        reading,
                        base_w,
                        read_w,
                        slot_w,
                        color: active_color,
                        start_idx,
                    });
                }
                TextSegment::Pause { .. } | TextSegment::VoiceSync { .. } => {}
            }
        }

        // 2. Wrap into lines respecting explicit breaks, Latin word boundaries, and kinsoku shori.
        let wrapped_lines = wrap_layout_units(&units, max_w);

        // 3. Emit quads line-by-line with per-line ruby headroom.
        let mut line_top = y;
        for line_units in &wrapped_lines {
            let line_has_ruby = options.show_ruby
                && line_units
                    .iter()
                    .any(|u| matches!(u, LayoutUnit::Ruby { reading, .. } if !reading.is_empty()));
            let ruby_headroom = if line_has_ruby { ruby_vsize + 1.2 } else { 0.0 };
            let line_step = eff_size * line_mult + ruby_headroom;
            let baseline_y = line_top + ruby_headroom + base_ascent_v;
            let mut cursor_x = x;

            for unit in line_units {
                match *unit {
                    LayoutUnit::LineBreak => {}
                    LayoutUnit::Space { width, .. } => {
                        cursor_x += width;
                    }
                    LayoutUnit::CjkChar {
                        ch,
                        width,
                        color,
                        shadow_mul,
                        idx,
                    } => {
                        let g = self.get_or_rasterize(ch, base_px);
                        if idx < limit && g.width > 0.0 && g.height > 0.0 {
                            let gx = cursor_x + g.offset_x / scale;
                            let gy = baseline_y + g.offset_y / scale;
                            push_outlined_glyph(
                                out,
                                gx,
                                gy,
                                g.width / scale,
                                g.height / scale,
                                g.uv,
                                color,
                                eff_size,
                                options.shadow_color,
                                shadow_mul,
                            );
                        }
                        cursor_x += width;
                    }
                    LayoutUnit::Word {
                        text,
                        color,
                        shadow_mul,
                        start_idx,
                        ..
                    } => {
                        for (idx, ch) in (start_idx..).zip(text.chars()) {
                            let g = self.get_or_rasterize(ch, base_px);
                            if idx < limit && g.width > 0.0 && g.height > 0.0 {
                                let gx = cursor_x + g.offset_x / scale;
                                let gy = baseline_y + g.offset_y / scale;
                                push_outlined_glyph(
                                    out,
                                    gx,
                                    gy,
                                    g.width / scale,
                                    g.height / scale,
                                    g.uv,
                                    color,
                                    eff_size,
                                    options.shadow_color,
                                    shadow_mul,
                                );
                            }
                            cursor_x += g.advance / scale;
                        }
                    }
                    LayoutUnit::Ruby {
                        base,
                        reading,
                        base_w,
                        read_w,
                        slot_w,
                        color,
                        start_idx,
                    } => {
                        let base_start_x = cursor_x + (slot_w - base_w) * 0.5;
                        let read_start_x = cursor_x + (slot_w - read_w) * 0.5;
                        let base_len = base.chars().count();
                        let revealed_base = limit.saturating_sub(start_idx).min(base_len);

                        let mut bx = base_start_x;
                        for (idx, ch) in (start_idx..).zip(base.chars()) {
                            let g = self.get_or_rasterize(ch, base_px);
                            if idx < limit && g.width > 0.0 && g.height > 0.0 {
                                let gx = bx + g.offset_x / scale;
                                let gy = baseline_y + g.offset_y / scale;
                                push_outlined_glyph(
                                    out,
                                    gx,
                                    gy,
                                    g.width / scale,
                                    g.height / scale,
                                    g.uv,
                                    color,
                                    eff_size,
                                    options.shadow_color,
                                    1.0,
                                );
                            }
                            bx += g.advance / scale;
                        }

                        // Reveal furigana cleanly once its base word is completely shown so
                        // readings never pop in awkwardly or extend beyond partially revealed kanji.
                        if options.show_ruby
                            && !reading.is_empty()
                            && base_len > 0
                            && revealed_base >= base_len
                        {
                            let mut rx = read_start_x;
                            let ruby_baseline_y = line_top + ruby_ascent_v;
                            for ch in reading.chars() {
                                let g = self.get_or_rasterize(ch, ruby_px);
                                if g.width > 0.0 && g.height > 0.0 {
                                    let gx = rx + g.offset_x / scale;
                                    let gy = ruby_baseline_y + g.offset_y / scale;
                                    push_outlined_glyph(
                                        out,
                                        gx,
                                        gy,
                                        g.width / scale,
                                        g.height / scale,
                                        g.uv,
                                        ruby_color,
                                        ruby_vsize,
                                        options.shadow_color,
                                        1.02,
                                    );
                                }
                                rx += g.advance / scale;
                            }
                        }

                        cursor_x += slot_w;
                    }
                }
            }

            line_top += line_step;
        }

        if wrapped_lines.is_empty() {
            eff_size * line_mult
        } else {
            line_top - y
        }
    }

    /// Computes wrapped plain-text lines using hybrid Latin word-boundary wrapping, CJK character
    /// wrapping, and Japanese kinsoku shori rules. Useful for multi-line UI cards and layout checks.
    pub fn wrap_lines(
        &self,
        text: &str,
        max_width: f32,
        virtual_size: f32,
        viewport_scale: f32,
    ) -> Vec<String> {
        let scale = viewport_scale.max(0.5);
        let px_size = virtual_size * scale;
        let max_w = max_width.max(virtual_size);
        let mut out_lines = Vec::new();
        let mut adv_cache = self.advance_cache.lock().unwrap_or_else(|e| e.into_inner());

        for raw_line in text.split('\n') {
            let mut units = Vec::new();
            let mut idx = 0usize;
            push_units_for_run_cached(
                &self.font,
                &mut adv_cache,
                &mut units,
                raw_line,
                px_size,
                scale,
                [1.0; 4],
                0.75,
                &mut idx,
            );
            let wrapped = wrap_layout_units(&units, max_w);
            for line in wrapped {
                let mut s = String::new();
                for u in line {
                    match u {
                        LayoutUnit::Space { .. } => s.push(' '),
                        LayoutUnit::Word { text, .. } => s.push_str(text),
                        LayoutUnit::CjkChar { ch, .. } => s.push(ch),
                        LayoutUnit::Ruby { base, .. } => s.push_str(base),
                        LayoutUnit::LineBreak => {}
                    }
                }
                out_lines.push(s.trim_end().to_string());
            }
        }
        if out_lines.is_empty() {
            out_lines.push(String::new());
        }
        out_lines
    }
}

#[inline]
fn cached_advance_with(
    font: &JapaneseFont,
    cache: &mut HashMap<(char, u32), f32>,
    ch: char,
    px_size: f32,
) -> f32 {
    let key = (ch, (px_size.max(1.0) * 2.0).round() as u32);
    if let Some(&adv) = cache.get(&key) {
        return adv;
    }
    let adv = font.advance_px(ch, px_size);
    cache.insert(key, adv);
    adv
}

#[allow(clippy::too_many_arguments)]
fn push_units_for_run_cached<'a>(
    font: &JapaneseFont,
    adv_cache: &mut HashMap<(char, u32), f32>,
    out: &mut Vec<LayoutUnit<'a>>,
    text: &'a str,
    base_px: f32,
    scale: f32,
    color: [f32; 4],
    shadow_mul: f32,
    next_idx: &mut usize,
) {
    for atom in tokenize_wrap_atoms(text) {
        match atom {
            WrapAtom::Space(ch) => {
                let width = cached_advance_with(font, adv_cache, ch, base_px) / scale;
                out.push(LayoutUnit::Space { width });
                *next_idx += 1;
            }
            WrapAtom::Word(word) => {
                let width: f32 = word
                    .chars()
                    .map(|c| cached_advance_with(font, adv_cache, c, base_px) / scale)
                    .sum();
                let start_idx = *next_idx;
                *next_idx += word.chars().count();
                out.push(LayoutUnit::Word {
                    text: word,
                    width,
                    color,
                    shadow_mul,
                    start_idx,
                });
            }
            WrapAtom::CjkChar(ch) => {
                let width = cached_advance_with(font, adv_cache, ch, base_px) / scale;
                let idx = *next_idx;
                *next_idx += 1;
                out.push(LayoutUnit::CjkChar {
                    ch,
                    width,
                    color,
                    shadow_mul,
                    idx,
                });
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum LayoutUnit<'a> {
    LineBreak,
    Space {
        width: f32,
    },
    Word {
        text: &'a str,
        width: f32,
        color: [f32; 4],
        shadow_mul: f32,
        start_idx: usize,
    },
    CjkChar {
        ch: char,
        width: f32,
        color: [f32; 4],
        shadow_mul: f32,
        idx: usize,
    },
    Ruby {
        base: &'a str,
        reading: &'a str,
        base_w: f32,
        read_w: f32,
        slot_w: f32,
        color: [f32; 4],
        start_idx: usize,
    },
}

impl<'a> LayoutUnit<'a> {
    fn width(&self) -> f32 {
        match *self {
            Self::LineBreak => 0.0,
            Self::Space { width } => width,
            Self::Word { width, .. } => width,
            Self::CjkChar { width, .. } => width,
            Self::Ruby { slot_w, .. } => slot_w,
        }
    }

    fn is_no_start(&self) -> bool {
        matches!(self, Self::CjkChar { ch, .. } if is_kinsoku_no_start(*ch))
    }

    fn is_no_end(&self) -> bool {
        matches!(self, Self::CjkChar { ch, .. } if is_kinsoku_no_end(*ch))
    }
}

/// Japanese line-start prohibited punctuation (gyōtō kinsoku).
fn is_kinsoku_no_start(ch: char) -> bool {
    matches!(
        ch,
        '、' | '。'
            | '！'
            | '？'
            | '）'
            | '」'
            | '』'
            | '》'
            | '】'
            | 'ー'
            | '…'
            | '・'
            | '，'
            | '．'
            | '］'
            | '｝'
            | '〉'
    )
}

/// Japanese line-end prohibited opening brackets (gyōmatsu kinsoku).
fn is_kinsoku_no_end(ch: char) -> bool {
    matches!(ch, '（' | '「' | '『' | '《' | '【' | '［' | '｛' | '〈')
}

/// Groups units into break-atomic clusters honoring Japanese kinsoku shori and wraps them
/// into lines within `max_width` (falling back to intra-cluster breaks only if a single cluster
/// exceeds `max_width`).
fn wrap_layout_units<'a>(units: &[LayoutUnit<'a>], max_width: f32) -> Vec<Vec<LayoutUnit<'a>>> {
    let mut lines: Vec<Vec<LayoutUnit<'a>>> = Vec::new();
    let mut current_line: Vec<LayoutUnit<'a>> = Vec::new();
    let mut cur_w = 0.0f32;

    let flush_line = |lines: &mut Vec<Vec<LayoutUnit<'a>>>,
                      current_line: &mut Vec<LayoutUnit<'a>>,
                      cur_w: &mut f32| {
        while matches!(current_line.last(), Some(LayoutUnit::Space { .. })) {
            current_line.pop();
        }
        lines.push(std::mem::take(current_line));
        *cur_w = 0.0;
    };

    // Split by explicit LineBreak first so kinsoku never merges across forced newlines.
    for para in units.split(|u| matches!(u, LayoutUnit::LineBreak)) {
        // Build kinsoku-atomic index ranges into `para` without per-character Vec allocations:
        // - no-end opening brackets attach to the following unit
        // - no-start closing punctuation attaches to the preceding cluster
        let mut clusters: Vec<(usize, usize)> = Vec::new();
        let mut i = 0usize;
        while i < para.len() {
            let start = i;
            let mut end = i + 1;
            // Consume any run of opening brackets so they stay attached to the following unit.
            while para[end - 1].is_no_end() && i + 1 < para.len() {
                if matches!(para[i + 1], LayoutUnit::Space { .. }) {
                    break;
                }
                i += 1;
                end = i + 1;
            }
            // Attach any immediately following line-start-prohibited punctuation.
            while i + 1 < para.len() && para[i + 1].is_no_start() {
                i += 1;
                end = i + 1;
            }
            // If this cluster itself starts with no-start punctuation and we have a preceding
            // non-space cluster, merge it onto the preceding cluster.
            if para[start].is_no_start()
                && clusters.last().is_some_and(|&(_, prev_end)| {
                    !matches!(para[prev_end - 1], LayoutUnit::Space { .. })
                })
            {
                if let Some(prev) = clusters.last_mut() {
                    prev.1 = end;
                }
            } else {
                clusters.push((start, end));
            }
            i += 1;
        }

        for (c_start, c_end) in clusters {
            let cluster = &para[c_start..c_end];
            let is_space_cluster =
                cluster.len() == 1 && matches!(cluster[0], LayoutUnit::Space { .. });
            if is_space_cluster {
                let sw = cluster[0].width();
                if !current_line.is_empty() {
                    if cur_w + sw > max_width {
                        flush_line(&mut lines, &mut current_line, &mut cur_w);
                    } else {
                        current_line.push(cluster[0]);
                        cur_w += sw;
                    }
                }
                continue;
            }

            let cluster_w: f32 = cluster.iter().map(LayoutUnit::width).sum();
            if cluster_w <= max_width {
                if !current_line.is_empty() && cur_w + cluster_w > max_width {
                    flush_line(&mut lines, &mut current_line, &mut cur_w);
                }
                current_line.extend_from_slice(cluster);
                cur_w += cluster_w;
            } else {
                // Single cluster (e.g. very long URL/word or punctuation run) exceeds max_width:
                // wrap cleanly within it so text never overflows horizontally.
                for &unit in cluster {
                    match unit {
                        LayoutUnit::Word {
                            text,
                            color,
                            shadow_mul,
                            start_idx,
                            width,
                        } => {
                            let avg_w = width / (text.chars().count().max(1) as f32);
                            let mut char_idx = start_idx;
                            let mut byte_start = 0usize;
                            let mut run_w = 0.0f32;
                            for (bi, ch) in text.char_indices() {
                                let cw = avg_w;
                                if !current_line.is_empty() && cur_w + run_w + cw > max_width {
                                    if bi > byte_start {
                                        current_line.push(LayoutUnit::Word {
                                            text: &text[byte_start..bi],
                                            width: run_w,
                                            color,
                                            shadow_mul,
                                            start_idx: char_idx,
                                        });
                                        char_idx += text[byte_start..bi].chars().count();
                                        byte_start = bi;
                                        run_w = 0.0;
                                    }
                                    flush_line(&mut lines, &mut current_line, &mut cur_w);
                                }
                                run_w += cw;
                                let _ = ch;
                            }
                            if byte_start < text.len() {
                                current_line.push(LayoutUnit::Word {
                                    text: &text[byte_start..],
                                    width: run_w,
                                    color,
                                    shadow_mul,
                                    start_idx: char_idx,
                                });
                                cur_w += run_w;
                            }
                        }
                        other => {
                            let uw = other.width();
                            if !current_line.is_empty() && cur_w + uw > max_width {
                                flush_line(&mut lines, &mut current_line, &mut cur_w);
                            }
                            current_line.push(other);
                            cur_w += uw;
                        }
                    }
                }
            }
        }
        flush_line(&mut lines, &mut current_line, &mut cur_w);
    }

    lines
}

/// Emits a glyph with an optional crisp 8-direction outline halo (4 cardinal + 4 diagonal)
/// plus a directional bottom-right drop shadow tuned for HiDPI PC recomp typography.
/// Shadow alpha is multiplied by `color[3]`; passing `None` skips all shadow quads.
#[allow(clippy::too_many_arguments)]
fn push_outlined_glyph(
    out: &mut Vec<QuadCommand>,
    gx: f32,
    gy: f32,
    gw: f32,
    gh: f32,
    uv: [f32; 4],
    color: [f32; 4],
    virtual_size: f32,
    shadow_color: Option<[f32; 4]>,
    shadow_mul: f32,
) {
    if let Some(sc) = shadow_color {
        let base_a = (sc[3] * color[3] * shadow_mul).clamp(0.0, 1.0);
        if base_a > 0.001 {
            let r = (0.34 * (virtual_size / 10.0)).clamp(0.22, 0.48);
            let diag = r * std::f32::consts::FRAC_1_SQRT_2;
            let cardinal_a = base_a * 0.52;
            let diag_a = base_a * 0.36;
            let drop_a = base_a * 0.88;
            // 4 cardinal outline halo quads
            for (dx, dy) in [(-r, 0.0), (r, 0.0), (0.0, -r), (0.0, r)] {
                out.push(QuadCommand::glyph(
                    [gx + dx, gy + dy, gw, gh],
                    uv,
                    [sc[0], sc[1], sc[2], cardinal_a],
                ));
            }
            // 4 diagonal soft outline halo quads
            for (dx, dy) in [(-diag, -diag), (diag, -diag), (-diag, diag), (diag, diag)] {
                out.push(QuadCommand::glyph(
                    [gx + dx, gy + dy, gw, gh],
                    uv,
                    [sc[0], sc[1], sc[2], diag_a],
                ));
            }
            // Crisp directional bottom-right drop shadow
            out.push(QuadCommand::glyph(
                [gx + r * 1.25, gy + r * 1.40, gw, gh],
                uv,
                [sc[0], sc[1], sc[2], drop_a],
            ));
        }
    }
    out.push(QuadCommand::glyph([gx, gy, gw, gh], uv, color));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WrapAtom<'a> {
    Space(char),
    Word(&'a str),
    CjkChar(char),
}

fn is_western_word_char(ch: char) -> bool {
    !ch.is_whitespace() && !is_cjk_char(ch)
}

fn is_cjk_char(ch: char) -> bool {
    let cp = ch as u32;
    matches!(
        cp,
        0x3000..=0x30FF // CJK symbols/punctuation, Hiragana, Katakana
            | 0x3400..=0x4DBF // CJK Extension A
            | 0x4E00..=0x9FFF // CJK Unified Ideographs
            | 0xF900..=0xFAFF // CJK Compatibility Ideographs
            | 0xFF01..=0xFF65 // Fullwidth ASCII & punctuation
    )
}

fn tokenize_wrap_atoms(text: &str) -> Vec<WrapAtom<'_>> {
    let mut out = Vec::new();
    let mut word_start: Option<usize> = None;

    for (idx, ch) in text.char_indices() {
        if ch.is_ascii_whitespace() {
            if let Some(ws) = word_start.take() {
                out.push(WrapAtom::Word(&text[ws..idx]));
            }
            out.push(WrapAtom::Space(ch));
        } else if is_western_word_char(ch) {
            if word_start.is_none() {
                word_start = Some(idx);
            }
        } else {
            if let Some(ws) = word_start.take() {
                out.push(WrapAtom::Word(&text[ws..idx]));
            }
            out.push(WrapAtom::CjkChar(ch));
        }
    }
    if let Some(ws) = word_start {
        out.push(WrapAtom::Word(&text[ws..]));
    }
    out
}

fn parse_hex_rgb(code: &str) -> Option<[f32; 3]> {
    let hex = code.trim().trim_start_matches('#');
    if hex.len() != 6 {
        return None;
    }
    let r = u8::from_str_radix(&hex[0..2], 16).ok()? as f32 / 255.0;
    let g = u8::from_str_radix(&hex[2..4], 16).ok()? as f32 / 255.0;
    let b = u8::from_str_radix(&hex[4..6], 16).ok()? as f32 / 255.0;
    Some([r, g, b])
}

fn system_japanese_font_candidates_for_style(style: FontStylePreference) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(target_os = "macos")]
    {
        let candidates: &[&str] = match style {
            FontStylePreference::VnRounded => &[
                "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W5.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/Library/Fonts/Arial Unicode.ttf",
            ],
            FontStylePreference::SharpGothic => &[
                "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W5.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
                "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/Library/Fonts/Arial Unicode.ttf",
            ],
            FontStylePreference::Mincho => &[
                "/System/Library/Fonts/ヒラギノ明朝 ProN.ttc",
                "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
                "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
                "/System/Library/Fonts/Hiragino Sans GB.ttc",
                "/Library/Fonts/Arial Unicode.ttf",
            ],
        };
        for p in candidates {
            paths.push(PathBuf::from(p));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        let names: &[&str] = match style {
            FontStylePreference::VnRounded => &[
                "BIZ-UDGothicR.ttc",
                "meiryo.ttc",
                "YuGothM.ttc",
                "YuGothR.ttc",
                "msgothic.ttc",
                "NotoSansCJKjp-Regular.otf",
            ],
            FontStylePreference::SharpGothic => &[
                "YuGothM.ttc",
                "meiryo.ttc",
                "YuGothR.ttc",
                "msgothic.ttc",
                "NotoSansCJKjp-Regular.otf",
            ],
            FontStylePreference::Mincho => &[
                "YuMincho.ttc",
                "yumin.ttf",
                "msmincho.ttc",
                "meiryo.ttc",
                "YuGothM.ttc",
            ],
        };
        for name in names {
            paths.push(PathBuf::from(&windir).join("Fonts").join(name));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let candidates: &[&str] = match style {
            FontStylePreference::VnRounded => &[
                "/usr/share/fonts/truetype/kosugi-maru/KosugiMaru-Regular.ttf",
                "/usr/share/fonts/truetype/mplus/mplus-1p-rounded-regular.ttf",
                "/usr/share/fonts/truetype/mplus/mplus-1c-regular.ttf",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
                "/usr/share/fonts/truetype/ipagothic/ipag.ttf",
                "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf",
                "/system/fonts/NotoSansCJK-Regular.ttc",
                "/system/fonts/DroidSansFallback.ttf",
            ],
            FontStylePreference::SharpGothic => &[
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
                "/usr/share/fonts/truetype/ipagothic/ipag.ttf",
                "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf",
                "/system/fonts/NotoSansCJK-Regular.ttc",
                "/system/fonts/DroidSansFallback.ttf",
            ],
            FontStylePreference::Mincho => &[
                "/usr/share/fonts/opentype/noto/NotoSerifCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSerifCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSerifJP-Regular.ttf",
                "/usr/share/fonts/truetype/ipamincho/ipam.ttf",
                "/usr/share/fonts/opentype/ipafont-mincho/ipam.ttf",
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
                "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
                "/system/fonts/NotoSansCJK-Regular.ttc",
                "/system/fonts/DroidSansFallback.ttf",
            ],
        };
        for p in candidates {
            paths.push(PathBuf::from(p));
        }
    }
    paths
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lays_out_japanese_ruby_emphasis_and_typewriter_without_reflow() {
        let font = JapaneseFont::discover_system();
        let mut atlas = GlyphAtlas::new(font);
        let line = DialogueLine::parse("きりりん「ようこそ《稀人：まれびと》よ＿≪OFF≫」");

        let mut full_quads = Vec::new();
        let full_h = atlas.push_dialogue_line(
            &mut full_quads,
            &line,
            24.0,
            190.0,
            430.0,
            12.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
            None,
        );
        assert!(full_h > 20.0);
        assert!(!full_quads.is_empty());

        // Typewriter partial reveal produces fewer quads than full reveal, and same height (no jump!)
        let mut partial_quads = Vec::new();
        let partial_h = atlas.push_dialogue_line(
            &mut partial_quads,
            &line,
            24.0,
            190.0,
            430.0,
            12.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
            Some(3),
        );
        assert!((partial_h - full_h).abs() < 1e-4);
        assert!(partial_quads.len() < full_quads.len());
    }

    #[test]
    fn fallback_font_rasterizes_without_system_files() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut quads = Vec::new();
        let w = atlas.push_plain_text(
            &mut quads,
            "Hello 桐乃",
            10.0,
            10.0,
            12.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
            true,
        );
        assert!(w > 20.0);
        assert!(!quads.is_empty());
        assert!(atlas.is_dirty());
    }

    #[test]
    fn wraps_english_at_word_boundaries_and_cjk_at_char_boundaries() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        // With fallback font: ASCII char width = 0.56 * 10 = 5.6 virtual px.
        // Max width 90.0 holds ~16 ASCII chars per line.
        let sentence = "Kirino wants a serious consultation today.";
        let lines = atlas.wrap_lines(sentence, 90.0, 10.0, 2.0);
        assert!(lines.len() >= 3, "expected wrapped lines, got {lines:?}");
        // Verify zero words were broken mid-word!
        let rejoined = lines.join(" ");
        assert_eq!(rejoined, sentence);
        for line in &lines {
            assert!(!line.starts_with(' '), "leading space after wrap: {line:?}");
            assert!(!line.ends_with(' '), "trailing space before wrap: {line:?}");
        }

        // Also confirm push_dialogue_line produces zero reflow when typewriter advances
        let dlg = DialogueLine::parse(sentence);
        let mut full_quads = Vec::new();
        let full_h = atlas.push_dialogue_line(
            &mut full_quads,
            &dlg,
            12.0,
            190.0,
            90.0,
            10.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
            None,
        );
        let mut part_quads = Vec::new();
        let part_h = atlas.push_dialogue_line(
            &mut part_quads,
            &dlg,
            12.0,
            190.0,
            90.0,
            10.0,
            2.0,
            [1.0, 1.0, 1.0, 1.0],
            Some(10),
        );
        assert!((full_h - part_h).abs() < 1e-4);
        // First quad coordinates match identically across partial vs full reveal
        assert_eq!(full_quads[0].rect, part_quads[0].rect);

        // CJK text still wraps cleanly per character without spaces
        let jp = "俺の妹がこんなに可愛いわけがないポータブル";
        let jp_lines = atlas.wrap_lines(jp, 90.0, 10.0, 2.0);
        assert!(jp_lines.len() >= 2);
        assert_eq!(jp_lines.concat(), jp);
    }

    #[test]
    fn enforces_japanese_kinsoku_shori_line_wrapping() {
        let atlas = GlyphAtlas::new(JapaneseFont::fallback());
        assert_eq!(atlas.dimensions(), (2048, 2048));
        // Fallback CJK char width = 0.96 * 10 = 9.6 virtual px -> 5 chars fit in 50.0.
        let s1 = "あいうえお。かきくけ";
        let lines1 = atlas.wrap_lines(s1, 50.0, 10.0, 2.0);
        assert_eq!(lines1.concat(), s1);
        for line in &lines1[1..] {
            assert!(
                !line.starts_with('。'),
                "line started with prohibited punctuation: {lines1:?}"
            );
        }

        let s2 = "あいうえ「かきくけこ";
        let lines2 = atlas.wrap_lines(s2, 50.0, 10.0, 2.0);
        assert_eq!(lines2.concat(), s2);
        for line in &lines2[..lines2.len() - 1] {
            assert!(
                !line.ends_with('「'),
                "line ended with prohibited opening bracket: {lines2:?}"
            );
        }

        // Combined brackets + punctuation
        let s3 = "あいうえ「おか」！？きく";
        let lines3 = atlas.wrap_lines(s3, 55.0, 10.0, 2.0);
        assert_eq!(lines3.concat(), s3);
        for (idx, line) in lines3.iter().enumerate() {
            if idx > 0 {
                let first = line.chars().next().unwrap();
                assert!(!is_kinsoku_no_start(first), "bad start in {lines3:?}");
            }
            if idx + 1 < lines3.len() {
                let last = line.chars().last().unwrap();
                assert!(!is_kinsoku_no_end(last), "bad end in {lines3:?}");
            }
        }
    }

    #[test]
    fn computes_per_line_ruby_headroom_and_respects_text_options() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let two_plain = DialogueLine::parse("あいうえお＿かきくけこ");
        let one_ruby_one_plain = DialogueLine::parse("《漢字：かんじ》＿かきくけこ");

        let mut q_plain = Vec::new();
        let h_plain = atlas.push_dialogue_line_with_options(
            &mut q_plain,
            &two_plain,
            10.0,
            10.0,
            300.0,
            10.0,
            2.0,
            [1.0; 4],
            None,
            TextRenderOptions::default(),
        );

        let mut q_ruby = Vec::new();
        let h_ruby = atlas.push_dialogue_line_with_options(
            &mut q_ruby,
            &one_ruby_one_plain,
            10.0,
            10.0,
            300.0,
            10.0,
            2.0,
            [1.0; 4],
            None,
            TextRenderOptions::default(),
        );

        // Only ONE line has ruby, so extra height is exactly 1x ruby headroom (4.8 + 1.2 = 6.0),
        // NOT 2x ruby headroom (12.0)!
        let extra = h_ruby - h_plain;
        assert!(
            (extra - 6.0).abs() < 0.05,
            "expected single-line ruby headroom 6.0, got {extra} (plain={h_plain}, ruby={h_ruby})"
        );

        // Disabling ruby removes the headroom completely!
        let mut q_noruby = Vec::new();
        let h_noruby = atlas.push_dialogue_line_with_options(
            &mut q_noruby,
            &one_ruby_one_plain,
            10.0,
            10.0,
            300.0,
            10.0,
            2.0,
            [1.0; 4],
            None,
            TextRenderOptions {
                show_ruby: false,
                ..TextRenderOptions::default()
            },
        );
        assert!((h_noruby - h_plain).abs() < 0.05);

        // Partial reveal of a 2-kanji ruby base hides furigana until the base word finishes
        let mut q_mid = Vec::new();
        atlas.push_dialogue_line_with_options(
            &mut q_mid,
            &one_ruby_one_plain,
            10.0,
            10.0,
            300.0,
            10.0,
            2.0,
            [1.0; 4],
            Some(1),
            TextRenderOptions::default(),
        );
        // Only 1 base glyph (10 quads: 8-dir halo + drop shadow + fg), zero ruby glyphs yet
        assert_eq!(q_mid.len(), 10);
    }

    #[test]
    fn truncates_plain_text_by_measured_width() {
        let atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let short = atlas.truncate_plain_text("Hello", 80.0, 10.0, 2.0);
        assert_eq!(short, "Hello");
        let long = atlas.truncate_plain_text("LongTitleNameHere", 40.0, 10.0, 2.0);
        assert!(long.ends_with('…'), "expected ellipsis, got {long:?}");
        assert!(atlas.measure_plain_width(&long, 10.0, 2.0) <= 40.01);
        assert_eq!(atlas.truncate_plain_text("Hello", 0.0, 10.0, 2.0), "");
    }

    #[test]
    fn honors_custom_and_disabled_shadow_color() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let mut no_shadow = Vec::new();
        atlas.push_plain_text_styled(
            &mut no_shadow,
            "AB",
            10.0,
            10.0,
            12.0,
            2.0,
            [0.15, 0.18, 0.22, 0.8],
            None,
        );
        assert_eq!(no_shadow.len(), 2);

        let mut white_halo = Vec::new();
        atlas.push_plain_text_styled(
            &mut white_halo,
            "A",
            10.0,
            10.0,
            12.0,
            2.0,
            [0.15, 0.18, 0.22, 0.5],
            Some([1.0, 1.0, 1.0, 0.40]),
        );
        assert_eq!(white_halo.len(), 10);
        assert!((white_halo[0].color[0] - 1.0).abs() < 1e-6);
        // 4 cardinal halos (0..4), 4 diagonal halos (4..8), directional drop shadow (8), fg (9)
        assert!((white_halo[0].color[3] - (0.40 * 0.5 * 0.52)).abs() < 1e-5);
        assert!((white_halo[4].color[3] - (0.40 * 0.5 * 0.36)).abs() < 1e-5);
        assert!((white_halo[8].color[3] - (0.40 * 0.5 * 0.88)).abs() < 1e-5);
        assert_eq!(white_halo[9].color, [0.15, 0.18, 0.22, 0.5]);

        let mut dlg_no_shadow = Vec::new();
        let line = DialogueLine::parse("AB");
        atlas.push_dialogue_line_with_options(
            &mut dlg_no_shadow,
            &line,
            10.0,
            10.0,
            200.0,
            12.0,
            2.0,
            [0.15, 0.18, 0.22, 1.0],
            None,
            TextRenderOptions {
                shadow_color: None,
                ..TextRenderOptions::default()
            },
        );
        assert_eq!(dlg_no_shadow.len(), 2);
    }

    #[test]
    fn font_style_preference_labels_cycles_and_discovers() {
        assert_eq!(
            FontStylePreference::default(),
            FontStylePreference::VnRounded
        );
        assert_eq!(
            FontStylePreference::VnRounded.label(),
            "VN Rounded (PSP/PS3)"
        );
        assert_eq!(FontStylePreference::SharpGothic.label(), "Sharp Gothic");
        assert_eq!(FontStylePreference::Mincho.label(), "Mincho Serif");
        assert_eq!(
            FontStylePreference::VnRounded.cycle(1),
            FontStylePreference::SharpGothic
        );
        assert_eq!(
            FontStylePreference::SharpGothic.cycle(1),
            FontStylePreference::Mincho
        );
        assert_eq!(
            FontStylePreference::Mincho.cycle(1),
            FontStylePreference::VnRounded
        );
        assert_eq!(
            FontStylePreference::VnRounded.cycle(-1),
            FontStylePreference::Mincho
        );

        for style in FontStylePreference::ALL {
            let candidates = system_japanese_font_candidates_for_style(style);
            assert!(!candidates.is_empty());
            let _ = JapaneseFont::load_preferred_with_style(None, style);
        }
        #[cfg(target_os = "macos")]
        {
            let rounded = system_japanese_font_candidates_for_style(FontStylePreference::VnRounded);
            assert!(rounded[0].to_string_lossy().contains("ヒラギノ丸ゴ"));
            let sharp = system_japanese_font_candidates_for_style(FontStylePreference::SharpGothic);
            assert!(sharp[0].to_string_lossy().contains("ヒラギノ角ゴシック"));
            let mincho = system_japanese_font_candidates_for_style(FontStylePreference::Mincho);
            assert!(mincho[0].to_string_lossy().contains("ヒラギノ明朝"));
        }
    }

    #[test]
    fn dirty_y_range_tracks_single_multiple_reset_and_mark_clean() {
        let mut atlas = GlyphAtlas::new(JapaneseFont::fallback());
        assert_eq!(atlas.dirty_y_range(), Some((0, ATLAS_SIZE)));
        atlas.mark_clean();
        assert!(!atlas.is_dirty());
        assert_eq!(atlas.dirty_y_range(), None);

        let g1 = atlas.get_or_rasterize('A', 20.0);
        assert!(g1.height > 0.0);
        let r1 = atlas
            .dirty_y_range()
            .expect("dirty range after first glyph");
        assert!(r1.0 < r1.1 && r1.1 <= ATLAS_SIZE);
        assert_eq!(r1.0, ATLAS_PAD);
        assert_eq!(r1.1, ATLAS_PAD + g1.height as u32);

        // Rasterize a taller glyph so dirty_y_range expands downward without resetting r1.0.
        let g2 = atlas.get_or_rasterize('B', 48.0);
        let r2 = atlas
            .dirty_y_range()
            .expect("dirty range after second glyph");
        assert_eq!(r2.0, r1.0);
        assert!(r2.1 >= r1.1 && r2.1 <= ATLAS_SIZE);
        assert!(r2.1 >= ATLAS_PAD + g2.height as u32);

        // Resetting the atlas marks the entire vertical span dirty.
        atlas.reset_atlas();
        assert!(atlas.is_dirty());
        assert_eq!(atlas.dirty_y_range(), Some((0, ATLAS_SIZE)));

        // mark_clean clears both dirty flag and dirty_y_range.
        atlas.mark_clean();
        assert!(!atlas.is_dirty());
        assert_eq!(atlas.dirty_y_range(), None);
    }

    #[test]
    fn advance_cache_matches_font_advance_and_resets_on_set_font() {
        let atlas = GlyphAtlas::new(JapaneseFont::fallback());
        let w1 = atlas.measure_plain_width("Hello 桐乃", 12.0, 2.0);
        let w2 = atlas.measure_plain_width("Hello 桐乃", 12.0, 2.0);
        assert!((w1 - w2).abs() < 1e-6);
        assert!(w1 > 0.0);
        {
            let cache = atlas.advance_cache.lock().unwrap();
            assert!(!cache.is_empty());
        }

        let mut atlas = atlas;
        atlas.set_font(JapaneseFont::fallback());
        assert!(atlas.advance_cache.lock().unwrap().is_empty());
    }
}
