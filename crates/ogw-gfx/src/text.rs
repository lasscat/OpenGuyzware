use std::collections::HashMap;
use std::path::{Path, PathBuf};

use ab_glyph::{Font, FontVec, PxScale, ScaleFont};
use ogw_script::{DialogueLine, TextSegment};

use crate::compositor::QuadCommand;

const ATLAS_SIZE: u32 = 1024;
const ATLAS_PAD: u32 = 2;

/// Pure-Rust Japanese font loader backed by `ab_glyph` with automatic cross-platform system font
/// discovery (macOS Hiragino, Windows Meiryo/Yu Gothic/MS Gothic, Linux/Android Noto Sans CJK)
/// and a clean built-in procedural fallback when no system font is present.
pub struct JapaneseFont {
    font: Option<FontVec>,
    pub source_label: String,
}

impl JapaneseFont {
    /// Loads a user-specified `.ttf`/`.otf`/`.ttc` font when provided and readable,
    /// otherwise falls back cleanly to automatic Japanese system font discovery.
    pub fn load_preferred(custom_path: Option<&Path>) -> Self {
        if let Some(path) = custom_path {
            if path.is_file() {
                if let Ok(loaded) = Self::from_file(path) {
                    return loaded;
                }
            }
        }
        Self::discover_system()
    }

    /// Attempts automatic Japanese system font discovery across macOS, Windows, Linux, and Android,
    /// falling back cleanly to the procedural bitmap font if none is available.
    pub fn discover_system() -> Self {
        for candidate in system_japanese_font_candidates() {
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
    dirty: bool,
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
            dirty: true,
        }
    }

    pub fn font(&self) -> &JapaneseFont {
        &self.font
    }

    /// Replaces the active font at runtime (e.g. from `--font` or Settings), clearing the glyph
    /// shelf packer and marking the GPU atlas dirty for upload on the next frame.
    pub fn set_font(&mut self, font: JapaneseFont) {
        self.font = font;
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

    pub fn clear_dirty(&mut self) {
        self.dirty = false;
    }

    /// Resets the shelf packer when the atlas fills up (rare even with thousands of CJK glyphs).
    fn reset_atlas(&mut self) {
        self.rgba.fill(0);
        self.cursor_x = ATLAS_PAD;
        self.cursor_y = ATLAS_PAD;
        self.shelf_h = 0;
        self.cache.clear();
        self.dirty = true;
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
            self.reset_atlas();
        }

        let dst_x = self.cursor_x;
        let dst_y = self.cursor_y;
        self.cursor_x += r.width + ATLAS_PAD;
        self.shelf_h = self.shelf_h.max(r.height);

        for gy in 0..r.height {
            for gx in 0..r.width {
                let a = r.alpha[(gy * r.width + gx) as usize];
                let dst_idx = (((dst_y + gy) * self.width + (dst_x + gx)) * 4) as usize;
                self.rgba[dst_idx] = 255;
                self.rgba[dst_idx + 1] = 255;
                self.rgba[dst_idx + 2] = 255;
                self.rgba[dst_idx + 3] = a;
            }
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
        let total_px: f32 = text
            .chars()
            .map(|ch| self.font.advance_px(ch, px_size))
            .sum();
        total_px / scale
    }

    /// Emits crisp HiDPI quads (with subtle 1-pixel shadow) for a single-line plain text string
    /// anchored at virtual `(x, y)` (top-left of line box).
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
        let scale = viewport_scale.max(0.5);
        let px_size = virtual_size * scale;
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
                if shadow {
                    out.push(QuadCommand::glyph(
                        [gx + 0.6, gy + 0.6, gw, gh],
                        g.uv,
                        [0.0, 0.0, 0.0, color[3] * 0.72],
                    ));
                }
                out.push(QuadCommand::glyph([gx, gy, gw, gh], g.uv, color));
            }
            cursor_x += g.advance / scale;
        }
        cursor_x - x
    }

    /// Lays out and emits HiDPI quads for a rich `DialogueLine` supporting:
    /// - Explicit line breaks (`＿`/`_`/`\n`) + automatic wrapping at `max_width`
    /// - Clean **word-boundary wrapping for Latin/English text** alongside CJK character wrapping
    /// - Inline ruby / furigana (`《base：reading》`) centered cleanly above base glyphs
    /// - Emphasis tags (`≪...≫`) in highlight color & inline `<color=#RRGGBB>` tags
    /// - Non-reflowing typewriter reveal (`revealed_chars`)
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
        let scale = viewport_scale.max(0.5);
        let base_px = base_virtual_size * scale;
        let ruby_vsize = (base_virtual_size * 0.48).max(4.5);
        let ruby_px = ruby_vsize * scale;

        let base_ascent_v = self.font.ascent_px(base_px) / scale;
        let ruby_ascent_v = self.font.ascent_px(ruby_px) / scale;
        let has_any_ruby = line.has_ruby();
        let ruby_headroom = if has_any_ruby { ruby_vsize + 1.2 } else { 0.0 };
        let line_step = base_virtual_size * 1.22 + ruby_headroom;

        let mut cursor_x = x;
        let mut line_top = y;
        let mut active_color = base_color;
        let mut visible_index = 0usize;
        let limit = revealed_chars.unwrap_or(usize::MAX);

        let emphasis_color = [1.0, 0.88, 0.42, base_color[3]];
        let ruby_color = [0.92, 0.96, 1.0, base_color[3] * 0.95];

        for seg in &line.segments {
            match seg {
                TextSegment::LineBreak => {
                    cursor_x = x;
                    line_top += line_step;
                }
                TextSegment::Color { code } => {
                    if let Some(rgb) = parse_hex_rgb(code) {
                        active_color = [rgb[0], rgb[1], rgb[2], base_color[3]];
                    }
                }
                TextSegment::Text(text) => {
                    self.push_wrapped_run(
                        out,
                        text,
                        x,
                        &mut cursor_x,
                        &mut line_top,
                        max_width,
                        line_step,
                        ruby_headroom,
                        base_ascent_v,
                        base_px,
                        scale,
                        active_color,
                        0.75,
                        &mut visible_index,
                        limit,
                    );
                }
                TextSegment::Tag { content, .. } => {
                    self.push_wrapped_run(
                        out,
                        content,
                        x,
                        &mut cursor_x,
                        &mut line_top,
                        max_width,
                        line_step,
                        ruby_headroom,
                        base_ascent_v,
                        base_px,
                        scale,
                        emphasis_color,
                        0.78,
                        &mut visible_index,
                        limit,
                    );
                }
                TextSegment::Ruby { base, reading } => {
                    // Measure base and reading widths so ruby stays centered over its base word
                    // and never splits mid-ruby across lines.
                    let base_w: f32 = base
                        .chars()
                        .map(|c| self.font.advance_px(c, base_px) / scale)
                        .sum();
                    let read_w: f32 = reading
                        .chars()
                        .map(|c| self.font.advance_px(c, ruby_px) / scale)
                        .sum();
                    let slot_w = base_w.max(read_w);

                    if cursor_x > x && (cursor_x - x) + slot_w > max_width {
                        cursor_x = x;
                        line_top += line_step;
                    }

                    let base_start_x = cursor_x + (slot_w - base_w) * 0.5;
                    let read_start_x = cursor_x + (slot_w - read_w) * 0.5;
                    let any_base_revealed = visible_index < limit;

                    // Draw base characters
                    let mut bx = base_start_x;
                    for ch in base.chars() {
                        let g = self.get_or_rasterize(ch, base_px);
                        if visible_index < limit && g.width > 0.0 && g.height > 0.0 {
                            let baseline_y = line_top + ruby_headroom + base_ascent_v;
                            let gx = bx + g.offset_x / scale;
                            let gy = baseline_y + g.offset_y / scale;
                            let gw = g.width / scale;
                            let gh = g.height / scale;
                            out.push(QuadCommand::glyph(
                                [gx + 0.6, gy + 0.6, gw, gh],
                                g.uv,
                                [0.0, 0.0, 0.0, active_color[3] * 0.75],
                            ));
                            out.push(QuadCommand::glyph([gx, gy, gw, gh], g.uv, active_color));
                        }
                        bx += g.advance / scale;
                        visible_index += 1;
                    }

                    // Draw furigana reading centered directly above base glyphs
                    if any_base_revealed {
                        let mut rx = read_start_x;
                        let ruby_baseline_y = line_top + ruby_ascent_v;
                        for ch in reading.chars() {
                            let g = self.get_or_rasterize(ch, ruby_px);
                            if g.width > 0.0 && g.height > 0.0 {
                                let gx = rx + g.offset_x / scale;
                                let gy = ruby_baseline_y + g.offset_y / scale;
                                let gw = g.width / scale;
                                let gh = g.height / scale;
                                out.push(QuadCommand::glyph(
                                    [gx + 0.4, gy + 0.4, gw, gh],
                                    g.uv,
                                    [0.0, 0.0, 0.0, ruby_color[3] * 0.7],
                                ));
                                out.push(QuadCommand::glyph([gx, gy, gw, gh], g.uv, ruby_color));
                            }
                            rx += g.advance / scale;
                        }
                    }

                    cursor_x += slot_w;
                }
                TextSegment::Pause { .. } | TextSegment::VoiceSync { .. } => {}
            }
        }

        (line_top - y) + line_step
    }

    /// Emits a text run using hybrid **Latin/English word-boundary wrapping** + **CJK character
    /// wrapping**, preserving non-reflowing typewriter indices across all lines.
    #[allow(clippy::too_many_arguments)]
    fn push_wrapped_run(
        &mut self,
        out: &mut Vec<QuadCommand>,
        text: &str,
        x: f32,
        cursor_x: &mut f32,
        line_top: &mut f32,
        max_width: f32,
        line_step: f32,
        ruby_headroom: f32,
        base_ascent_v: f32,
        base_px: f32,
        scale: f32,
        color: [f32; 4],
        shadow_mul: f32,
        visible_index: &mut usize,
        limit: usize,
    ) {
        for atom in tokenize_wrap_atoms(text) {
            match atom {
                WrapAtom::Space(ch) => {
                    let g = self.get_or_rasterize(ch, base_px);
                    let adv_v = g.advance / scale;
                    // Skip leading ASCII spaces right after a wrap so wrapped English lines align cleanly.
                    if *cursor_x > x {
                        if (*cursor_x - x) + adv_v > max_width {
                            *cursor_x = x;
                            *line_top += line_step;
                        } else {
                            *cursor_x += adv_v;
                        }
                    }
                    *visible_index += 1;
                }
                WrapAtom::Word(word) => {
                    let word_w: f32 = word
                        .chars()
                        .map(|c| self.font.advance_px(c, base_px) / scale)
                        .sum();
                    // Move the entire Latin/English word to the next line if it doesn't fit here
                    // (avoiding mid-word breaks). If the single word itself exceeds `max_width`,
                    // character-level wrapping below prevents horizontal overflow.
                    if *cursor_x > x && (*cursor_x - x) + word_w > max_width && word_w <= max_width
                    {
                        *cursor_x = x;
                        *line_top += line_step;
                    }
                    for ch in word.chars() {
                        let g = self.get_or_rasterize(ch, base_px);
                        let adv_v = g.advance / scale;
                        if *cursor_x > x && (*cursor_x - x) + adv_v > max_width {
                            *cursor_x = x;
                            *line_top += line_step;
                        }
                        if *visible_index < limit && g.width > 0.0 && g.height > 0.0 {
                            let baseline_y = *line_top + ruby_headroom + base_ascent_v;
                            let gx = *cursor_x + g.offset_x / scale;
                            let gy = baseline_y + g.offset_y / scale;
                            let gw = g.width / scale;
                            let gh = g.height / scale;
                            out.push(QuadCommand::glyph(
                                [gx + 0.6, gy + 0.6, gw, gh],
                                g.uv,
                                [0.0, 0.0, 0.0, color[3] * shadow_mul],
                            ));
                            out.push(QuadCommand::glyph([gx, gy, gw, gh], g.uv, color));
                        }
                        *cursor_x += adv_v;
                        *visible_index += 1;
                    }
                }
                WrapAtom::CjkChar(ch) => {
                    let g = self.get_or_rasterize(ch, base_px);
                    let adv_v = g.advance / scale;
                    if *cursor_x > x && (*cursor_x - x) + adv_v > max_width {
                        *cursor_x = x;
                        *line_top += line_step;
                    }
                    if *visible_index < limit && g.width > 0.0 && g.height > 0.0 {
                        let baseline_y = *line_top + ruby_headroom + base_ascent_v;
                        let gx = *cursor_x + g.offset_x / scale;
                        let gy = baseline_y + g.offset_y / scale;
                        let gw = g.width / scale;
                        let gh = g.height / scale;
                        out.push(QuadCommand::glyph(
                            [gx + 0.6, gy + 0.6, gw, gh],
                            g.uv,
                            [0.0, 0.0, 0.0, color[3] * shadow_mul],
                        ));
                        out.push(QuadCommand::glyph([gx, gy, gw, gh], g.uv, color));
                    }
                    *cursor_x += adv_v;
                    *visible_index += 1;
                }
            }
        }
    }

    /// Computes wrapped plain-text lines using the same hybrid Latin word-boundary + CJK character
    /// rules as [`Self::push_dialogue_line`]. Useful for multi-line UI cards and layout verification.
    pub fn wrap_lines(
        &self,
        text: &str,
        max_width: f32,
        virtual_size: f32,
        viewport_scale: f32,
    ) -> Vec<String> {
        let scale = viewport_scale.max(0.5);
        let px_size = virtual_size * scale;
        let mut lines: Vec<String> = Vec::new();
        let mut current = String::new();
        let mut cur_w = 0.0f32;

        for raw_line in text.split('\n') {
            for atom in tokenize_wrap_atoms(raw_line) {
                match atom {
                    WrapAtom::Space(ch) => {
                        let adv = self.font.advance_px(ch, px_size) / scale;
                        if cur_w > 0.0 {
                            if cur_w + adv > max_width {
                                lines.push(std::mem::take(&mut current));
                                cur_w = 0.0;
                            } else {
                                current.push(ch);
                                cur_w += adv;
                            }
                        }
                    }
                    WrapAtom::Word(word) => {
                        let word_w: f32 = word
                            .chars()
                            .map(|c| self.font.advance_px(c, px_size) / scale)
                            .sum();
                        if cur_w > 0.0 && cur_w + word_w > max_width && word_w <= max_width {
                            lines.push(std::mem::take(&mut current).trim_end().to_string());
                            cur_w = 0.0;
                        }
                        for ch in word.chars() {
                            let adv = self.font.advance_px(ch, px_size) / scale;
                            if cur_w > 0.0 && cur_w + adv > max_width {
                                lines.push(std::mem::take(&mut current));
                                cur_w = 0.0;
                            }
                            current.push(ch);
                            cur_w += adv;
                        }
                    }
                    WrapAtom::CjkChar(ch) => {
                        let adv = self.font.advance_px(ch, px_size) / scale;
                        if cur_w > 0.0 && cur_w + adv > max_width {
                            lines.push(std::mem::take(&mut current));
                            cur_w = 0.0;
                        }
                        current.push(ch);
                        cur_w += adv;
                    }
                }
            }
            lines.push(std::mem::take(&mut current).trim_end().to_string());
            cur_w = 0.0;
        }
        lines
    }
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

fn system_japanese_font_candidates() -> Vec<PathBuf> {
    let mut paths = Vec::new();
    #[cfg(target_os = "macos")]
    {
        for p in [
            "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
            "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            "/System/Library/Fonts/ヒラギノ角ゴシック W5.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
            "/Library/Fonts/Arial Unicode.ttf",
        ] {
            paths.push(PathBuf::from(p));
        }
    }
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| "C:\\Windows".into());
        for name in [
            "meiryo.ttc",
            "YuGothM.ttc",
            "YuGothR.ttc",
            "msgothic.ttc",
            "NotoSansCJKjp-Regular.otf",
        ] {
            paths.push(PathBuf::from(&windir).join("Fonts").join(name));
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        for p in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
            "/usr/share/fonts/truetype/ipagothic/ipag.ttf",
            "/usr/share/fonts/opentype/ipafont-gothic/ipag.ttf",
            "/system/fonts/NotoSansCJK-Regular.ttc",
            "/system/fonts/DroidSansFallback.ttf",
        ] {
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
}
