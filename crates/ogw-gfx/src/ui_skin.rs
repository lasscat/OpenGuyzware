use crate::compositor::{QuadCommand, TextureRef};
use crate::gim::DecodedGim;
use crate::vn_ui::push_panel_box;

/// In-game UI rendering mode selector shared across `ogw-gfx`, `ogw-engine`, and frontends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum UiThemeMode {
    /// Renders native game UI textures and calibrated per-game palette tokens (default).
    #[default]
    Legacy,
    /// Renders OpenGuyzware's procedural HiDPI dark-slate UI.
    Modern,
}

/// Source-pixel border insets defining the non-stretched corners and edges of a 9-slice sprite.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NineSliceInsets {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

/// Sprite sheet frame packing layout for animated or multi-state UI slices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SpriteFrameLayout {
    #[default]
    Single,
    VerticalStrip {
        frames: u16,
    },
    HorizontalStrip {
        frames: u16,
    },
}

/// Cached texture reference and sub-rectangle metadata describing a skinned UI sprite slice.
#[derive(Debug, Clone, PartialEq)]
pub struct UiSpriteSlice {
    pub tex_key: String,
    /// Normalized UV rectangle `[u0, v0, u1, v1]`.
    pub uv: [f32; 4],
    /// Source slice dimensions `[width_px, height_px]` used for aspect and 9-slice math.
    pub source_size: [f32; 2],
    pub tint: [f32; 4],
    pub nine_slice: Option<NineSliceInsets>,
    pub frames: SpriteFrameLayout,
}

impl UiSpriteSlice {
    pub fn with_nine_slice(mut self, insets: NineSliceInsets) -> Self {
        self.nine_slice = Some(insets);
        self
    }

    pub fn with_frames(mut self, frames: SpriteFrameLayout) -> Self {
        self.frames = frames;
        self
    }

    pub fn with_tint(mut self, tint: [f32; 4]) -> Self {
        self.tint = tint;
        self
    }

    /// Returns the normalized UV sub-rect `[u0, v0, u1, v1]` for `frame_index`.
    /// Indices wrap modulo the frame count for animated strip sheets.
    pub fn frame_uv(&self, frame_index: usize) -> [f32; 4] {
        let [u0, v0, u1, v1] = self.uv;
        match self.frames {
            SpriteFrameLayout::Single => self.uv,
            SpriteFrameLayout::VerticalStrip { frames } => {
                if frames <= 1 {
                    return self.uv;
                }
                let count = frames as usize;
                let idx = frame_index % count;
                let step = (v1 - v0) / count as f32;
                [u0, v0 + idx as f32 * step, u1, v0 + (idx + 1) as f32 * step]
            }
            SpriteFrameLayout::HorizontalStrip { frames } => {
                if frames <= 1 {
                    return self.uv;
                }
                let count = frames as usize;
                let idx = frame_index % count;
                let step = (u1 - u0) / count as f32;
                [u0 + idx as f32 * step, v0, u0 + (idx + 1) as f32 * step, v1]
            }
        }
    }
}

/// Calibrated foreground, shadow, surface, and accent colors for a UI skin.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiPaletteTokens {
    pub is_light_surface: bool,
    pub dialogue_text: [f32; 4],
    pub dialogue_shadow: Option<[f32; 4]>,
    pub nameplate_text: [f32; 4],
    pub nameplate_shadow: Option<[f32; 4]>,
    pub notice_text: [f32; 4],
    pub read_indicator_rgb: [f32; 3],
    pub choice_text: [f32; 4],
    pub choice_selected_text: [f32; 4],
    pub choice_visited_text: [f32; 4],
    pub choice_disabled_text: [f32; 4],
    pub choice_shadow: Option<[f32; 4]>,
    pub backdrop_tint: [f32; 4],
    pub panel_fill: [f32; 4],
    pub panel_border: [f32; 4],
    pub panel_selected_fill: [f32; 4],
    pub panel_selected_border: [f32; 4],
    pub header_fill: [f32; 4],
    pub header_text: [f32; 4],
    pub header_shadow: Option<[f32; 4]>,
    pub footer_fill: [f32; 4],
    pub footer_text: [f32; 4],
    pub body_text: [f32; 4],
    pub body_shadow: Option<[f32; 4]>,
    pub muted_text: [f32; 4],
    pub accent_rgb: [f32; 3],
    pub secondary_accent_rgb: [f32; 3],
    pub confirm_accent_rgb: [f32; 3],
    pub destructive_rgb: [f32; 3],
}

impl Default for UiPaletteTokens {
    fn default() -> Self {
        Self::modern_default()
    }
}

impl UiPaletteTokens {
    /// Procedural dark-navy palette matching OpenGuyzware's Modern UI.
    pub fn modern_default() -> Self {
        Self {
            is_light_surface: false,
            dialogue_text: [0.97, 0.98, 1.0, 1.0],
            dialogue_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            nameplate_text: [1.0, 0.96, 0.80, 1.0],
            nameplate_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            notice_text: [0.88, 0.94, 1.0, 1.0],
            read_indicator_rgb: [0.58, 0.84, 1.0],
            choice_text: [0.92, 0.95, 1.0, 0.96],
            choice_selected_text: [1.0, 0.98, 0.86, 1.0],
            choice_visited_text: [0.76, 0.84, 0.95, 0.88],
            choice_disabled_text: [0.56, 0.60, 0.68, 0.72],
            choice_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            backdrop_tint: [0.02, 0.04, 0.08, 0.78],
            panel_fill: [0.07, 0.11, 0.18, 0.90],
            panel_border: [0.34, 0.56, 0.82, 0.82],
            panel_selected_fill: [0.14, 0.25, 0.42, 0.96],
            panel_selected_border: [0.62, 0.86, 1.0, 0.98],
            header_fill: [0.06, 0.10, 0.17, 0.94],
            header_text: [0.96, 0.98, 1.0, 1.0],
            header_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            footer_fill: [0.05, 0.08, 0.14, 0.92],
            footer_text: [0.82, 0.89, 0.98, 0.95],
            body_text: [0.94, 0.96, 1.0, 0.98],
            body_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            muted_text: [0.68, 0.76, 0.88, 0.90],
            accent_rgb: [0.45, 0.78, 1.0],
            secondary_accent_rgb: [1.0, 0.78, 0.36],
            confirm_accent_rgb: [0.32, 0.82, 0.56],
            destructive_rgb: [0.95, 0.36, 0.40],
        }
    }

    /// High-contrast dark-ink palette for bright white or pastel UI canvases.
    pub fn light_anime_default() -> Self {
        Self {
            is_light_surface: true,
            dialogue_text: [0.15, 0.18, 0.22, 1.0],
            dialogue_shadow: Some([1.0, 1.0, 1.0, 0.45]),
            nameplate_text: [0.14, 0.16, 0.20, 1.0],
            nameplate_shadow: Some([1.0, 1.0, 1.0, 0.55]),
            notice_text: [0.18, 0.26, 0.34, 1.0],
            read_indicator_rgb: [0.22, 0.56, 0.26],
            choice_text: [0.18, 0.22, 0.26, 1.0],
            choice_selected_text: [0.10, 0.12, 0.16, 1.0],
            choice_visited_text: [0.38, 0.44, 0.50, 0.92],
            choice_disabled_text: [0.55, 0.58, 0.62, 0.78],
            choice_shadow: None,
            backdrop_tint: [0.96, 0.97, 0.98, 0.86],
            panel_fill: [0.97, 0.98, 0.97, 0.94],
            panel_border: [0.46, 0.74, 0.34, 0.90],
            panel_selected_fill: [0.90, 0.98, 0.82, 0.98],
            panel_selected_border: [0.92, 0.38, 0.58, 0.96],
            header_fill: [0.95, 0.98, 0.93, 0.96],
            header_text: [0.16, 0.22, 0.18, 1.0],
            header_shadow: None,
            footer_fill: [0.94, 0.96, 0.95, 0.95],
            footer_text: [0.28, 0.34, 0.32, 0.96],
            body_text: [0.16, 0.19, 0.23, 1.0],
            body_shadow: None,
            muted_text: [0.42, 0.46, 0.50, 0.94],
            accent_rgb: [0.36, 0.76, 0.24],
            secondary_accent_rgb: [0.94, 0.38, 0.58],
            confirm_accent_rgb: [0.24, 0.70, 0.38],
            destructive_rgb: [0.86, 0.26, 0.34],
        }
    }

    /// Warm parchment/cream palette with deep charcoal ink and crimson/amber accents.
    pub fn warm_parchment_default() -> Self {
        Self {
            is_light_surface: true,
            dialogue_text: [0.18, 0.13, 0.10, 1.0],
            dialogue_shadow: Some([1.0, 0.97, 0.90, 0.42]),
            nameplate_text: [0.98, 0.96, 0.90, 1.0],
            nameplate_shadow: Some([0.16, 0.06, 0.05, 0.70]),
            notice_text: [0.30, 0.16, 0.12, 1.0],
            read_indicator_rgb: [0.70, 0.32, 0.14],
            choice_text: [0.22, 0.15, 0.11, 1.0],
            choice_selected_text: [0.14, 0.08, 0.05, 1.0],
            choice_visited_text: [0.44, 0.35, 0.28, 0.90],
            choice_disabled_text: [0.54, 0.48, 0.43, 0.76],
            choice_shadow: None,
            backdrop_tint: [0.14, 0.09, 0.07, 0.62],
            panel_fill: [0.95, 0.91, 0.84, 0.95],
            panel_border: [0.72, 0.20, 0.18, 0.92],
            panel_selected_fill: [0.98, 0.92, 0.78, 0.98],
            panel_selected_border: [0.86, 0.32, 0.16, 0.98],
            header_fill: [0.72, 0.20, 0.18, 0.96],
            header_text: [0.99, 0.96, 0.90, 1.0],
            header_shadow: Some([0.18, 0.06, 0.05, 0.65]),
            footer_fill: [0.90, 0.84, 0.76, 0.95],
            footer_text: [0.28, 0.20, 0.15, 0.96],
            body_text: [0.20, 0.14, 0.11, 1.0],
            body_shadow: None,
            muted_text: [0.46, 0.38, 0.32, 0.94],
            accent_rgb: [0.78, 0.22, 0.18],
            secondary_accent_rgb: [0.88, 0.56, 0.16],
            confirm_accent_rgb: [0.24, 0.60, 0.32],
            destructive_rgb: [0.80, 0.18, 0.18],
        }
    }

    /// Deep charcoal/slate palette for dark native UI frames.
    pub fn dark_classic_default() -> Self {
        Self {
            is_light_surface: false,
            dialogue_text: [0.96, 0.96, 0.94, 1.0],
            dialogue_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            nameplate_text: [1.0, 0.93, 0.72, 1.0],
            nameplate_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            notice_text: [0.90, 0.92, 0.96, 1.0],
            read_indicator_rgb: [0.82, 0.76, 0.44],
            choice_text: [0.93, 0.94, 0.95, 0.96],
            choice_selected_text: [1.0, 0.96, 0.78, 1.0],
            choice_visited_text: [0.72, 0.76, 0.82, 0.88],
            choice_disabled_text: [0.50, 0.53, 0.58, 0.72],
            choice_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            backdrop_tint: [0.04, 0.05, 0.07, 0.78],
            panel_fill: [0.10, 0.11, 0.14, 0.92],
            panel_border: [0.46, 0.50, 0.58, 0.84],
            panel_selected_fill: [0.20, 0.24, 0.32, 0.96],
            panel_selected_border: [0.86, 0.76, 0.42, 0.96],
            header_fill: [0.08, 0.09, 0.12, 0.95],
            header_text: [0.97, 0.96, 0.92, 1.0],
            header_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            footer_fill: [0.07, 0.08, 0.10, 0.93],
            footer_text: [0.82, 0.84, 0.88, 0.95],
            body_text: [0.94, 0.95, 0.96, 0.98],
            body_shadow: Some([0.0, 0.0, 0.0, 0.72]),
            muted_text: [0.64, 0.68, 0.74, 0.90],
            accent_rgb: [0.84, 0.72, 0.34],
            secondary_accent_rgb: [0.52, 0.74, 0.94],
            confirm_accent_rgb: [0.36, 0.78, 0.52],
            destructive_rgb: [0.90, 0.34, 0.36],
        }
    }
}

/// Geometry and text-padding metrics for a skinned dialogue box in virtual `480×272` space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UiDialogueLayout {
    pub box_rect: [f32; 4],
    pub nameplate_integrated: bool,
    pub nameplate_rect: [f32; 4],
    /// Inner text padding `[left, top, right, bottom]` relative to `box_rect`.
    pub text_padding: [f32; 4],
    pub wait_cursor_pos: [f32; 2],
    pub wait_cursor_size: [f32; 2],
    /// Right-aligned anchor `[right_x, y]` for status ribbons and badges.
    pub status_row_pos: [f32; 2],
    pub window_face_rect: [f32; 4],
}

impl Default for UiDialogueLayout {
    fn default() -> Self {
        Self {
            box_rect: [10.0, 184.0, 460.0, 80.0],
            nameplate_integrated: false,
            nameplate_rect: [16.0, 166.0, 118.0, 19.0],
            text_padding: [12.0, 9.0, 12.0, 9.0],
            wait_cursor_pos: [452.0, 248.0],
            wait_cursor_size: [12.0, 12.0],
            status_row_pos: [462.0, 188.0],
            window_face_rect: [16.0, 186.0, 76.0, 76.0],
        }
    }
}

/// Sprite states for a skinned title-screen menu item.
#[derive(Debug, Clone, PartialEq)]
pub struct UiTitleButtonSprites {
    pub normal: UiSpriteSlice,
    pub selected: UiSpriteSlice,
    pub disabled: Option<UiSpriteSlice>,
}

/// Complete game-agnostic set of optional native UI sprite slices, layout metrics, and palette.
#[derive(Debug, Clone, Default)]
pub struct UiSkinSet {
    pub skin_id: String,
    pub palette: UiPaletteTokens,
    pub dialogue_layout: UiDialogueLayout,
    // Dialogue slots
    pub dialogue_window: Option<UiSpriteSlice>,
    pub dialogue_window_notice: Option<UiSpriteSlice>,
    pub dialogue_nameplate: Option<UiSpriteSlice>,
    pub dialogue_wait_cursor: Option<UiSpriteSlice>,
    pub status_auto: Option<UiSpriteSlice>,
    pub status_skip: Option<UiSpriteSlice>,
    pub status_auto_skip: Option<UiSpriteSlice>,
    pub window_face_frame: Option<UiSpriteSlice>,
    // Choice & mechanics slots
    pub choice_normal: Option<UiSpriteSlice>,
    pub choice_selected: Option<UiSpriteSlice>,
    pub choice_visited: Option<UiSpriteSlice>,
    pub choice_disabled: Option<UiSpriteSlice>,
    pub choice_compact_normal: Option<UiSpriteSlice>,
    pub choice_compact_selected: Option<UiSpriteSlice>,
    pub ois_icons: Option<UiSpriteSlice>,
    pub ois_focus: Option<UiSpriteSlice>,
    pub document_memo_frame: Option<UiSpriteSlice>,
    pub document_mail_frame: Option<UiSpriteSlice>,
    pub toradora_hud_plate: Option<UiSpriteSlice>,
    pub toradora_item_window: Option<UiSpriteSlice>,
    pub toradora_topic_on: Option<UiSpriteSlice>,
    pub toradora_topic_off: Option<UiSpriteSlice>,
    // Title slots
    pub title_buttons: Vec<(usize, UiTitleButtonSprites)>,
    pub title_button_frame_normal: Option<UiSpriteSlice>,
    pub title_button_frame_selected: Option<UiSpriteSlice>,
    pub title_copyright: Option<UiSpriteSlice>,
    pub title_scrim_alpha: f32,
    pub show_engine_brand_badge: bool,
    // Overlay / hub slots
    pub save_bg: Option<UiSpriteSlice>,
    pub load_bg: Option<UiSpriteSlice>,
    pub save_card_frame: Option<UiSpriteSlice>,
    pub save_card_selected: Option<UiSpriteSlice>,
    pub backlog_bg: Option<UiSpriteSlice>,
    pub backlog_row_frame: Option<UiSpriteSlice>,
    pub backlog_voice_on: Option<UiSpriteSlice>,
    pub backlog_voice_off: Option<UiSpriteSlice>,
    pub settings_bg: Option<UiSpriteSlice>,
    pub settings_row_normal: Option<UiSpriteSlice>,
    pub settings_row_selected: Option<UiSpriteSlice>,
    pub settings_slider_track: Option<UiSpriteSlice>,
    pub settings_slider_knob: Option<UiSpriteSlice>,
    pub flowchart_bg: Option<UiSpriteSlice>,
    pub flowchart_node_frame: Option<UiSpriteSlice>,
    pub gallery_bg: Option<UiSpriteSlice>,
    pub gallery_cg_bg: Option<UiSpriteSlice>,
    pub gallery_thumb_frame: Option<UiSpriteSlice>,
    pub gallery_thumb_cursor: Option<UiSpriteSlice>,
    pub gallery_music_bg: Option<UiSpriteSlice>,
    pub confirm_dialog_bg: Option<UiSpriteSlice>,
    pub scrollbar_track: Option<UiSpriteSlice>,
    pub scrollbar_thumb: Option<UiSpriteSlice>,
    pub cursor_sprite: Option<UiSpriteSlice>,
    pub gen3_sns_banners: [Option<UiSpriteSlice>; 5],
    pub gen3_chat_backdrops: [Option<UiSpriteSlice>; 5],
}

impl UiSkinSet {
    /// Looks up custom title-menu button sprites matching `item_index`.
    pub fn title_button_for(&self, item_index: usize) -> Option<&UiTitleButtonSprites> {
        self.title_buttons
            .iter()
            .find(|(idx, _)| *idx == item_index)
            .map(|(_, sprites)| sprites)
    }
}

/// Active theme mode and optional loaded native UI skin passed into `*_styled` renderers.
#[derive(Debug, Clone, Copy)]
pub struct UiRenderStyle<'a> {
    pub mode: UiThemeMode,
    pub skin: Option<&'a UiSkinSet>,
}

impl<'a> UiRenderStyle<'a> {
    pub const fn modern() -> Self {
        Self {
            mode: UiThemeMode::Modern,
            skin: None,
        }
    }

    pub const fn legacy(skin: Option<&'a UiSkinSet>) -> Self {
        Self {
            mode: UiThemeMode::Legacy,
            skin,
        }
    }

    /// Returns the attached skin strictly when rendering in [`UiThemeMode::Legacy`].
    pub const fn active_legacy_skin(&self) -> Option<&'a UiSkinSet> {
        match self.mode {
            UiThemeMode::Legacy => self.skin,
            UiThemeMode::Modern => None,
        }
    }
}

/// Computes the tight bounding rectangle `[min_x, min_y, width, height]` of all pixels with
/// `alpha >= alpha_threshold`. Returns `None` if the image is empty or fully transparent.
pub fn compute_opaque_content_bounds(img: &DecodedGim, alpha_threshold: u8) -> Option<[u32; 4]> {
    if img.width == 0 || img.height == 0 {
        return None;
    }
    let mut min_x = u32::MAX;
    let mut min_y = u32::MAX;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    let stride = img.width as usize * 4;
    for y in 0..img.height {
        let row_base = y as usize * stride;
        for x in 0..img.width {
            let alpha_idx = row_base + x as usize * 4 + 3;
            let Some(&a) = img.rgba.get(alpha_idx) else {
                continue;
            };
            if a >= alpha_threshold {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }

    if found {
        Some([min_x, min_y, max_x - min_x + 1, max_y - min_y + 1])
    } else {
        None
    }
}

/// Builds a [`UiSpriteSlice`] from pixel coordinates `[x, y, w, h]` inside a `tex_w × tex_h`
/// texture, safely clamping UVs to `[0.0, 1.0]` and applying a half-texel inset when
/// `half_texel_inset && px_w > 1 && px_h > 1` to avoid atlas neighbor bleeding.
pub fn slice_from_pixels(
    tex_key: impl Into<String>,
    tex_w: u32,
    tex_h: u32,
    px_rect: [u32; 4],
    half_texel_inset: bool,
) -> UiSpriteSlice {
    if tex_w == 0 || tex_h == 0 {
        return UiSpriteSlice {
            tex_key: tex_key.into(),
            uv: [0.0, 0.0, 1.0, 1.0],
            source_size: [px_rect[2] as f32, px_rect[3] as f32],
            tint: [1.0; 4],
            nine_slice: None,
            frames: SpriteFrameLayout::Single,
        };
    }

    let x0 = px_rect[0].min(tex_w);
    let y0 = px_rect[1].min(tex_h);
    let x1 = px_rect[0].saturating_add(px_rect[2]).min(tex_w);
    let y1 = px_rect[1].saturating_add(px_rect[3]).min(tex_h);
    let px_w = x1.saturating_sub(x0);
    let px_h = y1.saturating_sub(y0);

    let inv_w = 1.0 / tex_w as f32;
    let inv_h = 1.0 / tex_h as f32;
    let mut u0 = x0 as f32 * inv_w;
    let mut v0 = y0 as f32 * inv_h;
    let mut u1 = x1 as f32 * inv_w;
    let mut v1 = y1 as f32 * inv_h;

    if half_texel_inset && px_w > 1 && px_h > 1 {
        u0 += 0.5 * inv_w;
        v0 += 0.5 * inv_h;
        u1 -= 0.5 * inv_w;
        v1 -= 0.5 * inv_h;
    }

    u0 = u0.clamp(0.0, 1.0);
    v0 = v0.clamp(0.0, 1.0);
    u1 = u1.clamp(u0, 1.0);
    v1 = v1.clamp(v0, 1.0);

    UiSpriteSlice {
        tex_key: tex_key.into(),
        uv: [u0, v0, u1, v1],
        source_size: [px_w as f32, px_h as f32],
        tint: [1.0; 4],
        nine_slice: None,
        frames: SpriteFrameLayout::Single,
    }
}

/// Builds a [`UiSpriteSlice`] covering the full `tex_w × tex_h` texture.
pub fn slice_full_texture(tex_key: impl Into<String>, tex_w: u32, tex_h: u32) -> UiSpriteSlice {
    slice_from_pixels(tex_key, tex_w, tex_h, [0, 0, tex_w, tex_h], false)
}

/// Emits HUD quad(s) for `slice` into `rect`. Uses 9-slice expansion when configured on a
/// single-frame slice; otherwise emits one textured quad using `slice.frame_uv(frame_index)`.
pub fn push_sprite_slice(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    slice: &UiSpriteSlice,
    alpha: f32,
    frame_index: usize,
) {
    let eff_a = (slice.tint[3] * alpha).clamp(0.0, 1.0);
    if rect[2] <= 0.0 || rect[3] <= 0.0 || eff_a <= 0.001 {
        return;
    }
    if let Some(insets) = slice.nine_slice {
        if slice.frames == SpriteFrameLayout::Single {
            push_nine_slice(out, rect, slice, insets, alpha);
            return;
        }
    }
    out.push(QuadCommand {
        texture: TextureRef::Cached(slice.tex_key.clone()),
        rect,
        uv: slice.frame_uv(frame_index),
        color: [slice.tint[0], slice.tint[1], slice.tint[2], eff_a],
        apply_camera: false,
    });
}

/// Emits up to 9 non-overlapping HUD quads preserving corner aspect ratios.
/// Insets are proportionally clamped so `left + right <= rect[2]` and `top + bottom <= rect[3]`.
pub fn push_nine_slice(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    slice: &UiSpriteSlice,
    insets: NineSliceInsets,
    alpha: f32,
) {
    let [x, y, rw, rh] = rect;
    let eff_a = (slice.tint[3] * alpha).clamp(0.0, 1.0);
    if rw <= 0.0 || rh <= 0.0 || eff_a <= 0.001 {
        return;
    }

    let src_w = slice.source_size[0].max(1.0);
    let src_h = slice.source_size[1].max(1.0);

    let mut sl = insets.left.max(0.0).min(src_w);
    let mut sr = insets.right.max(0.0).min(src_w);
    if sl + sr > src_w {
        let k = src_w / (sl + sr);
        sl *= k;
        sr *= k;
    }

    let mut st = insets.top.max(0.0).min(src_h);
    let mut sb = insets.bottom.max(0.0).min(src_h);
    if st + sb > src_h {
        let k = src_h / (st + sb);
        st *= k;
        sb *= k;
    }

    let mut dl = sl;
    let mut dr = sr;
    if dl + dr > rw {
        let k = rw / (dl + dr);
        dl *= k;
        dr *= k;
    }

    let mut dt = st;
    let mut db = sb;
    if dt + db > rh {
        let k = rh / (dt + db);
        dt *= k;
        db *= k;
    } else if rh < src_h {
        // Proportionally scale vertical border thickness when shrinking tall frames into compact
        // buttons so top/bottom strokes do not crowd label text.
        let scale_y = (rh / src_h).clamp(0.45, 1.0);
        dt = st * scale_y;
        db = sb * scale_y;
    }

    let [u0, v0, u1, v1] = slice.uv;
    let du = u1 - u0;
    let dv = v1 - v0;
    let ul = u0 + du * (sl / src_w);
    let ur = u1 - du * (sr / src_w);
    let vt = v0 + dv * (st / src_h);
    let vb = v1 - dv * (sb / src_h);

    let xs = [x, x + dl, x + rw - dr, x + rw];
    let ys = [y, y + dt, y + rh - db, y + rh];
    let us = [u0, ul, ur, u1];
    let vs = [v0, vt, vb, v1];
    let color = [slice.tint[0], slice.tint[1], slice.tint[2], eff_a];

    for row in 0..3 {
        let h = ys[row + 1] - ys[row];
        if h <= 0.001 {
            continue;
        }
        for col in 0..3 {
            let w = xs[col + 1] - xs[col];
            if w <= 0.001 {
                continue;
            }
            out.push(QuadCommand {
                texture: TextureRef::Cached(slice.tex_key.clone()),
                rect: [xs[col], ys[row], w, h],
                uv: [us[col], vs[row], us[col + 1], vs[row + 1]],
                color,
                apply_camera: false,
            });
        }
    }
}

/// Renders a panel using `slice` when available, or falls back to a palette-tinted [`push_panel_box`].
#[allow(clippy::too_many_arguments)]
pub fn push_skinned_panel_box(
    out: &mut Vec<QuadCommand>,
    rect: [f32; 4],
    slice: Option<&UiSpriteSlice>,
    alpha: f32,
    fallback_fill: [f32; 4],
    fallback_border: [f32; 4],
    border_thickness: f32,
    shadow_alpha: f32,
    top_highlight: bool,
) {
    if let Some(s) = slice {
        push_sprite_slice(out, rect, s, alpha, 0);
        return;
    }
    let a = alpha.clamp(0.0, 1.0);
    push_panel_box(
        out,
        rect,
        [
            fallback_fill[0],
            fallback_fill[1],
            fallback_fill[2],
            fallback_fill[3] * a,
        ],
        [
            fallback_border[0],
            fallback_border[1],
            fallback_border[2],
            fallback_border[3] * a,
        ],
        border_thickness,
        shadow_alpha * a,
        top_highlight,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gim::GimPixelFormat;

    fn make_gim(width: u32, height: u32) -> DecodedGim {
        DecodedGim {
            width,
            height,
            rgba: vec![0u8; (width * height * 4) as usize],
            pixel_format: GimPixelFormat::Rgba8888,
            swizzled: false,
            file_info: None,
        }
    }

    #[test]
    fn compute_opaque_content_bounds_trims_transparent_padding() {
        let empty = make_gim(16, 16);
        assert_eq!(compute_opaque_content_bounds(&empty, 1), None);

        let mut img = make_gim(16, 12);
        for y in 2..9 {
            for x in 3..13 {
                let idx = ((y * img.width + x) * 4 + 3) as usize;
                img.rgba[idx] = 200;
            }
        }
        // Pixel below threshold is ignored
        img.rgba[((img.width + 1) * 4 + 3) as usize] = 10;

        assert_eq!(
            compute_opaque_content_bounds(&img, 128),
            Some([3, 2, 10, 7])
        );
    }

    #[test]
    fn slice_from_pixels_applies_half_texel_inset_and_clamps() {
        let slice = slice_from_pixels("atlas", 100, 50, [10, 5, 40, 20], true);
        let eps = 1e-6;
        assert!((slice.uv[0] - 0.105).abs() < eps);
        assert!((slice.uv[1] - 0.11).abs() < eps);
        assert!((slice.uv[2] - 0.495).abs() < eps);
        assert!((slice.uv[3] - 0.49).abs() < eps);
        assert_eq!(slice.source_size, [40.0, 20.0]);

        // 1px slice skips half-texel inset so UVs do not invert
        let thin = slice_from_pixels("atlas", 100, 50, [10, 5, 1, 20], true);
        assert!((thin.uv[0] - 0.10).abs() < eps);
        assert!((thin.uv[2] - 0.11).abs() < eps);

        // Out-of-bounds rect clamps safely into [0.0, 1.0]
        let clamped = slice_from_pixels("atlas", 64, 64, [48, 48, 100, 100], false);
        assert!((clamped.uv[0] - 0.75).abs() < eps);
        assert!((clamped.uv[1] - 0.75).abs() < eps);
        assert!((clamped.uv[2] - 1.0).abs() < eps);
        assert!((clamped.uv[3] - 1.0).abs() < eps);
        assert_eq!(clamped.source_size, [16.0, 16.0]);

        let full = slice_full_texture("bg", 480, 272);
        assert_eq!(full.uv, [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(full.source_size, [480.0, 272.0]);
    }

    #[test]
    fn sprite_frame_layout_computes_vertical_and_horizontal_strip_uvs() {
        let eps = 1e-6;
        let base = slice_from_pixels("strip", 64, 96, [0, 0, 64, 96], false);

        let vstrip = base
            .clone()
            .with_frames(SpriteFrameLayout::VerticalStrip { frames: 3 });
        let f0 = vstrip.frame_uv(0);
        let f1 = vstrip.frame_uv(1);
        let f3 = vstrip.frame_uv(3); // wraps to frame 0
        assert!((f0[1] - 0.0).abs() < eps && (f0[3] - 1.0 / 3.0).abs() < eps);
        assert!((f1[1] - 1.0 / 3.0).abs() < eps && (f1[3] - 2.0 / 3.0).abs() < eps);
        assert_eq!(f3, f0);

        let hstrip = base.with_frames(SpriteFrameLayout::HorizontalStrip { frames: 4 });
        let h2 = hstrip.frame_uv(2);
        assert!((h2[0] - 0.5).abs() < eps && (h2[2] - 0.75).abs() < eps);
        assert_eq!(h2[1], 0.0);
        assert_eq!(h2[3], 1.0);
    }

    #[test]
    fn push_nine_slice_handles_normal_and_tiny_degenerate_rects() {
        let slice = slice_from_pixels("win", 100, 80, [0, 0, 100, 80], false).with_nine_slice(
            NineSliceInsets {
                left: 10.0,
                top: 8.0,
                right: 12.0,
                bottom: 9.0,
            },
        );

        let mut normal = Vec::new();
        push_sprite_slice(&mut normal, [10.0, 20.0, 200.0, 100.0], &slice, 0.5, 0);
        assert_eq!(normal.len(), 9);
        assert!((normal[0].color[3] - 0.5).abs() < 1e-6);
        // Corner dimensions remain preserved
        assert!((normal[0].rect[2] - 10.0).abs() < 1e-5);
        assert!((normal[0].rect[3] - 8.0).abs() < 1e-5);
        assert!((normal[8].rect[2] - 12.0).abs() < 1e-5);
        assert!((normal[8].rect[3] - 9.0).abs() < 1e-5);

        // Tiny rect smaller than left+right and top+bottom clamps to 4 non-overlapping corners
        let mut tiny = Vec::new();
        push_nine_slice(
            &mut tiny,
            [5.0, 5.0, 11.0, 10.0],
            &slice,
            slice.nine_slice.unwrap(),
            1.0,
        );
        assert_eq!(tiny.len(), 4);
        for q in &tiny {
            assert!(q.rect[2] > 0.0 && q.rect[3] > 0.0);
            assert!(q.rect[0] >= 5.0 - 1e-5 && q.rect[0] + q.rect[2] <= 16.0 + 1e-5);
            assert!(q.rect[1] >= 5.0 - 1e-5 && q.rect[1] + q.rect[3] <= 15.0 + 1e-5);
        }
        // Horizontal corners meet cleanly without overlapping
        assert!(((tiny[0].rect[0] + tiny[0].rect[2]) - tiny[1].rect[0]).abs() < 1e-5);
    }

    #[test]
    fn push_nine_slice_scales_vertical_insets_when_downscaled() {
        let slice = slice_from_pixels("bar", 403, 36, [0, 0, 403, 36], false).with_nine_slice(
            NineSliceInsets {
                left: 16.0,
                top: 6.0,
                right: 18.0,
                bottom: 6.0,
            },
        );

        // Native height preserves exact 1:1 vertical insets.
        let mut native = Vec::new();
        push_nine_slice(
            &mut native,
            [12.0, 40.0, 200.0, 36.0],
            &slice,
            slice.nine_slice.unwrap(),
            1.0,
        );
        assert_eq!(native.len(), 9);
        assert!((native[0].rect[3] - 6.0).abs() < 1e-5);
        assert!((native[8].rect[3] - 6.0).abs() < 1e-5);
        assert!((native[4].rect[3] - 24.0).abs() < 1e-5);

        // Compact 18px button scales vertical insets by 18/36 = 0.5 -> dt=db=3.0, interior=12.0.
        let mut compact = Vec::new();
        push_nine_slice(
            &mut compact,
            [12.0, 45.0, 200.0, 18.0],
            &slice,
            slice.nine_slice.unwrap(),
            1.0,
        );
        assert_eq!(compact.len(), 9);
        assert!((compact[0].rect[3] - 3.0).abs() < 1e-5);
        assert!((compact[8].rect[3] - 3.0).abs() < 1e-5);
        assert!((compact[4].rect[3] - 12.0).abs() < 1e-5);

        // Very short button clamps scale_y at 0.45 -> dt=db=2.7 instead of collapsing borders.
        let mut short = Vec::new();
        push_nine_slice(
            &mut short,
            [12.0, 45.0, 200.0, 14.0],
            &slice,
            slice.nine_slice.unwrap(),
            1.0,
        );
        assert_eq!(short.len(), 9);
        assert!((short[0].rect[3] - 2.7).abs() < 1e-5);
        assert!((short[8].rect[3] - 2.7).abs() < 1e-5);
        assert!((short[4].rect[3] - 8.6).abs() < 1e-5);
    }

    #[test]
    fn render_style_exposes_skin_only_in_legacy_mode() {
        let skin = UiSkinSet {
            skin_id: "test".into(),
            palette: UiPaletteTokens::light_anime_default(),
            title_buttons: vec![(
                2,
                UiTitleButtonSprites {
                    normal: slice_full_texture("btn_n", 64, 24),
                    selected: slice_full_texture("btn_s", 64, 24),
                    disabled: None,
                },
            )],
            ..Default::default()
        };
        assert!(skin.title_button_for(2).is_some());
        assert!(skin.title_button_for(0).is_none());

        let legacy = UiRenderStyle::legacy(Some(&skin));
        assert!(legacy.active_legacy_skin().is_some());
        assert!(UiRenderStyle::modern().active_legacy_skin().is_none());

        let modern_with_skin = UiRenderStyle {
            mode: UiThemeMode::Modern,
            skin: Some(&skin),
        };
        assert!(modern_with_skin.active_legacy_skin().is_none());
    }
}
