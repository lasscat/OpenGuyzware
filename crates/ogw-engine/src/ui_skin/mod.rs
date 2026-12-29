use std::collections::HashMap;
use std::sync::Arc;

use ogw_gfx::{
    compute_opaque_content_bounds, slice_from_pixels, CompositeUiUpscaler, DecodedGim,
    PassthroughUiUpscaler, RecompUiUpscaler, UiPaletteTokens, UiSkinSet, UiSpriteSlice,
    UiTextureMeta, UiTextureUpscaler, UiUpscaleConfig, UiUpscaleMethod,
};
use ogw_vfs::EngineGeneration;

use crate::scene::SceneHost;

mod gen1_1;
mod gen2;
mod gen3_0;
mod other_gens;

#[cfg(test)]
mod tests;

/// Resolved native UI skin set together with all decoded (and optionally upscaled) UI textures.
#[derive(Debug, Clone)]
pub struct ResolvedUiSkin {
    pub skin: UiSkinSet,
    pub textures: HashMap<String, Arc<DecodedGim>>,
    pub texture_meta: HashMap<String, UiTextureMeta>,
}

impl ResolvedUiSkin {
    /// Returns the number of cached native UI textures loaded for this skin.
    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }
}

/// Loads each mounted game's authentic native UI textures, calibrated atlas slices,
/// and contrast-safe typography palette from the disc VFS.
pub struct UiSkinResolver;

impl UiSkinResolver {
    /// Loads the native UI skin for `host` using the default [`PassthroughUiUpscaler`].
    pub fn load_for_host(host: &mut SceneHost) -> ResolvedUiSkin {
        Self::load_for_host_with_upscaler(host, &PassthroughUiUpscaler, &UiUpscaleConfig::default())
    }

    /// Loads the native UI skin for `host` using [`RecompUiUpscaler`] with 2× `LanczosSharpen`
    /// when `upscale_enabled` is `true` (automatically skipping already-HD `>= 1024px` textures).
    pub fn load_for_host_recomp(host: &mut SceneHost, upscale_enabled: bool) -> ResolvedUiSkin {
        let cfg = UiUpscaleConfig {
            enabled: upscale_enabled,
            target_scale: 2,
            method: UiUpscaleMethod::LanczosSharpen,
            allow_loose_hd_packs: false,
        };
        Self::load_for_host_with_upscaler(host, &RecompUiUpscaler, &cfg)
    }

    /// Loads the native UI skin for `host` using [`CompositeUiUpscaler`] (preferring loose HD
    /// replacement packs from `host.vfs().override_dirs()` when enabled, then falling back to
    /// algorithmic upscaling according to `upscale_cfg`).
    pub fn load_for_host_with_config(
        host: &mut SceneHost,
        upscale_cfg: &UiUpscaleConfig,
    ) -> ResolvedUiSkin {
        let upscaler = CompositeUiUpscaler::new(
            host.vfs().override_dirs().to_vec(),
            host.disc_id().to_string(),
        );
        Self::load_for_host_with_upscaler(host, &upscaler, upscale_cfg)
    }

    /// Loads the native UI skin for `host`, routing every decoded texture through `upscaler`
    /// prior to GPU upload (the extension point for future Legacy-Upscaled texture packs/filters).
    pub fn load_for_host_with_upscaler(
        host: &mut SceneHost,
        upscaler: &dyn UiTextureUpscaler,
        upscale_cfg: &UiUpscaleConfig,
    ) -> ResolvedUiSkin {
        let skin_prefix = format!("ui_skin/{}", host.disc_id());
        let mut builder = UiSkinBuilder::new(skin_prefix, upscaler, upscale_cfg);

        let skin = match host.generation() {
            EngineGeneration::Gen1_1 => gen1_1::build(host, &mut builder),
            EngineGeneration::Gen2_0
            | EngineGeneration::Gen2_0b
            | EngineGeneration::Gen2_0c
            | EngineGeneration::Gen2_1 => gen2::build(host, &mut builder),
            EngineGeneration::Gen3_0 => gen3_0::build(host, &mut builder),
            EngineGeneration::Gen1_0
            | EngineGeneration::Gen1_1b
            | EngineGeneration::Gen2_2
            | EngineGeneration::CpkAno
            | EngineGeneration::CpkSsb
            | EngineGeneration::Unknown => other_gens::build(host, &mut builder),
        };

        ResolvedUiSkin {
            skin,
            textures: builder.textures,
            texture_meta: builder.texture_meta,
        }
    }
}

/// Shared texture registration and atlas slicing helper for per-generation UI skin profiles.
pub(crate) struct UiSkinBuilder<'a> {
    pub(crate) textures: HashMap<String, Arc<DecodedGim>>,
    pub(crate) texture_meta: HashMap<String, UiTextureMeta>,
    upscaler: &'a dyn UiTextureUpscaler,
    upscale_cfg: &'a UiUpscaleConfig,
    skin_prefix: String,
}

impl<'a> UiSkinBuilder<'a> {
    pub(crate) fn new(
        skin_prefix: String,
        upscaler: &'a dyn UiTextureUpscaler,
        upscale_cfg: &'a UiUpscaleConfig,
    ) -> Self {
        Self {
            textures: HashMap::new(),
            texture_meta: HashMap::new(),
            upscaler,
            upscale_cfg,
            skin_prefix,
        }
    }

    pub(crate) fn tex_key(&self, slot_id: &str) -> String {
        format!("{}/{slot_id}", self.skin_prefix)
    }

    /// Runs `upscaler.process_ui_texture`, stores the resulting texture & metadata under
    /// `<skin_prefix>/<slot_id>`, and returns `(tex_key, stored_width, stored_height)`.
    pub(crate) fn insert_texture(
        &mut self,
        slot_id: &str,
        raw_gim: Arc<DecodedGim>,
    ) -> (String, u32, u32) {
        let key = self.tex_key(slot_id);
        if let Some(existing) = self.textures.get(&key) {
            return (key, existing.width, existing.height);
        }

        let (stored_img, meta) =
            match self
                .upscaler
                .process_ui_texture(slot_id, &raw_gim, self.upscale_cfg)
            {
                Some((upscaled, meta)) => (Arc::new(upscaled), meta),
                None => {
                    let meta = UiTextureMeta::native(raw_gim.width, raw_gim.height);
                    (raw_gim, meta)
                }
            };
        let w = stored_img.width;
        let h = stored_img.height;
        self.textures.insert(key.clone(), stored_img);
        self.texture_meta.insert(key.clone(), meta);
        (key, w, h)
    }

    /// Registers `img` and returns a slice cropped to its opaque content bounds (computed on the
    /// native `img` and scaled proportionally if the upscaler changed texture dimensions).
    pub(crate) fn slice_trimmed(
        &mut self,
        slot_id: &str,
        img: Arc<DecodedGim>,
        alpha_threshold: u8,
    ) -> UiSpriteSlice {
        let src_w = img.width.max(1);
        let src_h = img.height.max(1);
        let bounds =
            compute_opaque_content_bounds(&img, alpha_threshold).unwrap_or([0, 0, src_w, src_h]);
        let (tex_key, tex_w, tex_h) = self.insert_texture(slot_id, img);
        let scaled = scale_px_rect(bounds, src_w, src_h, tex_w, tex_h);
        let mut slice = slice_from_pixels(tex_key, tex_w, tex_h, scaled, true);
        // Preserve logical source pixel dimensions for layout & 9-slice math even when upscaled.
        slice.source_size = [bounds[2] as f32, bounds[3] as f32];
        slice
    }

    /// Registers a full-screen background texture, cropping PSP `512×272` right-edge padding down
    /// to `[0, 0, 480, 272]` so zero padding bleed appears along the right edge.
    pub(crate) fn slice_fullscreen_480x272(
        &mut self,
        slot_id: &str,
        img: Arc<DecodedGim>,
    ) -> UiSpriteSlice {
        let src_w = img.width.max(1);
        let src_h = img.height.max(1);
        let px_rect = if src_w == 512 && src_h == 272 {
            [0, 0, 480, 272]
        } else {
            [0, 0, src_w, src_h]
        };
        let (tex_key, tex_w, tex_h) = self.insert_texture(slot_id, img);
        let scaled = scale_px_rect(px_rect, src_w, src_h, tex_w, tex_h);
        let mut slice = slice_from_pixels(tex_key, tex_w, tex_h, scaled, true);
        slice.source_size = [px_rect[2] as f32, px_rect[3] as f32];
        slice
    }

    /// Uploads `atlas_img` once under `shared_atlas_id` and returns a sub-rect slice with
    /// half-texel UV inset (scaling `px_rect` if an upscaler resized the atlas).
    pub(crate) fn slice_atlas_px(
        &mut self,
        shared_atlas_id: &str,
        atlas_img: Arc<DecodedGim>,
        px_rect: [u32; 4],
    ) -> UiSpriteSlice {
        let src_w = atlas_img.width.max(1);
        let src_h = atlas_img.height.max(1);
        let (tex_key, tex_w, tex_h) = self.insert_texture(shared_atlas_id, atlas_img);
        let scaled = scale_px_rect(px_rect, src_w, src_h, tex_w, tex_h);
        let mut slice = slice_from_pixels(tex_key, tex_w, tex_h, scaled, true);
        slice.source_size = [px_rect[2] as f32, px_rect[3] as f32];
        slice
    }
}

fn scale_px_rect(rect: [u32; 4], src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> [u32; 4] {
    if src_w == dst_w && src_h == dst_h {
        return rect;
    }
    let sx = dst_w as f32 / src_w.max(1) as f32;
    let sy = dst_h as f32 / src_h.max(1) as f32;
    let x = (rect[0] as f32 * sx).round() as u32;
    let y = (rect[1] as f32 * sy).round() as u32;
    let w = (rect[2] as f32 * sx).round().max(1.0) as u32;
    let h = (rect[3] as f32 * sy).round().max(1.0) as u32;
    [x, y, w, h]
}

/// Loads a resident UI texture from `first.dat/image_sharing` via `SceneHost::load_ui_atlas`.
pub(crate) fn load_first_sharing(host: &mut SceneHost, stem: &str) -> Option<Arc<DecodedGim>> {
    host.load_ui_atlas(stem).ok().flatten()
}

/// Searches the mounted seekmap for a leaf texture matching `stem_ci` (case-insensitive,
/// ignoring trailing spaces and known texture extensions), preferring paths containing any of
/// `container_hints`, then decodes its first layer via `SceneHost::decode_seekmap_gim_asset`.
pub(crate) fn load_seekmap_by_stem(
    host: &mut SceneHost,
    container_hints: &[&str],
    stem_ci: &str,
) -> Option<Arc<DecodedGim>> {
    let target = stem_ci.trim().to_ascii_lowercase();
    if target.is_empty() {
        return None;
    }
    let hints_low: Vec<String> = container_hints
        .iter()
        .map(|h| h.to_ascii_lowercase())
        .collect();
    let matched_path = host.vfs().seekmap().and_then(|map| {
        let mut fallback: Option<String> = None;
        for entry in map.leaf_entries() {
            let leaf = entry.name.trim_end_matches(' ').to_ascii_lowercase();
            let Some(stem) = strip_ui_tex_ext(&leaf) else {
                continue;
            };
            if stem != target {
                continue;
            }
            let path_low = entry.path.to_ascii_lowercase();
            if hints_low.is_empty() || hints_low.iter().any(|h| path_low.contains(h)) {
                return Some(entry.path.clone());
            }
            if fallback.is_none() {
                fallback = Some(entry.path.clone());
            }
        }
        fallback
    })?;
    let asset = host.decode_seekmap_gim_asset(&matched_path)?;
    let layer = asset.layers.first()?.clone();
    Some(Arc::new(layer))
}

fn strip_ui_tex_ext(name_lower: &str) -> Option<&str> {
    name_lower
        .strip_suffix(".gim.gz")
        .or_else(|| name_lower.strip_suffix(".gim"))
        .or_else(|| name_lower.strip_suffix(".dds.phyre"))
        .or_else(|| name_lower.strip_suffix(".tga.phyre"))
}

/// Computes mean Rec.709 luminance (`0.0..=1.0`) of visible pixels inside the central 60% of
/// `bounds`, falling back to lower alpha thresholds so semi-transparent parchment windows are
/// measured accurately rather than skewed by opaque borders.
pub fn sample_interior_luma(img: &DecodedGim, bounds: [u32; 4]) -> f32 {
    if img.width == 0 || img.height == 0 || bounds[2] == 0 || bounds[3] == 0 {
        return 0.0;
    }
    let bx1 = bounds[0].saturating_add(bounds[2]).min(img.width);
    let by1 = bounds[1].saturating_add(bounds[3]).min(img.height);
    let bx0 = bounds[0].min(bx1);
    let by0 = bounds[1].min(by1);
    let bw = bx1.saturating_sub(bx0);
    let bh = by1.saturating_sub(by0);
    if bw == 0 || bh == 0 {
        return 0.0;
    }

    let pad_x = (bw as f32 * 0.2) as u32;
    let pad_y = (bh as f32 * 0.2) as u32;
    let x0 = bx0 + pad_x;
    let y0 = by0 + pad_y;
    let x1 = bx1.saturating_sub(pad_x).max(x0 + 1).min(img.width);
    let y1 = by1.saturating_sub(pad_y).max(y0 + 1).min(img.height);

    for threshold in [128u8, 32u8, 1u8] {
        let mut luma_sum = 0.0f64;
        let mut count = 0usize;
        for y in y0..y1 {
            let row_base = y as usize * img.width as usize * 4;
            for x in x0..x1 {
                let idx = row_base + x as usize * 4;
                if idx + 3 >= img.rgba.len() {
                    continue;
                }
                if img.rgba[idx + 3] >= threshold {
                    let r = img.rgba[idx] as f64 / 255.0;
                    let g = img.rgba[idx + 1] as f64 / 255.0;
                    let b = img.rgba[idx + 2] as f64 / 255.0;
                    luma_sum += 0.2126 * r + 0.7152 * g + 0.0722 * b;
                    count += 1;
                }
            }
        }
        if count > 0 {
            return (luma_sum / count as f64) as f32;
        }
    }
    0.0
}

/// Builds a contrast-calibrated [`UiPaletteTokens`] from sampled dialogue-window and optional
/// menu-background luminance values (`0.0..=1.0`).
pub fn palette_for_surface_luma(
    window_luma: f32,
    menu_bg_luma: Option<f32>,
    accent_rgb: [f32; 3],
    secondary_accent_rgb: [f32; 3],
) -> UiPaletteTokens {
    let menu_luma = menu_bg_luma.unwrap_or(window_luma);
    let window_light = window_luma >= 0.48;
    let menu_light = menu_luma >= 0.52;

    let mut pal = if menu_light {
        UiPaletteTokens::light_anime_default()
    } else {
        UiPaletteTokens::dark_classic_default()
    };

    pal.is_light_surface = menu_light;
    pal.accent_rgb = accent_rgb;
    pal.secondary_accent_rgb = secondary_accent_rgb;

    if window_light {
        pal.dialogue_text = [0.12, 0.16, 0.14, 1.0];
        pal.dialogue_shadow = Some([1.0, 1.0, 1.0, 0.48]);
        pal.nameplate_text = [0.12, 0.15, 0.14, 1.0];
        pal.nameplate_shadow = Some([1.0, 1.0, 1.0, 0.55]);
        pal.notice_text = [0.18, 0.24, 0.30, 1.0];
        pal.choice_text = [0.14, 0.18, 0.16, 1.0];
        pal.choice_selected_text = [0.08, 0.11, 0.10, 1.0];
        pal.choice_visited_text = [0.36, 0.41, 0.40, 0.92];
        pal.choice_disabled_text = [0.52, 0.55, 0.54, 0.78];
        pal.choice_shadow = Some([1.0, 1.0, 1.0, 0.38]);
    } else {
        pal.dialogue_text = [0.97, 0.97, 0.95, 1.0];
        pal.dialogue_shadow = Some([0.0, 0.0, 0.0, 0.75]);
        pal.nameplate_text = [1.0, 0.95, 0.78, 1.0];
        pal.nameplate_shadow = Some([0.0, 0.0, 0.0, 0.78]);
        pal.notice_text = [0.90, 0.94, 1.0, 1.0];
        pal.choice_text = [0.95, 0.96, 0.97, 0.98];
        pal.choice_selected_text = [1.0, 0.97, 0.82, 1.0];
        pal.choice_visited_text = [0.74, 0.78, 0.84, 0.88];
        pal.choice_disabled_text = [0.54, 0.57, 0.62, 0.72];
        pal.choice_shadow = Some([0.0, 0.0, 0.0, 0.72]);
    }

    if menu_light {
        pal.panel_border = [accent_rgb[0], accent_rgb[1], accent_rgb[2], 0.88];
        pal.panel_selected_border = [
            secondary_accent_rgb[0],
            secondary_accent_rgb[1],
            secondary_accent_rgb[2],
            0.96,
        ];
        pal.panel_selected_fill = [
            (0.86 + accent_rgb[0] * 0.14).min(1.0),
            (0.86 + accent_rgb[1] * 0.14).min(1.0),
            (0.86 + accent_rgb[2] * 0.14).min(1.0),
            0.97,
        ];
        pal.header_fill = [
            (0.84 + accent_rgb[0] * 0.15).min(1.0),
            (0.84 + accent_rgb[1] * 0.15).min(1.0),
            (0.84 + accent_rgb[2] * 0.15).min(1.0),
            0.96,
        ];
        pal.header_text = [0.12, 0.16, 0.14, 1.0];
        pal.header_shadow = None;
        pal.body_text = [0.12, 0.15, 0.17, 1.0];
        pal.body_shadow = None;
        pal.muted_text = [0.38, 0.43, 0.45, 0.94];
    } else {
        pal.panel_border = [accent_rgb[0], accent_rgb[1], accent_rgb[2], 0.84];
        pal.panel_selected_border = [
            secondary_accent_rgb[0],
            secondary_accent_rgb[1],
            secondary_accent_rgb[2],
            0.96,
        ];
        pal.body_text = [0.95, 0.96, 0.97, 0.98];
        pal.body_shadow = Some([0.0, 0.0, 0.0, 0.72]);
        pal.muted_text = [0.68, 0.73, 0.79, 0.90];
    }

    pal
}

/// Computes `sample_interior_luma` over the opaque bounds of `img` (falling back to full image).
pub(crate) fn image_luma(img: &DecodedGim) -> f32 {
    let bounds = compute_opaque_content_bounds(img, 16).unwrap_or([0, 0, img.width, img.height]);
    sample_interior_luma(img, bounds)
}
