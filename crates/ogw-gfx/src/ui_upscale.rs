use serde::{Deserialize, Serialize};

use crate::gim::DecodedGim;

/// Upscaling strategy selector reserved for the future Legacy-Upscaled texture layer.
///
/// Only [`UiUpscaleMethod::None`] is active today. Reserved future variants:
/// - `ExternalHdPack` — load pre-authored HD replacement packs mapped by slot ID
/// - `CrispAnime` — edge-preserving pixel-art / anime vectorization (e.g., xBRZ-class filter)
/// - `LanczosSharpen` — high-order resampling with gentle unsharp masking
/// - `Auto` — prefer external HD packs, falling back to algorithmic upscaling
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiUpscaleMethod {
    #[default]
    None,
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
}
