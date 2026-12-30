mod app;
mod audio_player;
mod companion;
mod diagnostics;
mod explorer;
mod explorer_ui;
mod gamepad;
mod input;
mod library_ui;
mod model;
mod patch_ui;
mod pmf_player;
mod renderer;
mod reports_ui;
mod save_manager_ui;
mod vn_mode;
mod vn_player;

use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use ogw_engine::VnPlayerCore;
use ogw_gfx::{SceneUpscaleFilter, UiUpscaleConfig, UiUpscaleMethod};
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::DesktopApp;
use crate::model::AssetCatalog;
pub(crate) use crate::vn_player::VnSession;

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum DesktopUiMode {
    Legacy,
    Modern,
}

impl DesktopUiMode {
    pub(crate) fn is_modern(self) -> bool {
        matches!(self, Self::Modern)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum DesktopUiUpscaleMethod {
    Off,
    Auto,
    Lanczos,
    CrispAnime,
    HdPack,
}

impl DesktopUiUpscaleMethod {
    pub(crate) fn to_engine(self) -> UiUpscaleMethod {
        match self {
            Self::Off => UiUpscaleMethod::None,
            Self::Auto => UiUpscaleMethod::Auto,
            Self::Lanczos => UiUpscaleMethod::LanczosSharpen,
            Self::CrispAnime => UiUpscaleMethod::CrispAnime,
            Self::HdPack => UiUpscaleMethod::ExternalHdPack,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub(crate) enum DesktopSceneSharpenFilter {
    Off,
    Cas,
    AnimeCrisp,
}

impl DesktopSceneSharpenFilter {
    pub(crate) fn to_gfx(self) -> SceneUpscaleFilter {
        match self {
            Self::Off => SceneUpscaleFilter::Off,
            Self::Cas => SceneUpscaleFilter::Cas,
            Self::AnimeCrisp => SceneUpscaleFilter::AnimeCrisp,
        }
    }
}

fn parse_finite_f32(raw: &str) -> Result<f32, String> {
    let value: f32 = raw
        .parse()
        .map_err(|_| format!("invalid floating-point value `{raw}`"))?;
    if !value.is_finite() {
        return Err(format!("value must be finite, got `{raw}`"));
    }
    Ok(value)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct UiLaunchOverrides {
    pub(crate) ui_mode: Option<DesktopUiMode>,
    pub(crate) ui_upscale: Option<DesktopUiUpscaleMethod>,
    pub(crate) ui_upscale_scale: Option<u8>,
    pub(crate) no_loose_hd_packs: bool,
    pub(crate) scene_sharpen: Option<SceneUpscaleFilter>,
    pub(crate) scene_sharpen_strength: Option<f32>,
}

impl UiLaunchOverrides {
    pub(crate) fn from_args(args: &Args) -> Self {
        Self {
            ui_mode: args.ui_mode,
            ui_upscale: args.ui_upscale,
            ui_upscale_scale: args.ui_upscale_scale,
            no_loose_hd_packs: args.no_loose_hd_packs,
            scene_sharpen: args.scene_sharpen.map(DesktopSceneSharpenFilter::to_gfx),
            scene_sharpen_strength: args.scene_sharpen_strength,
        }
    }

    pub(crate) fn has_upscale_override(self) -> bool {
        self.ui_upscale.is_some() || self.ui_upscale_scale.is_some() || self.no_loose_hd_packs
    }

    pub(crate) fn resolve_upscale_config(self, base: UiUpscaleConfig) -> Option<UiUpscaleConfig> {
        if !self.has_upscale_override() {
            return None;
        }
        let mut cfg = base;
        if let Some(method) = self.ui_upscale {
            cfg.method = method.to_engine();
        }
        if let Some(scale) = self.ui_upscale_scale {
            cfg.target_scale = scale;
        }
        if self.no_loose_hd_packs {
            cfg.allow_loose_hd_packs = false;
        }
        cfg.enabled = cfg.method != UiUpscaleMethod::None;
        Some(cfg.sanitized())
    }

    pub(crate) fn resolve_scene_upscale(
        self,
        base_filter: SceneUpscaleFilter,
        base_strength: f32,
    ) -> Option<(SceneUpscaleFilter, f32)> {
        if self.scene_sharpen.is_none() && self.scene_sharpen_strength.is_none() {
            return None;
        }
        let filter = self.scene_sharpen.unwrap_or(base_filter);
        let raw_strength = self.scene_sharpen_strength.unwrap_or(base_strength);
        let strength = if raw_strength.is_finite() {
            raw_strength.clamp(0.0, 1.0)
        } else {
            0.5
        };
        Some((filter, strength))
    }

    pub(crate) fn apply_to(self, core: &mut VnPlayerCore) {
        if let Some(mode) = self.ui_mode {
            core.settings.modern_ui = mode.is_modern();
        }
        if let Some(cfg) = self.resolve_upscale_config(core.ui_upscale_config()) {
            core.apply_ui_upscale_config(cfg, false);
        }
        if let Some((filter, strength)) =
            self.resolve_scene_upscale(core.scene_upscale_filter(), core.scene_upscale_strength())
        {
            core.apply_scene_upscale_settings(filter, strength, false);
        }
    }
}

#[derive(Parser)]
#[command(
    name = "ogw-desktop",
    version,
    about = "OpenGuyzware cross-platform wgpu + winit Visual Novel player, Game Library launcher, & UMD asset explorer"
)]
pub(crate) struct Args {
    /// Optional path to a PSP UMD .iso file or extracted UMD directory (omit to open the native Game Library Launcher)
    pub(crate) path: Option<PathBuf>,

    /// Optional path to Disc 2 .iso or extracted UMD directory for seamless multi-disc switching
    #[arg(long = "disc2")]
    pub(crate) disc2: Option<PathBuf>,

    /// Launch directly in playable Visual Novel mode instead of Asset Explorer
    #[arg(long)]
    pub(crate) play: bool,

    /// Optional starting script stem, filename, or numeric script_id for playable mode (e.g. 1, AKYO_0000A, _0000ESS1)
    #[arg(long)]
    pub(crate) script: Option<String>,

    /// Optional local directory for JSON save-state slots & shared system.json (defaults to platform user data dir)
    #[arg(long = "save-dir")]
    pub(crate) save_dir: Option<PathBuf>,

    /// Optional loose-file mod/translation override directory (can be passed multiple times)
    #[arg(long = "override-dir")]
    pub(crate) override_dirs: Vec<PathBuf>,

    /// Optional custom .ttf / .otf / .ttc font file for HiDPI dialogue & UI rendering
    #[arg(long = "font")]
    pub(crate) font: Option<PathBuf>,

    /// Launch override for in-game UI mode (does not overwrite persisted settings.json)
    #[arg(long = "ui-mode", value_enum)]
    pub(crate) ui_mode: Option<DesktopUiMode>,

    /// Launch override for Legacy UI texture upscaling method (does not overwrite settings.json)
    #[arg(long = "ui-upscale", value_enum)]
    pub(crate) ui_upscale: Option<DesktopUiUpscaleMethod>,

    /// Launch override for Legacy UI texture upscale factor (1..=4; does not overwrite settings.json)
    #[arg(long = "ui-upscale-scale", value_parser = clap::value_parser!(u8).range(1..=4))]
    pub(crate) ui_upscale_scale: Option<u8>,

    /// Disable loading loose HD UI replacement packs (ui_hd/) for this launch
    #[arg(long = "no-loose-hd-packs")]
    pub(crate) no_loose_hd_packs: bool,

    /// Launch override for GPU scene sharpening filter (does not overwrite settings.json)
    #[arg(long = "scene-sharpen", value_enum)]
    pub(crate) scene_sharpen: Option<DesktopSceneSharpenFilter>,

    /// Launch override for GPU scene sharpening strength (0.0..=1.0; does not overwrite settings.json)
    #[arg(long = "scene-sharpen-strength", value_parser = parse_finite_f32)]
    pub(crate) scene_sharpen_strength: Option<f32>,

    /// Enable seekmap CRC-32/MPEG-2 verification on archive reads
    #[arg(long)]
    pub(crate) verify_crc: bool,

    /// Connect to PPSSPP WebSocket debugger (HOST:PORT or PORT, e.g. 127.0.0.1:10256) and enable co-advance sync
    #[arg(long = "ppsspp")]
    pub(crate) ppsspp_addr: Option<String>,

    /// Optional path to PPSSPP executable
    #[arg(long = "ppsspp-bin")]
    pub(crate) ppsspp_bin: Option<PathBuf>,

    /// Launch PPSSPP alongside the game with --debugger=<port> and auto-connect
    #[arg(long = "launch-ppsspp")]
    pub(crate) launch_ppsspp: bool,

    /// Open companion panel with RPCS3 backend, attach to a running RPCS3 instance, and enable co-advance sync
    #[arg(long = "rpcs3")]
    pub(crate) rpcs3: bool,

    /// Launch RPCS3 alongside the game and enable co-advance sync
    #[arg(long = "launch-rpcs3")]
    pub(crate) launch_rpcs3: bool,

    /// Optional path to RPCS3 executable
    #[arg(long = "rpcs3-bin")]
    pub(crate) rpcs3_bin: Option<PathBuf>,

    /// Open companion panel with Vita3K backend, attach to a running Vita3K instance, and enable co-advance sync
    #[arg(long = "vita3k")]
    pub(crate) vita3k: bool,

    /// Launch Vita3K alongside the game and enable co-advance sync
    #[arg(long = "launch-vita3k")]
    pub(crate) launch_vita3k: bool,

    /// Optional path to Vita3K executable
    #[arg(long = "vita3k-bin")]
    pub(crate) vita3k_bin: Option<PathBuf>,

    #[command(flatten)]
    pub(crate) diagnostics: diagnostics::DiagnosticArgs,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    let ui_overrides = UiLaunchOverrides::from_args(&args);
    let (catalog, vn) = if let Some(ref path) = args.path {
        if args.play {
            let vn = VnSession::open(
                path,
                args.disc2.as_ref(),
                &args.override_dirs,
                args.verify_crc,
                args.script.as_deref(),
                args.save_dir.as_ref(),
                args.font.as_deref(),
                ui_overrides,
                &args.diagnostics,
            )?;
            (None, Some(vn))
        } else {
            let cat = AssetCatalog::open(path.clone(), &args.override_dirs, args.verify_crc)?;
            (Some(cat), None)
        }
    } else {
        (None, None)
    };

    let event_loop = EventLoop::new()?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = DesktopApp::new(args, catalog, vn);
    event_loop.run_app(&mut app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_ui_launch_override_flags_and_validates_scale() {
        let defaults = Args::try_parse_from(["ogw-desktop"]).unwrap();
        let default_ov = UiLaunchOverrides::from_args(&defaults);
        assert_eq!(default_ov, UiLaunchOverrides::default());
        assert_eq!(
            default_ov.resolve_upscale_config(UiUpscaleConfig::default()),
            None
        );

        let modern = Args::try_parse_from(["ogw-desktop", "--ui-mode", "modern"]).unwrap();
        assert_eq!(modern.ui_mode, Some(DesktopUiMode::Modern));
        assert!(modern.ui_mode.unwrap().is_modern());

        let legacy = Args::try_parse_from(["ogw-desktop", "--ui-mode", "legacy"]).unwrap();
        assert_eq!(legacy.ui_mode, Some(DesktopUiMode::Legacy));
        assert!(!legacy.ui_mode.unwrap().is_modern());

        for (flag_val, expected) in [
            ("off", UiUpscaleMethod::None),
            ("auto", UiUpscaleMethod::Auto),
            ("lanczos", UiUpscaleMethod::LanczosSharpen),
            ("crisp-anime", UiUpscaleMethod::CrispAnime),
            ("hd-pack", UiUpscaleMethod::ExternalHdPack),
        ] {
            let parsed = Args::try_parse_from([
                "ogw-desktop",
                "--ui-upscale",
                flag_val,
                "--ui-upscale-scale",
                "3",
            ])
            .unwrap();
            assert_eq!(parsed.ui_upscale.unwrap().to_engine(), expected);
            assert_eq!(parsed.ui_upscale_scale, Some(3));
        }

        assert!(Args::try_parse_from(["ogw-desktop", "--ui-upscale-scale", "0"]).is_err());
        assert!(Args::try_parse_from(["ogw-desktop", "--ui-upscale-scale", "5"]).is_err());
    }

    #[test]
    fn resolves_ui_upscale_overrides_without_clobbering_unspecified_fields() {
        let base = UiUpscaleConfig {
            enabled: true,
            target_scale: 2,
            method: UiUpscaleMethod::Auto,
            allow_loose_hd_packs: true,
        };

        let no_hd = Args::try_parse_from(["ogw-desktop", "--no-loose-hd-packs"]).unwrap();
        let resolved = UiLaunchOverrides::from_args(&no_hd)
            .resolve_upscale_config(base.clone())
            .unwrap();
        assert_eq!(
            resolved,
            UiUpscaleConfig {
                enabled: true,
                target_scale: 2,
                method: UiUpscaleMethod::Auto,
                allow_loose_hd_packs: false,
            }
        );

        let off = Args::try_parse_from(["ogw-desktop", "--ui-upscale", "off"]).unwrap();
        let resolved = UiLaunchOverrides::from_args(&off)
            .resolve_upscale_config(base.clone())
            .unwrap();
        assert!(!resolved.enabled);
        assert_eq!(resolved.method, UiUpscaleMethod::None);
        assert_eq!(resolved.target_scale, 2);
        assert!(resolved.allow_loose_hd_packs);

        let combined = Args::try_parse_from([
            "ogw-desktop",
            "--ui-upscale",
            "crisp-anime",
            "--ui-upscale-scale",
            "4",
            "--no-loose-hd-packs",
        ])
        .unwrap();
        let resolved = UiLaunchOverrides::from_args(&combined)
            .resolve_upscale_config(UiUpscaleConfig {
                enabled: false,
                target_scale: 2,
                method: UiUpscaleMethod::None,
                allow_loose_hd_packs: true,
            })
            .unwrap();
        assert_eq!(
            resolved,
            UiUpscaleConfig {
                enabled: true,
                target_scale: 4,
                method: UiUpscaleMethod::CrispAnime,
                allow_loose_hd_packs: false,
            }
        );
    }

    #[test]
    fn parses_scene_sharpen_flags_and_resolves_overrides() {
        let defaults = Args::try_parse_from(["ogw-desktop"]).unwrap();
        let default_ov = UiLaunchOverrides::from_args(&defaults);
        assert_eq!(default_ov.scene_sharpen, None);
        assert_eq!(default_ov.scene_sharpen_strength, None);
        assert_eq!(
            default_ov.resolve_scene_upscale(SceneUpscaleFilter::Cas, 0.4),
            None
        );

        for (flag_val, expected) in [
            ("off", SceneUpscaleFilter::Off),
            ("cas", SceneUpscaleFilter::Cas),
            ("anime-crisp", SceneUpscaleFilter::AnimeCrisp),
        ] {
            let parsed = Args::try_parse_from([
                "ogw-desktop",
                "--scene-sharpen",
                flag_val,
                "--scene-sharpen-strength",
                "0.75",
            ])
            .unwrap();
            let ov = UiLaunchOverrides::from_args(&parsed);
            assert_eq!(ov.scene_sharpen, Some(expected));
            assert_eq!(ov.scene_sharpen_strength, Some(0.75));
        }

        assert!(Args::try_parse_from(["ogw-desktop", "--scene-sharpen-strength", "NaN"]).is_err());
        assert!(Args::try_parse_from(["ogw-desktop", "--scene-sharpen-strength", "inf"]).is_err());

        let filter_only = Args::try_parse_from(["ogw-desktop", "--scene-sharpen", "cas"]).unwrap();
        assert_eq!(
            UiLaunchOverrides::from_args(&filter_only)
                .resolve_scene_upscale(SceneUpscaleFilter::Off, 0.35),
            Some((SceneUpscaleFilter::Cas, 0.35))
        );

        let strength_only =
            Args::try_parse_from(["ogw-desktop", "--scene-sharpen-strength", "1.4"]).unwrap();
        assert_eq!(
            UiLaunchOverrides::from_args(&strength_only)
                .resolve_scene_upscale(SceneUpscaleFilter::AnimeCrisp, 0.5),
            Some((SceneUpscaleFilter::AnimeCrisp, 1.0))
        );

        let non_finite_ov = UiLaunchOverrides {
            scene_sharpen_strength: Some(f32::NAN),
            ..Default::default()
        };
        assert_eq!(
            non_finite_ov.resolve_scene_upscale(SceneUpscaleFilter::Cas, 0.8),
            Some((SceneUpscaleFilter::Cas, 0.5))
        );

        let both = Args::try_parse_from([
            "ogw-desktop",
            "--scene-sharpen",
            "anime-crisp",
            "--scene-sharpen-strength",
            "0.65",
        ])
        .unwrap();
        assert_eq!(
            UiLaunchOverrides::from_args(&both).resolve_scene_upscale(SceneUpscaleFilter::Off, 0.2),
            Some((SceneUpscaleFilter::AnimeCrisp, 0.65))
        );
    }

    #[test]
    fn parses_companion_backend_flags() {
        let defaults = Args::try_parse_from(["ogw-desktop"]).unwrap();
        assert_eq!(defaults.ppsspp_addr, None);
        assert!(!defaults.launch_ppsspp);
        assert_eq!(defaults.ppsspp_bin, None);
        assert!(!defaults.rpcs3);
        assert!(!defaults.launch_rpcs3);
        assert_eq!(defaults.rpcs3_bin, None);
        assert!(!defaults.vita3k);
        assert!(!defaults.launch_vita3k);
        assert_eq!(defaults.vita3k_bin, None);

        let ppsspp = Args::try_parse_from([
            "ogw-desktop",
            "--ppsspp",
            "127.0.0.1:10256",
            "--launch-ppsspp",
            "--ppsspp-bin",
            "/usr/local/bin/ppsspp",
        ])
        .unwrap();
        assert_eq!(ppsspp.ppsspp_addr.as_deref(), Some("127.0.0.1:10256"));
        assert!(ppsspp.launch_ppsspp);
        assert_eq!(
            ppsspp.ppsspp_bin,
            Some(PathBuf::from("/usr/local/bin/ppsspp"))
        );

        let rpcs3 = Args::try_parse_from([
            "ogw-desktop",
            "--rpcs3",
            "--launch-rpcs3",
            "--rpcs3-bin",
            "/usr/local/bin/rpcs3",
        ])
        .unwrap();
        assert!(rpcs3.rpcs3);
        assert!(rpcs3.launch_rpcs3);
        assert_eq!(rpcs3.rpcs3_bin, Some(PathBuf::from("/usr/local/bin/rpcs3")));

        let vita3k = Args::try_parse_from([
            "ogw-desktop",
            "--vita3k",
            "--launch-vita3k",
            "--vita3k-bin",
            "/usr/local/bin/Vita3K",
        ])
        .unwrap();
        assert!(vita3k.vita3k);
        assert!(vita3k.launch_vita3k);
        assert_eq!(
            vita3k.vita3k_bin,
            Some(PathBuf::from("/usr/local/bin/Vita3K"))
        );
    }
}
