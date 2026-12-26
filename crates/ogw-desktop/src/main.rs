mod app;
mod audio_player;
mod diagnostics;
mod explorer;
mod explorer_ui;
mod gamepad;
mod input;
mod library_ui;
mod model;
mod patch_ui;
mod pmf_player;
mod ppsspp;
mod renderer;
mod reports_ui;
mod vn_mode;
mod vn_player;

use std::path::PathBuf;

use clap::Parser;
use winit::event_loop::{ControlFlow, EventLoop};

use crate::app::DesktopApp;
use crate::model::AssetCatalog;
pub(crate) use crate::vn_player::VnSession;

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

    #[command(flatten)]
    pub(crate) diagnostics: diagnostics::DiagnosticArgs,
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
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
