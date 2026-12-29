use serde::{Deserialize, Serialize};

use crate::fingerprint::Result;

/// Persistent user configuration stored in `settings.json` and shared across
/// `ogw-desktop`, `ogw-android`, `SceneRuntime`, `GlyphAtlas`, and `AudioOutputBackend`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UserSettings {
    pub schema_version: u32,
    /// Master output volume multiplier (`0.0..=1.0`).
    pub master_volume: f32,
    /// BGM / Music player volume multiplier (`0.0..=1.0`).
    pub bgm_volume: f32,
    /// Sound effects & UI SFX volume multiplier (`0.0..=1.0`).
    pub se_volume: f32,
    /// Character voice & cast commentary volume multiplier (`0.0..=1.0`).
    pub voice_volume: f32,
    /// Dialogue typewriter reveal speed in visible characters per second (`10.0..=240.0`).
    /// Values >= `220.0` act as instant text reveal.
    pub typewriter_chars_per_sec: f32,
    /// Delay after dialogue & voice complete before Auto mode advances (`0.2..=6.0` seconds).
    pub auto_advance_delay_secs: f32,
    /// When `true`, Skip mode skips BOTH already-read and unread dialogue lines.
    pub skip_unread: bool,
    /// Optional path to a user-supplied `.ttf` / `.otf` / `.ttc` font file for HiDPI text rendering.
    pub custom_font_path: Option<String>,
    /// When `true`, unlocks all CG Gallery items, BGM/commentary tracks, Movies, and Flowchart nodes for browsing.
    pub unlock_all_gallery: bool,
    /// When `true`, renders inline ruby / furigana annotations above dialogue text.
    pub show_ruby: bool,
    /// Dialogue text font size multiplier (`0.8..=1.4`).
    pub font_scale: f32,
    /// Dialogue box background opacity multiplier (`0.35..=1.0`).
    pub dialogue_box_opacity: f32,
    /// When `true`, shows a confirmation dialog before destructive actions (overwrite/delete/title/new game).
    pub confirm_destructive_actions: bool,
    /// Preferred fullscreen display mode (`ogw-desktop` window toggle).
    pub fullscreen: bool,
    /// When `false` (default), renders in-game menus, dialogue boxes, choices, and overlays
    /// using the game's original native UI textures and palette (Legacy mode).
    /// When `true`, uses OpenGuyzware's procedural HiDPI dark-slate Modern UI.
    pub modern_ui: bool,
    /// Preferred Japanese font style for dialogue & UI typography.
    #[serde(default)]
    pub font_style: ogw_gfx::FontStylePreference,
    /// When `true` (default), applies pure-Rust 2× LanczosSharpen upscaling to PSP-resolution
    /// Legacy UI textures (skipping already-HD `>= 1024px` plates).
    /// Retained for backward compatibility with older `settings.json` files when
    /// `ui_upscale_method` is omitted.
    #[serde(default = "default_true")]
    pub recomp_ui_upscale: bool,
    /// Preferred Legacy UI texture upscaling method (`None` inherits from `recomp_ui_upscale`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ui_upscale_method: Option<ogw_gfx::UiUpscaleMethod>,
    /// Target integer upscale factor (`1..=4`, default `2`) for algorithmic Legacy UI upscaling.
    #[serde(default = "default_ui_upscale_scale")]
    pub ui_upscale_scale: u8,
    /// When `true` (default), allows loading loose HD UI replacement packs from override dirs.
    #[serde(default = "default_true")]
    pub allow_loose_hd_packs: bool,
    /// Real-time GPU scene sharpening / upscaling filter (`Off`, `Cas`, `AnimeCrisp`).
    #[serde(default)]
    pub scene_upscale_filter: ogw_gfx::SceneUpscaleFilter,
    /// Real-time GPU scene sharpening strength (`0.0..=1.0`, default `0.5`).
    #[serde(default = "default_scene_upscale_strength")]
    pub scene_upscale_strength: f32,
}

fn default_true() -> bool {
    true
}

fn default_ui_upscale_scale() -> u8 {
    2
}

fn default_scene_upscale_strength() -> f32 {
    0.5
}

impl Default for UserSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            master_volume: 0.85,
            bgm_volume: 0.80,
            se_volume: 0.90,
            voice_volume: 1.00,
            typewriter_chars_per_sec: 48.0,
            auto_advance_delay_secs: 1.2,
            skip_unread: false,
            custom_font_path: None,
            unlock_all_gallery: false,
            show_ruby: true,
            font_scale: 1.0,
            dialogue_box_opacity: 1.0,
            confirm_destructive_actions: true,
            fullscreen: false,
            modern_ui: false,
            font_style: ogw_gfx::FontStylePreference::VnRounded,
            recomp_ui_upscale: true,
            ui_upscale_method: None,
            ui_upscale_scale: 2,
            allow_loose_hd_packs: true,
            scene_upscale_filter: ogw_gfx::SceneUpscaleFilter::Off,
            scene_upscale_strength: 0.5,
        }
    }
}

impl UserSettings {
    /// Clamps numeric fields to safe ranges and normalizes empty font paths to `None`.
    pub fn sanitized(mut self) -> Self {
        self.schema_version = 1;
        self.master_volume = clamp_finite(self.master_volume, 0.0, 1.0, 0.85);
        self.bgm_volume = clamp_finite(self.bgm_volume, 0.0, 1.0, 0.80);
        self.se_volume = clamp_finite(self.se_volume, 0.0, 1.0, 0.90);
        self.voice_volume = clamp_finite(self.voice_volume, 0.0, 1.0, 1.00);
        self.typewriter_chars_per_sec =
            clamp_finite(self.typewriter_chars_per_sec, 10.0, 240.0, 48.0);
        self.auto_advance_delay_secs = clamp_finite(self.auto_advance_delay_secs, 0.2, 6.0, 1.2);
        self.font_scale = clamp_finite(self.font_scale, 0.8, 1.4, 1.0);
        self.dialogue_box_opacity = clamp_finite(self.dialogue_box_opacity, 0.35, 1.0, 1.0);
        self.ui_upscale_scale = self.ui_upscale_scale.clamp(1, 4);
        self.scene_upscale_strength = clamp_finite(self.scene_upscale_strength, 0.0, 1.0, 0.5);
        if let Some(ref p) = self.custom_font_path {
            if p.trim().is_empty() {
                self.custom_font_path = None;
            }
        }
        self
    }

    /// Resolves the active Legacy UI texture upscale method, honoring legacy `recomp_ui_upscale`
    /// when `ui_upscale_method` is omitted from older `settings.json` files.
    pub fn effective_ui_upscale_method(&self) -> ogw_gfx::UiUpscaleMethod {
        self.ui_upscale_method.unwrap_or(if self.recomp_ui_upscale {
            ogw_gfx::UiUpscaleMethod::Auto
        } else {
            ogw_gfx::UiUpscaleMethod::None
        })
    }

    /// Builds a sanitized [`ogw_gfx::UiUpscaleConfig`] from the persisted user settings.
    pub fn ui_upscale_config(&self) -> ogw_gfx::UiUpscaleConfig {
        let method = self.effective_ui_upscale_method();
        ogw_gfx::UiUpscaleConfig {
            enabled: method != ogw_gfx::UiUpscaleMethod::None,
            target_scale: self.ui_upscale_scale,
            method,
            allow_loose_hd_packs: self.allow_loose_hd_packs,
        }
        .sanitized()
    }

    /// Sets the explicit UI upscale method and keeps legacy `recomp_ui_upscale` in sync.
    pub fn set_ui_upscale_method(&mut self, method: ogw_gfx::UiUpscaleMethod) {
        self.ui_upscale_method = Some(method);
        self.recomp_ui_upscale = method != ogw_gfx::UiUpscaleMethod::None;
    }

    /// Resolves the active in-game UI rendering mode (`Legacy` by default when `modern_ui` is `false`).
    pub fn ui_theme_mode(&self) -> ogw_gfx::UiThemeMode {
        if self.modern_ui {
            ogw_gfx::UiThemeMode::Modern
        } else {
            ogw_gfx::UiThemeMode::Legacy
        }
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(&self.clone().sanitized())?)
    }

    pub fn from_json(json: &str) -> Result<Self> {
        let parsed: Self = serde_json::from_str(json)?;
        Ok(parsed.sanitized())
    }
}

fn clamp_finite(v: f32, min: f32, max: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v.clamp(min, max)
    } else {
        fallback
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_settings_roundtrip_and_sanitization() {
        let s = UserSettings {
            master_volume: 1.5,
            bgm_volume: -0.2,
            se_volume: 0.65,
            voice_volume: 0.9,
            typewriter_chars_per_sec: 90.0,
            auto_advance_delay_secs: 2.5,
            skip_unread: true,
            custom_font_path: Some("/fonts/MyFont.ttf".into()),
            unlock_all_gallery: true,
            show_ruby: false,
            font_scale: 2.5,
            dialogue_box_opacity: 0.1,
            confirm_destructive_actions: false,
            fullscreen: true,
            modern_ui: true,
            font_style: ogw_gfx::FontStylePreference::Mincho,
            recomp_ui_upscale: false,
            ..Default::default()
        };
        let json = s.to_json().unwrap();
        let loaded = UserSettings::from_json(&json).unwrap();
        assert_eq!(loaded.master_volume, 1.0);
        assert_eq!(loaded.bgm_volume, 0.0);
        assert!((loaded.se_volume - 0.65).abs() < 1e-5);
        assert!((loaded.voice_volume - 0.9).abs() < 1e-5);
        assert_eq!(loaded.typewriter_chars_per_sec, 90.0);
        assert_eq!(loaded.auto_advance_delay_secs, 2.5);
        assert!(loaded.skip_unread);
        assert_eq!(
            loaded.custom_font_path.as_deref(),
            Some("/fonts/MyFont.ttf")
        );
        assert!(loaded.unlock_all_gallery);
        assert!(!loaded.show_ruby);
        assert!((loaded.font_scale - 1.4).abs() < 1e-5);
        assert!((loaded.dialogue_box_opacity - 0.35).abs() < 1e-5);
        assert!(!loaded.confirm_destructive_actions);
        assert!(loaded.fullscreen);
        assert!(loaded.modern_ui);
        assert_eq!(loaded.font_style, ogw_gfx::FontStylePreference::Mincho);
        assert!(!loaded.recomp_ui_upscale);
        assert_eq!(loaded.ui_theme_mode(), ogw_gfx::UiThemeMode::Modern);

        // Partial JSON uses sane defaults for missing fields
        let partial = UserSettings::from_json(r#"{"skip_unread": true}"#).unwrap();
        assert!(partial.skip_unread);
        assert!((partial.master_volume - 0.85).abs() < 1e-5);
        assert_eq!(partial.custom_font_path, None);
        assert!(partial.show_ruby);
        assert!((partial.font_scale - 1.0).abs() < 1e-5);
        assert!((partial.dialogue_box_opacity - 1.0).abs() < 1e-5);
        assert!(partial.confirm_destructive_actions);
        assert!(!partial.fullscreen);
        assert!(!partial.modern_ui);
        assert_eq!(partial.font_style, ogw_gfx::FontStylePreference::VnRounded);
        assert!(partial.recomp_ui_upscale);
        assert_eq!(partial.ui_theme_mode(), ogw_gfx::UiThemeMode::Legacy);
        assert!(!UserSettings::default().modern_ui);
        assert_eq!(
            UserSettings::default().font_style,
            ogw_gfx::FontStylePreference::VnRounded
        );
        assert!(UserSettings::default().recomp_ui_upscale);
        assert_eq!(
            UserSettings::default().ui_theme_mode(),
            ogw_gfx::UiThemeMode::Legacy
        );
    }

    #[test]
    fn ui_upscale_settings_backward_compat_and_sanitization() {
        use ogw_gfx::UiUpscaleMethod;

        // Legacy false -> None / disabled
        let legacy_off = UserSettings::from_json(r#"{"recomp_ui_upscale": false}"#).unwrap();
        assert_eq!(legacy_off.ui_upscale_method, None);
        assert_eq!(
            legacy_off.effective_ui_upscale_method(),
            UiUpscaleMethod::None
        );
        assert!(!legacy_off.ui_upscale_config().enabled);
        assert_eq!(legacy_off.ui_upscale_config().target_scale, 2);
        assert!(legacy_off.ui_upscale_config().allow_loose_hd_packs);

        // Legacy true or empty JSON -> Auto / 2x / allow_loose_hd_packs: true
        for raw in [r#"{"recomp_ui_upscale": true}"#, "{}"] {
            let legacy_on = UserSettings::from_json(raw).unwrap();
            assert_eq!(
                legacy_on.effective_ui_upscale_method(),
                UiUpscaleMethod::Auto
            );
            let cfg = legacy_on.ui_upscale_config();
            assert!(cfg.enabled);
            assert_eq!(cfg.method, UiUpscaleMethod::Auto);
            assert_eq!(cfg.target_scale, 2);
            assert!(cfg.allow_loose_hd_packs);
        }

        // Explicit fields round-trip and clamp ui_upscale_scale into 1..=4
        let explicit = UserSettings {
            ui_upscale_method: Some(UiUpscaleMethod::CrispAnime),
            ui_upscale_scale: 9,
            allow_loose_hd_packs: false,
            ..Default::default()
        };
        let loaded = UserSettings::from_json(&explicit.to_json().unwrap()).unwrap();
        assert_eq!(loaded.ui_upscale_method, Some(UiUpscaleMethod::CrispAnime));
        assert_eq!(loaded.ui_upscale_scale, 4);
        assert!(!loaded.allow_loose_hd_packs);
        let cfg = loaded.ui_upscale_config();
        assert!(cfg.enabled);
        assert_eq!(cfg.method, UiUpscaleMethod::CrispAnime);
        assert_eq!(cfg.target_scale, 4);
        assert!(!cfg.allow_loose_hd_packs);

        let low = UserSettings {
            ui_upscale_scale: 0,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(low.ui_upscale_scale, 1);

        let mut synced = UserSettings::default();
        synced.set_ui_upscale_method(UiUpscaleMethod::None);
        assert!(!synced.recomp_ui_upscale);
        assert_eq!(synced.ui_upscale_method, Some(UiUpscaleMethod::None));
        synced.set_ui_upscale_method(UiUpscaleMethod::ExternalHdPack);
        assert!(synced.recomp_ui_upscale);
        assert_eq!(
            synced.ui_upscale_method,
            Some(UiUpscaleMethod::ExternalHdPack)
        );

        // Verify serde snake_case round-trips for every UiUpscaleMethod variant.
        for (method, expected_json) in [
            (UiUpscaleMethod::None, "\"none\""),
            (UiUpscaleMethod::LanczosSharpen, "\"lanczos_sharpen\""),
            (UiUpscaleMethod::CrispAnime, "\"crisp_anime\""),
            (UiUpscaleMethod::ExternalHdPack, "\"external_hd_pack\""),
            (UiUpscaleMethod::Auto, "\"auto\""),
        ] {
            let encoded = serde_json::to_string(&method).unwrap();
            assert_eq!(encoded, expected_json);
            let decoded: UiUpscaleMethod = serde_json::from_str(&encoded).unwrap();
            assert_eq!(decoded, method);
        }
    }

    #[test]
    fn scene_upscale_settings_roundtrip_defaults_and_sanitization() {
        use ogw_gfx::SceneUpscaleFilter;

        // Older partial JSON falls back to Off / 0.5.
        let partial = UserSettings::from_json(r#"{"master_volume": 0.5}"#).unwrap();
        assert_eq!(partial.scene_upscale_filter, SceneUpscaleFilter::Off);
        assert!((partial.scene_upscale_strength - 0.5).abs() < 1e-5);

        // Full round-trip preserves filter and clamps strength.
        let high = UserSettings {
            scene_upscale_filter: SceneUpscaleFilter::AnimeCrisp,
            scene_upscale_strength: 1.8,
            ..Default::default()
        };
        let loaded_high = UserSettings::from_json(&high.to_json().unwrap()).unwrap();
        assert_eq!(
            loaded_high.scene_upscale_filter,
            SceneUpscaleFilter::AnimeCrisp
        );
        assert!((loaded_high.scene_upscale_strength - 1.0).abs() < 1e-5);

        let low = UserSettings {
            scene_upscale_filter: SceneUpscaleFilter::Cas,
            scene_upscale_strength: -0.4,
            ..Default::default()
        }
        .sanitized();
        assert_eq!(low.scene_upscale_filter, SceneUpscaleFilter::Cas);
        assert_eq!(low.scene_upscale_strength, 0.0);

        let nan = UserSettings {
            scene_upscale_strength: f32::NAN,
            ..Default::default()
        }
        .sanitized();
        assert!((nan.scene_upscale_strength - 0.5).abs() < 1e-5);
    }
}
