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
    #[serde(default = "default_true")]
    pub recomp_ui_upscale: bool,
}

fn default_true() -> bool {
    true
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
        if let Some(ref p) = self.custom_font_path {
            if p.trim().is_empty() {
                self.custom_font_path = None;
            }
        }
        self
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
}
