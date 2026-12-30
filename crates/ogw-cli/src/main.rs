mod audit_cmd;
mod capture_cmd;
mod diagnose_cmd;
mod inspect_cmd;
mod library_cmd;
mod patch_cmd;
mod review_cmd;
mod save_cmd;
mod texture_cmd;
mod translation_cmd;
mod verify_assets_cmd;
mod verify_cmd;
mod verify_fix_cmd;
mod verify_scripts_cmd;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ogw_engine::{DiagnosticConfig, DiagnosticSeverity, SceneRuntime};
use ogw_vfs::MountedVfs;

use crate::diagnose_cmd::{cmd_diagnose, cmd_multi_disc_smoke, cmd_scene_smoke};
use crate::inspect_cmd::{
    cmd_audio_to_wav, cmd_disasm, cmd_fingerprint, cmd_gim_to_png, cmd_gpda_list, cmd_info,
    cmd_pmf_info, cmd_seekmap,
};
use crate::library_cmd::cmd_scan_library;
use crate::patch_cmd::{cmd_inspect_patch, cmd_install_patch};
use crate::translation_cmd::{cmd_dump_translations, cmd_verify_translations};
use crate::verify_assets_cmd::{cmd_verify_live2d, cmd_verify_motionportrait};
use crate::verify_cmd::cmd_verify;
use crate::verify_scripts_cmd::cmd_verify_scripts;

#[derive(Parser)]
#[command(
    name = "ogw-cli",
    version,
    about = "OpenGuyzware reverse-engineering inspector, verifier, and fingerprinting tool"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Inspect a PSP UMD or PS3 disc ISO or extracted game directory
    Info {
        /// Path to a .iso file or extracted PSP/PS3 game directory
        path: PathBuf,
    },
    /// Parse seekmap.dat / seekmap/res.map.gz and show containers + extension histogram
    Seekmap {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
        /// Print individual seekmap entries (up to --limit)
        #[arg(long)]
        tree: bool,
        /// Maximum entries to print when --tree is set
        #[arg(long, default_value_t = 50)]
        limit: usize,
    },
    /// List entries inside a standalone GPDA/GPDA64BY archive (or first.dat/FIRST.DAT inside an ISO)
    GpdaList {
        /// Path to a GPDA .dat file or a PSP/PS3 .iso (when --first-dat is passed)
        path: PathBuf,
        /// Open PSP_GAME/USRDIR/first.dat or PS3_GAME/USRDIR/FIRST.DAT inside the given ISO/directory
        #[arg(long)]
        first_dat: bool,
        /// Recursively list nested GPDA archives
        #[arg(short, long)]
        recursive: bool,
    },
    /// Emit a clean, copyright-free JSON fingerprint for GitHub compatibility tracking
    Fingerprint {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
    },
    /// Decode a PSP GIM file (raw or gzipped) to PNG
    GimToPng {
        /// Input .gim or .gim.gz file
        input: PathBuf,
        /// Output .png path
        output: PathBuf,
    },
    /// Decode a CRI audio file (.adx / .ahx / .hca, or an entry from an .afs / .awb bank) to WAV
    AudioToWav {
        /// Input audio file (.adx, .ahx, .hca, .afs, or .awb), or a .iso when --bank is passed
        input: PathBuf,
        /// Output .wav file path
        output: PathBuf,
        /// Optional UMD path to an .afs or .awb bank inside an ISO/UMD folder (e.g. PSP_GAME/USRDIR/bgm.awb)
        #[arg(long)]
        bank: Option<String>,
        /// Entry index inside an .afs or .awb container (defaults to 0 when reading a bank)
        #[arg(long)]
        index: Option<usize>,
    },
    /// Inspect and demux a PSP .pmf (PSMF) or PS3 .usm (CRI Sofdec2/CRID) cutscene file (standalone or inside an ISO)
    PmfInfo {
        /// Path to a standalone .pmf/.usm file, or a .iso/game folder when --file is passed
        path: PathBuf,
        /// Optional disc path to a .pmf/.usm inside an ISO/game folder (e.g. PSP_GAME/USRDIR/OIP_OP.pmf or PS3_GAME/USRDIR/movie/op.usm)
        #[arg(long)]
        file: Option<String>,
        /// Scan full stream instead of stopping after 500 packets (PSMF) or header chunks (USM)
        #[arg(long)]
        full: bool,
    },
    /// Disassemble a compiled .obj script (and show companion voicepack summary) from an ISO or UMD directory
    Disasm {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
        /// Script stem, filename, or numeric script_id (e.g. STARTPOINT, AASTARTPOINT, AKYO_0000A, 0)
        #[arg(long)]
        script: String,
        /// Optional maximum number of instructions to print
        #[arg(long)]
        limit: Option<usize>,
    },
    /// Parse & verify 100% of text tables, .obj.gz scripts, companion voicepacks, zz1-3 cross-refs, and run a headless VM smoke test
    VerifyScripts {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
    },
    /// Parse and evaluate 100% of Live2D .moc models, .mtn motions, hit*.txt masks, .gim texture atlases, and OP 1500 script bindings
    VerifyLive2d {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
    },
    /// Parse and evaluate 100% of MotionPortrait manifests, .fskl, .fmdl, .fgeo2, .fmot, .aim, MP_*.dat bundles, .gim textures, and OP 8xx bindings
    VerifyMotionportrait {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
    },
    /// Step SceneRuntime headlessly, verifying real BG/CG/portrait GIMs, Live2D models/motions, CRI audio headers, VoicePack lip-sync, and Save/Load round-trip
    SceneSmoke(SceneArgs),
    /// Run the scene VM headlessly and summarize anomalies by severity and category
    Diagnose {
        #[command(flatten)]
        scene: SceneArgs,
        /// Write a full diagnostic report, including every warning and error
        #[arg(long)]
        json_out: Option<PathBuf>,
    },
    /// Automatically crawl one game or a folder of ROMs, capture screenshots, write a triage report, and optionally file deduplicated GitHub issues
    Audit(audit_cmd::AuditArgs),
    /// Capture live headless GPU PNG frames for the Title Screen and/or selected scripts
    CaptureFrames(capture_cmd::CaptureFramesArgs),
    /// File deduplicated GitHub issues (with optional screenshots) from a saved `ogw-cli audit` JSON report
    FileIssues(audit_cmd::FileIssuesArgs),
    /// Compare baseline and candidate PNG directories, emit diff overlays, diff-report.json, and review.html
    DiffFrames(review_cmd::DiffFramesArgs),
    /// Combine audit findings, visual diffs, and human flags into an offline review.html dashboard and fix-queue.md
    Review(review_cmd::ReviewArgs),
    /// Deterministically replay human flags and confirmed fixes, emit diffs, verify-fix-report.json, and review.html
    VerifyFix(verify_fix_cmd::VerifyFixArgs),
    /// Mount a multi-disc title (e.g. Oreimo Tsuzuku Disc 1 + Disc 2) and verify cross-disc hot-switching & shared system.json persistence
    MultiDiscSmoke {
        /// Path to Disc 1 .iso or extracted UMD directory
        disc1: PathBuf,
        /// Path to Disc 2 .iso or extracted UMD directory
        disc2: PathBuf,
        /// Maximum interactive scene yields to step per disc
        #[arg(long, default_value_t = 40)]
        steps: usize,
    },
    /// Export clean structured JSON translation templates (preserving ruby tags & insn indices) for every script on disc
    DumpTranslations {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
        /// Output directory (writes <out_dir>/<GAME_ID>/translations/<script_stem>.json)
        out_dir: PathBuf,
    },
    /// Validate loose-file JSON translation overrides for coverage, instruction indices, choice counts, and inline tag syntax
    VerifyTranslations {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
        /// Translation directory (<dir>, <dir>/translations, or <dir>/<GAME_ID>/translations)
        trans_dir: PathBuf,
    },
    /// Export UI skin slots and game textures to drop-in PNG files + _textures_manifest.json for HD texture packs
    DumpTextures {
        /// Path to a .iso file or extracted PSP/PS3 game directory
        path: PathBuf,
        /// Output directory (writes <out_dir>/<DISC_ID>/ui_hd/*.png, scene PNGs, and _textures_manifest.json)
        out_dir: PathBuf,
        /// Export only Legacy UI skin textures (<out_dir>/<DISC_ID>/ui_hd/<slot_id>.png)
        #[arg(long)]
        ui_only: bool,
        /// Optional case-insensitive substring filter for scene texture paths (e.g. image_bg, live2d)
        #[arg(long)]
        filter: Option<String>,
        /// Optional maximum number of scene texture entries to export
        #[arg(long)]
        limit: Option<usize>,
        /// Skip extra container passes (Gen 3.0 model/stage Phyre bundles, Gen 2.0b .funi, CPK sub-archives)
        #[arg(long)]
        skip_bundles: bool,
    },
    /// Inspect any downloaded community language patch (.zip, .xdelta, .patch, .ppf, .bps, .ups, .ips, .tar.gz, JSON, or folder)
    InspectPatch {
        /// Path to the community patch file, archive, or folder
        path: PathBuf,
    },
    /// Non-destructively install a downloaded community language patch into your library or a standalone overlay directory
    InstallPatch {
        /// Path to the community patch file, archive, or folder
        patch: PathBuf,
        /// Optional clean disc .iso or extracted UMD directory path(s) (omit to install into your OpenGuyzware library)
        #[arg(long = "disc")]
        discs: Vec<PathBuf>,
        /// Optional target directory for the managed non-destructive patch overlay & preserved credits
        #[arg(long = "out-dir")]
        out_dir: Option<PathBuf>,
        /// Optional explicit target series ID when installing into your library (e.g. ULJS-00186, NPJH-50568)
        #[arg(long = "series")]
        series: Option<String>,
    },
    /// Manage local OpenGuyzware saves, portable .ogwsave.zip bundles, and native emulator saves
    Save {
        #[command(subcommand)]
        action: save_cmd::SaveCommands,
    },
    /// Scan a directory of .iso / extracted UMD dumps, extract ICON0.PNG/PIC1.PNG cover art, and verify auto multi-disc pairing
    ScanLibrary {
        /// Directory (or single .iso / UMD folder) to scan
        dir: PathBuf,
        /// Optional output directory for library.json and covers/ (uses a temporary directory cleaned up afterward if omitted)
        #[arg(long)]
        out_dir: Option<PathBuf>,
    },
    /// Run non-destructive integrity verification across UMD, first.dat, seekmap, zz1-3, and GIMs
    Verify {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
        /// Also decode 100% of GIM textures, verify CRC32, check all audio/PMF headers, and run verify-scripts
        #[arg(long)]
        deep: bool,
    },
}

#[derive(clap::Args)]
pub(crate) struct SceneArgs {
    /// Path to a .iso file or extracted UMD directory
    path: PathBuf,
    /// Start at a script stem, filename or ID (default: entry and first story script)
    #[arg(long)]
    script: Option<String>,
    /// Maximum interactive yields per script
    #[arg(long, default_value_t = 120)]
    steps: usize,
    /// Append runtime diagnostics in JSON Lines format
    #[arg(long)]
    log_file: Option<PathBuf>,
    /// Trace VM instructions, variable writes and branches
    #[arg(long)]
    trace_vm: bool,
}

impl SceneArgs {
    pub(crate) fn open(
        &self,
        json_out: Option<&Path>,
    ) -> Result<SceneRuntime, Box<dyn std::error::Error>> {
        let mut config = DiagnosticConfig::from_env();
        if let Some(path) = &self.log_file {
            config.log_file = Some(path.clone());
        }
        if self.trace_vm {
            config.min_level = DiagnosticSeverity::Trace;
            config.trace_vm = true;
            config.stderr_mirror |= config.log_file.is_none();
        }
        config.jsonl_format |= config.log_file.is_some();
        config.validate_paths(std::slice::from_ref(&self.path), json_out)?;
        let mut vfs = MountedVfs::open(&self.path)?;
        vfs.set_verify_crc(true);
        let mut rt = SceneRuntime::open_with_diagnostics(vfs, self.script.as_deref(), config)?;
        rt.set_verify_audio_headers(true);
        check_log(&rt)?;
        Ok(rt)
    }
}

pub(crate) fn check_log(rt: &SceneRuntime) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(error) = rt.diagnostics().stream_error() {
        return Err(error.into());
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(code) => code,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Info { path } => cmd_info(path).map(|()| ExitCode::SUCCESS),
        Commands::Seekmap { path, tree, limit } => {
            cmd_seekmap(path, tree, limit).map(|()| ExitCode::SUCCESS)
        }
        Commands::GpdaList {
            path,
            first_dat,
            recursive,
        } => cmd_gpda_list(path, first_dat, recursive).map(|()| ExitCode::SUCCESS),
        Commands::Fingerprint { path } => cmd_fingerprint(path).map(|()| ExitCode::SUCCESS),
        Commands::GimToPng { input, output } => {
            cmd_gim_to_png(input, output).map(|()| ExitCode::SUCCESS)
        }
        Commands::AudioToWav {
            input,
            output,
            bank,
            index,
        } => cmd_audio_to_wav(input, output, bank, index).map(|()| ExitCode::SUCCESS),
        Commands::PmfInfo { path, file, full } => {
            cmd_pmf_info(path, file, full).map(|()| ExitCode::SUCCESS)
        }
        Commands::Disasm {
            path,
            script,
            limit,
        } => cmd_disasm(path, script, limit).map(|()| ExitCode::SUCCESS),
        Commands::VerifyScripts { path } => cmd_verify_scripts(path).map(|()| ExitCode::SUCCESS),
        Commands::VerifyLive2d { path } => cmd_verify_live2d(path).map(|()| ExitCode::SUCCESS),
        Commands::VerifyMotionportrait { path } => {
            cmd_verify_motionportrait(path).map(|()| ExitCode::SUCCESS)
        }
        Commands::SceneSmoke(scene) => cmd_scene_smoke(scene).map(|()| ExitCode::SUCCESS),
        Commands::Diagnose { scene, json_out } => {
            cmd_diagnose(scene, json_out).map(|()| ExitCode::SUCCESS)
        }
        Commands::Audit(audit) => audit_cmd::cmd_audit(audit).map(|()| ExitCode::SUCCESS),
        Commands::CaptureFrames(capture) => {
            capture_cmd::cmd_capture_frames(capture).map(|()| ExitCode::SUCCESS)
        }
        Commands::FileIssues(file_issues) => {
            audit_cmd::cmd_file_issues(file_issues).map(|()| ExitCode::SUCCESS)
        }
        Commands::DiffFrames(diff_frames) => review_cmd::cmd_diff_frames(diff_frames),
        Commands::Review(review) => review_cmd::cmd_review(review).map(|()| ExitCode::SUCCESS),
        Commands::VerifyFix(verify_fix) => verify_fix_cmd::cmd_verify_fix(verify_fix),
        Commands::MultiDiscSmoke {
            disc1,
            disc2,
            steps,
        } => cmd_multi_disc_smoke(disc1, disc2, steps).map(|()| ExitCode::SUCCESS),
        Commands::DumpTranslations { path, out_dir } => {
            cmd_dump_translations(path, out_dir).map(|()| ExitCode::SUCCESS)
        }
        Commands::VerifyTranslations { path, trans_dir } => {
            cmd_verify_translations(path, trans_dir).map(|()| ExitCode::SUCCESS)
        }
        Commands::DumpTextures {
            path,
            out_dir,
            ui_only,
            filter,
            limit,
            skip_bundles,
        } => texture_cmd::cmd_dump_textures(path, out_dir, ui_only, filter, limit, skip_bundles)
            .map(|()| ExitCode::SUCCESS),
        Commands::InspectPatch { path } => cmd_inspect_patch(path).map(|()| ExitCode::SUCCESS),
        Commands::InstallPatch {
            patch,
            discs,
            out_dir,
            series,
        } => cmd_install_patch(patch, discs, out_dir, series).map(|()| ExitCode::SUCCESS),
        Commands::Save { action } => save_cmd::cmd_save(action),
        Commands::ScanLibrary { dir, out_dir } => {
            cmd_scan_library(dir, out_dir).map(|()| ExitCode::SUCCESS)
        }
        Commands::Verify { path, deep } => cmd_verify(path, deep).map(|()| ExitCode::SUCCESS),
    }
}

#[cfg(test)]
mod diagnostic_tests {
    use ogw_engine::DiagnosticCategory;
    use ogw_vfs::{GpdaArchive, UmdSource};
    use ogw_video::{is_usm, USM_CHUNK_HEADER_SIZE};

    use super::*;
    use crate::diagnose_cmd::issue_summary;
    use crate::inspect_cmd::{inspect_movie_reader, read_first_dat_bytes};

    #[test]
    fn parses_shared_scene_flags_and_checks_output_paths_before_mounting() {
        let cli = Cli::try_parse_from([
            "ogw-cli",
            "diagnose",
            "game.iso",
            "--trace-vm",
            "--log-file",
            "events.jsonl",
            "--json-out",
            "report.json",
        ])
        .unwrap();
        let Commands::Diagnose { scene, json_out } = cli.command else {
            panic!()
        };
        assert!(scene.trace_vm);
        assert_eq!(scene.log_file.as_deref(), Some(Path::new("events.jsonl")));
        assert_eq!(scene.steps, 120);
        assert_eq!(json_out.as_deref(), Some(Path::new("report.json")));
        for (command, options) in [
            ("scene-smoke", &["--trace-vm", "--log-file", "game.iso"][..]),
            ("diagnose", &["--json-out", "game.iso"]),
            (
                "diagnose",
                &["--log-file", "events", "--json-out", "events"],
            ),
        ] {
            let args = ["ogw-cli", command, "game.iso"]
                .into_iter()
                .chain(options.iter().copied());
            let err = run(Cli::try_parse_from(args).unwrap()).unwrap_err();
            assert_eq!(
                err.downcast_ref::<std::io::Error>().unwrap().kind(),
                std::io::ErrorKind::InvalidInput
            );
        }
    }

    #[test]
    fn groups_by_severity_category_and_code_with_examples() {
        let mut diagnostics = ogw_engine::RuntimeDiagnostics::default();
        for _ in 0..2 {
            diagnostics.emit(
                DiagnosticSeverity::Warn,
                DiagnosticCategory::Audio,
                "missing_asset",
                "voice #9",
            );
        }
        diagnostics.emit(
            DiagnosticSeverity::Error,
            DiagnosticCategory::Vm,
            "invalid_target",
            "bad jump",
        );
        let report = issue_summary(diagnostics.warnings_and_errors().as_slices().0);
        assert!(report.starts_with("[Error / Vm] 1"));
        assert!(report.contains("[Warn / Audio] 2"));
        assert!(report.contains("2 × missing_asset"));
        assert!(report.contains("voice #9"));
        assert!(report.contains("bad jump"));
    }

    #[test]
    fn reads_ps3_first_dat_and_dispatches_usm_header_check() {
        let tmp = std::env::temp_dir().join(format!(
            "ogw_cli_ps3_first_dat_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let usrdir = tmp.join("PS3_GAME").join("USRDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        let sentinel = ogw_vfs::build_synthetic_gpda64(&[("hello.bin", b"ok", 0)]);
        std::fs::write(usrdir.join("FIRST.DAT"), &sentinel).unwrap();

        let mut umd = UmdSource::open(&tmp).unwrap();
        let loaded = read_first_dat_bytes(&mut umd).unwrap();
        assert_eq!(loaded, sentinel);
        let parsed = GpdaArchive::parse(&loaded).unwrap();
        assert!(parsed.is_64bit);
        assert_eq!(parsed.entries().len(), 1);

        let _ = std::fs::remove_dir_all(&tmp);

        // Verify 32-byte USM CRID magic check routes to UsmDemuxer (not PSMF)
        // and print_usm_report safely handles fps_den == 0.
        let mut fake_usm = vec![0u8; USM_CHUNK_HEADER_SIZE];
        fake_usm[0..4].copy_from_slice(b"CRID");
        assert!(is_usm(&fake_usm));
        assert!(!is_usm(&fake_usm[..4]));
        assert!(inspect_movie_reader("test.usm", std::io::Cursor::new(&fake_usm), false).is_ok());
    }
}
