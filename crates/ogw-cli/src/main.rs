mod audit_cmd;
mod capture_cmd;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use clap::{Parser, Subcommand};
use ogw_audio::{
    decode_audio, decode_yakusoku_voice_dat, inspect_audio, is_yakusoku_voice_dat,
    parse_yakusoku_voice_dat, AcbCueTable, AfsReader, AwbReader, VolEnvelope,
};
use ogw_engine::{
    dispatch_audio_cues, extract_translation_template, generate_fingerprint,
    infer_live2d_textures_for_model, load_disc_text_tables, lookup_known_game,
    mp_bundle_name_for_model_id, parse_haganai_flowmap_dat, resolve_translation_dir,
    verify_script_translation, DiagnosticCategory, DiagnosticConfig, DiagnosticEvent,
    DiagnosticSeverity, FlowchartGraph, GameLibrary, NullAudioBackend, RuntimeBlock, SaveManager,
    SceneAssetResolver, SceneRuntime, UiSfxKind, VfsScriptHost,
};
use ogw_gfx::{
    decode_gim, decode_phyre_mesh, decode_phyre_texture_as_gim, decode_png_rgba, decode_psp_tex,
    decode_tga_grayscale, is_phyre, is_phyre_mesh, BustUpBundle, FontGfAtlasSet, GfxError,
    PgfFontHeader, PkgSpriteSheet, SbdStrip, SupSprite, ToaruBitmapFont,
};
use ogw_live2d::{HitMask, LbdBundle, Live2dModelInstance, MocModel, MotionClip};
use ogw_motionportrait::{
    AimScene, Fgeo2Geometry, FmdlModel, FmotClip, FsklSkeleton, FuniArchive, FuniEntryKind,
    GmoFile, ItomFaceData, MotionPortraitInstance, MpEmotionTable, MpLayerList, RigManifest,
    UnionBindingTable,
};
use ogw_script::{
    Ano3dScript, AnoKeyTable, AnoMapTable, AnoMesTable, AnoScript, AnoUvTable, BtdTopicTable,
    HaganaiAlbumList, IrScript, ObjOperands, SsbScript, TmkMapData, ToaruAlbumTable,
    YakusokuMapTable, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{
    is_gzip, load_seekmap_from_first_dat, CpkArchive, EngineGeneration, FontGfArchive, GpdaArchive,
    MountedVfs, MultiDiscMount, TarArchive, TkmArchive, UmdData, UmdSource,
};
use ogw_video::{is_usm, PsmfDemuxer, UsmDemuxer, USM_CHUNK_HEADER_SIZE};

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
struct SceneArgs {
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
    fn open(&self, json_out: Option<&Path>) -> Result<SceneRuntime, Box<dyn std::error::Error>> {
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

fn check_log(rt: &SceneRuntime) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(error) = rt.diagnostics().stream_error() {
        return Err(error.into());
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli) {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), Box<dyn std::error::Error>> {
    match cli.command {
        Commands::Info { path } => cmd_info(path),
        Commands::Seekmap { path, tree, limit } => cmd_seekmap(path, tree, limit),
        Commands::GpdaList {
            path,
            first_dat,
            recursive,
        } => cmd_gpda_list(path, first_dat, recursive),
        Commands::Fingerprint { path } => cmd_fingerprint(path),
        Commands::GimToPng { input, output } => cmd_gim_to_png(input, output),
        Commands::AudioToWav {
            input,
            output,
            bank,
            index,
        } => cmd_audio_to_wav(input, output, bank, index),
        Commands::PmfInfo { path, file, full } => cmd_pmf_info(path, file, full),
        Commands::Disasm {
            path,
            script,
            limit,
        } => cmd_disasm(path, script, limit),
        Commands::VerifyScripts { path } => cmd_verify_scripts(path),
        Commands::VerifyLive2d { path } => cmd_verify_live2d(path),
        Commands::VerifyMotionportrait { path } => cmd_verify_motionportrait(path),
        Commands::SceneSmoke(scene) => cmd_scene_smoke(scene),
        Commands::Diagnose { scene, json_out } => cmd_diagnose(scene, json_out),
        Commands::Audit(audit) => audit_cmd::cmd_audit(audit),
        Commands::CaptureFrames(capture) => capture_cmd::cmd_capture_frames(capture),
        Commands::FileIssues(file_issues) => audit_cmd::cmd_file_issues(file_issues),
        Commands::MultiDiscSmoke {
            disc1,
            disc2,
            steps,
        } => cmd_multi_disc_smoke(disc1, disc2, steps),
        Commands::DumpTranslations { path, out_dir } => cmd_dump_translations(path, out_dir),
        Commands::VerifyTranslations { path, trans_dir } => {
            cmd_verify_translations(path, trans_dir)
        }
        Commands::ScanLibrary { dir, out_dir } => cmd_scan_library(dir, out_dir),
        Commands::Verify { path, deep } => cmd_verify(path, deep),
    }
}

fn cmd_scan_library(
    dir: PathBuf,
    out_dir: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let cleanup_tmp = out_dir.is_none();
    let root = match out_dir {
        Some(p) => p,
        None => std::env::temp_dir().join(format!(
            "ogw_cli_scan_lib_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        )),
    };

    let result: Result<(), Box<dyn std::error::Error>> = (|| {
        let lib_json_path = root.join("library.json");
        let cover_dir = root.join("covers");
        let mut lib = GameLibrary::load_or_default(&lib_json_path);
        let report = if dir.is_dir() && !ogw_vfs::is_extracted_umd_dir(&dir) {
            lib.scan_directory(&dir, Some(&cover_dir))
        } else {
            let mut r = ogw_engine::LibraryScanReport {
                scanned_candidates: 1,
                ..Default::default()
            };
            match lib.add_disc(&dir, Some(&cover_dir)) {
                Ok((_, extracted)) => {
                    r.added_or_updated_discs = 1;
                    if extracted {
                        r.covers_extracted = 1;
                    }
                    r.paired_games_count = lib.games.len();
                }
                Err(e) => r.errors.push(format!("{}: {e}", dir.display())),
            }
            r
        };

        lib.save(&lib_json_path)?;
        let reloaded = GameLibrary::load(&lib_json_path)?;

        println!("=== OpenGuyzware GameLibrary Scan ===");
        println!("Source           : {}", dir.display());
        println!("Candidates found : {}", report.scanned_candidates);
        println!("Discs imported   : {}", report.added_or_updated_discs);
        println!("Logical titles   : {}", reloaded.games.len());

        let mut decoded_icons = 0usize;
        let mut decoded_pics = 0usize;

        for entry in &reloaded.games {
            let icon_desc = match &entry.icon0_cache_path {
                Some(p) => {
                    let bytes = std::fs::read(p)?;
                    let img = decode_png_rgba(&bytes)?;
                    decoded_icons += 1;
                    format!("{}x{}", img.width, img.height)
                }
                None => "none".to_string(),
            };
            let pic_desc = match &entry.pic1_cache_path {
                Some(p) => {
                    let bytes = std::fs::read(p)?;
                    let img = decode_png_rgba(&bytes)?;
                    decoded_pics += 1;
                    format!("{}x{}", img.width, img.height)
                }
                None => "none".to_string(),
            };
            let disc_ids: Vec<String> = entry
                .discs
                .iter()
                .map(|d| format!("D{}:{}", d.disc_number, d.disc_id))
                .collect();
            println!(
                "  [{}] \"{}\" | Gen: {:?} | Discs ({}/{}): [{}] | ICON0: {} | PIC1: {}",
                entry.logical_series_id,
                entry.title,
                entry.generation,
                entry.discs.len(),
                entry.disc_total,
                disc_ids.join(", "),
                icon_desc,
                pic_desc
            );
        }

        if !report.errors.is_empty() {
            for e in &report.errors {
                eprintln!("  ERROR: {e}");
            }
            return Err(format!("library scan reported {} error(s)", report.errors.len()).into());
        }
        if reloaded.games.is_empty() {
            return Err("no PSP UMD games found during scan".into());
        }
        println!(
            "Summary          : {} logical cards, {} ICON0 covers decoded, {} PIC1 banners decoded, library.json round-trip OK",
            reloaded.games.len(),
            decoded_icons,
            decoded_pics
        );
        Ok(())
    })();

    if cleanup_tmp {
        let _ = std::fs::remove_dir_all(&root);
    }
    result
}

fn read_first_dat_bytes(umd: &mut UmdSource) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    for candidate in [
        "PSP_GAME/USRDIR/first.dat",
        "PS3_GAME/USRDIR/FIRST.DAT",
        "PS3_GAME/USRDIR/first.dat",
    ] {
        if umd.exists(candidate) {
            return Ok(umd.read_file(candidate)?);
        }
    }
    Err("entry not found: PSP_GAME/USRDIR/first.dat or PS3_GAME/USRDIR/FIRST.DAT".into())
}

fn cmd_info(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let features = vfs.features().clone();
    let game_root = vfs.game_root();
    let disc_id = vfs.disc_id().map(str::to_string);
    let param_sfo = vfs.read_param_sfo();
    let umd = vfs.umd_mut();

    let umd_data = umd
        .read_file("UMD_DATA.BIN")
        .ok()
        .and_then(|b| UmdData::parse(&b).ok());
    let has_ps3_sfb = umd.exists("PS3_DISC.SFB");

    println!(
        "=== OpenGuyzware {} Info ===",
        if features.is_ps3 { "PS3 Disc" } else { "UMD" }
    );
    println!("Game Root:          {game_root}");
    if let Some(u) = &umd_data {
        println!(
            "Disc ID (UMD_DATA): {} (ver {}, cat {})",
            u.disc_id, u.version, u.category
        );
    } else if has_ps3_sfb {
        println!(
            "Metadata File:      PS3_DISC.SFB (disc_id={})",
            disc_id.as_deref().unwrap_or("unknown")
        );
    }
    if let Some(id) = &disc_id {
        if let Some(known) = lookup_known_game(id) {
            println!("Catalog Match:      {} ({})", known.title, known.year);
        }
    }
    if let Some(sfo) = &param_sfo {
        if let Some(id) = sfo.disc_id() {
            println!("PARAM.SFO ID:       {id}");
        }
        if let Some(title) = sfo.title() {
            println!("PARAM.SFO Title:    {title}");
        }
        if let Some(ver) = sfo.disc_version() {
            println!("PARAM.SFO Version:  {ver}");
        }
        if let (Some(num), Some(tot)) = (sfo.disc_number(), sfo.disc_total()) {
            println!("Disc:               {num} / {tot}");
        }
    }
    println!("Engine Generation:  {:?}", features.generation);
    println!("Audio Middleware:   {:?}", features.audio_middleware);
    println!("Portrait Backend:   {:?}", features.portrait_backend);
    println!(
        "Movies:             pmf_count={}, usm_count={}",
        features.pmf_count, features.usm_count
    );
    if let Some(mod_name) = &features.eboot_module_name {
        println!("EBOOT Module:       {mod_name}");
    }
    if let Some(res) = &features.resource_archive_path {
        println!("Main Archive:       {res}");
    }
    println!(
        "Quirks:             trailing_spaces={}, extensionless_gpda={}, nested_seekmap={}, unsuffixed_gzip={}, loose_fs={}, mpb_v1={}, funi_union={}, saveicon_dat={}, gpda64={}, phyre={}",
        features.gpda_trailing_spaces,
        features.gpda_extensionless_containers,
        features.seekmap_nested_in_gpda,
        features.has_unsuffixed_gzip,
        features.is_loose_filesystem,
        features.has_mpb_v1,
        features.has_funi_union,
        features.has_saveicon_dat,
        features.has_gpda64,
        features.has_phyre_assets
    );

    let files = umd.list_files();
    println!("\nDisc Files ({}):", files.len());
    for f in &files {
        println!("  {:>12}  {}", f.size, f.path);
    }
    Ok(())
}

fn cmd_seekmap(path: PathBuf, tree: bool, limit: usize) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let first_bytes = read_first_dat_bytes(&mut umd)?;
    let first_gpda = GpdaArchive::parse(&first_bytes)?;
    let (map, nested) = load_seekmap_from_first_dat(&first_gpda)?;

    println!(
        "Seekmap root: {} ({} bytes, format={}, nested_gpda={})",
        map.root_name,
        map.root_size,
        if first_gpda.is_64bit {
            "GPDA64BY"
        } else {
            "GPDA"
        },
        nested
    );
    println!(
        "Total entries: {} ({} leaf files)",
        map.entries.len(),
        map.leaf_count()
    );
    println!("Top-level containers: {:?}", map.top_level_containers());
    println!("\nExtension Histogram:");
    let mut hist: Vec<_> = map.extension_histogram().into_iter().collect();
    hist.sort_by_key(|a| std::cmp::Reverse(a.1));
    for (ext, count) in hist {
        println!("  {:<12} {}", ext, count);
    }

    if tree {
        println!("\nEntries (showing up to {limit}):");
        for e in map.entries.iter().take(limit) {
            println!(
                "  {}{} (off=0x{:08x}, size={}, crc=0x{:08x})",
                "  ".repeat(e.depth),
                e.name,
                e.offset,
                e.size,
                e.crc32
            );
        }
    }
    Ok(())
}

fn cmd_gpda_list(
    path: PathBuf,
    first_dat: bool,
    recursive: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = if first_dat {
        let mut umd = UmdSource::open(&path)?;
        read_first_dat_bytes(&mut umd)?
    } else {
        std::fs::read(&path)?
    };
    print_gpda(&bytes, 0, recursive)?;
    Ok(())
}

fn print_gpda(
    bytes: &[u8],
    depth: usize,
    recursive: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let gpda = GpdaArchive::parse(bytes)?;
    let indent = "  ".repeat(depth);
    let label = if gpda.is_64bit { "GPDA64BY" } else { "GPDA" };
    println!(
        "{indent}{label} (total_size={}, entries={})",
        gpda.total_size,
        gpda.entries().len()
    );
    for (i, e) in gpda.entries().iter().enumerate() {
        let payload = gpda.entry_bytes(i)?;
        let kind = if GpdaArchive::is_gpda(payload) {
            if payload.len() >= 8 && &payload[0..8] == b"GPDA64BY" {
                "GPDA64"
            } else {
                "GPDA"
            }
        } else if is_gzip(payload) {
            "GZIP"
        } else {
            "RAW "
        };
        let space_flag = if e.raw_name.ends_with(' ') {
            " [trailing-space]"
        } else {
            ""
        };
        println!(
            "{indent}  [{i:03}] {kind:<6} off=0x{:08x} size={:>10}  {}{}",
            e.offset, e.size, e.name, space_flag
        );
        if recursive && GpdaArchive::is_gpda(payload) {
            print_gpda(payload, depth + 2, true)?;
        }
    }
    Ok(())
}

fn cmd_fingerprint(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let fp = generate_fingerprint(&mut umd)?;
    println!("{}", serde_json::to_string_pretty(&fp)?);
    Ok(())
}

fn cmd_gim_to_png(input: PathBuf, output: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let raw = std::fs::read(&input)?;
    let img = decode_gim(&raw)?;
    img.save_png(&output)?;
    println!(
        "Decoded {} -> {} ({}x{}, {:?}, swizzled={})",
        input.display(),
        output.display(),
        img.width,
        img.height,
        img.pixel_format,
        img.swizzled
    );
    Ok(())
}

fn cmd_audio_to_wav(
    input: PathBuf,
    output: PathBuf,
    bank: Option<String>,
    index: Option<usize>,
) -> Result<(), Box<dyn std::error::Error>> {
    let raw = if let Some(bank_path) = bank {
        let umd = UmdSource::open(&input)?;
        let reader = umd.open_file_reader(&bank_path)?;
        let idx = index.unwrap_or(0);
        if bank_path.to_ascii_lowercase().ends_with(".afs") {
            let mut afs = AfsReader::open(reader)?;
            afs.read_entry(idx)?
        } else {
            let mut awb = AwbReader::open(reader)?;
            awb.read_entry(idx)?
        }
    } else {
        let low = input
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_ascii_lowercase();
        if low == "afs" {
            let mut afs = AfsReader::open(std::fs::File::open(&input)?)?;
            afs.read_entry(index.unwrap_or(0))?
        } else if low == "awb" {
            let mut awb = AwbReader::open(std::fs::File::open(&input)?)?;
            awb.read_entry(index.unwrap_or(0))?
        } else {
            std::fs::read(&input)?
        }
    };

    let decoded = decode_audio(&raw)?;
    decoded.save_wav(&output)?;
    let env = decoded.rms_envelope(33.33);
    let peak_rms = env.iter().copied().fold(0.0f32, f32::max);
    println!(
        "Decoded {:?} -> {} ({} Hz, {} ch, {:.2}s, loop={:?}, peak_rms={:.3})",
        decoded.info.codec,
        output.display(),
        decoded.info.sample_rate,
        decoded.info.channels,
        decoded.info.duration_seconds(),
        decoded.info.loop_points,
        peak_rms
    );
    Ok(())
}

fn cmd_pmf_info(
    path: PathBuf,
    file: Option<String>,
    full: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(umd_path) = file {
        let umd = UmdSource::open(&path)?;
        let reader = umd.open_file_reader(&umd_path)?;
        inspect_movie_reader(&umd_path, reader, full)
    } else {
        let f = std::fs::File::open(&path)?;
        inspect_movie_reader(&path.display().to_string(), f, full)
    }
}

fn inspect_movie_reader<R: std::io::Read + std::io::Seek>(
    label: &str,
    mut reader: R,
    full: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut header = [0u8; USM_CHUNK_HEADER_SIZE];
    let n = reader.read(&mut header)?;
    reader.seek(std::io::SeekFrom::Start(0))?;
    if n == USM_CHUNK_HEADER_SIZE && is_usm(&header) {
        let mut demux = UsmDemuxer::open(reader)?;
        let info = demux.info().clone();
        print_usm_report(label, &info);
        if full {
            let mut total_chunks = 0usize;
            let mut video_chunks = 0usize;
            let mut audio_chunks = 0usize;
            let mut alpha_chunks = 0usize;
            while let Some(chunk) = demux.read_next_chunk()? {
                total_chunks += 1;
                if chunk.is_stream_payload() {
                    match chunk.kind {
                        ogw_video::UsmChunkKind::Video => video_chunks += 1,
                        ogw_video::UsmChunkKind::Audio => audio_chunks += 1,
                        ogw_video::UsmChunkKind::Alpha => alpha_chunks += 1,
                        _ => {}
                    }
                }
            }
            println!(
                "Demux (full stream): chunks={total_chunks}, video_payload={video_chunks}, audio_payload={audio_chunks}, alpha_payload={alpha_chunks}"
            );
        }
        Ok(())
    } else {
        let limit = if full { None } else { Some(500) };
        let mut demux = PsmfDemuxer::open(reader)?;
        let hdr = demux.header().clone();
        let stats = demux.scan_stats(limit)?;
        print_pmf_report(label, &hdr, &stats, full);
        Ok(())
    }
}

fn print_usm_report(label: &str, info: &ogw_video::UsmInfo) {
    let fps = if info.fps_den > 0 {
        f64::from(info.fps_num) / f64::from(info.fps_den)
    } else {
        0.0
    };
    println!("=== USM (Sofdec2/CRID) Info: {label} ===");
    println!(
        "Video:        {}x{} @ {:.3} fps ({}/{}, {} frames, codec={:?}, has_alpha={})",
        info.width,
        info.height,
        fps,
        info.fps_num,
        info.fps_den,
        info.total_frames,
        info.video_codec,
        info.has_alpha
    );
    if let Some(ref alp) = info.alpha_info {
        println!(
            "Alpha (@ALP): {}x{} @ {:.3} fps ({}/{}, {} frames, codec={:?}, alpha_type={}, color_space={}, ch={})",
            alp.width,
            alp.height,
            alp.fps(),
            alp.fps_num,
            alp.fps_den,
            alp.total_frames,
            alp.codec,
            alp.alpha_type,
            alp.color_space,
            alp.channel
        );
    }
    println!(
        "Audio:        {} ch @ {} Hz ({} samples, codec={:?})",
        info.audio_channels, info.audio_sample_rate, info.audio_total_samples, info.audio_codec
    );
    println!("Duration:     {:.2}s", info.duration_secs);
    if !info.filenames.is_empty() {
        println!("Streams:      {}", info.filenames.join(", "));
    }
}

fn print_pmf_report(
    label: &str,
    hdr: &ogw_video::PsmfHeader,
    stats: &ogw_video::PsmfDemuxStats,
    full: bool,
) {
    println!("=== PSMF Info: {label} ===");
    println!(
        "Version:      PSMF {} (stream_off=0x{:x}, stream_size={} bytes)",
        hdr.version, hdr.stream_offset, hdr.stream_size
    );
    println!(
        "Video:        {}x{} (H.264 / AVC)",
        hdr.video_width, hdr.video_height
    );
    println!(
        "Audio:        {} ch @ {} Hz (ATRAC3plus)",
        hdr.audio_channels, hdr.audio_sample_rate
    );
    println!(
        "Duration:     {:.2}s (start_pts={}, end_pts={})",
        hdr.duration_seconds(),
        hdr.start_pts,
        hdr.end_pts
    );
    let scope = if full {
        "full stream"
    } else {
        "first 500 packets"
    };
    println!(
        "Demux ({scope}): video_pkts={} ({} B, {} NALs, pts={:?}..{:?}), audio_pkts={} ({} B, {} AT3+ syncs, pts={:?}..{:?})",
        stats.video_packets,
        stats.video_bytes,
        stats.h264_nal_starts,
        stats.first_video_pts,
        stats.last_video_pts,
        stats.audio_packets,
        stats.audio_bytes,
        stats.atrac3plus_syncs,
        stats.first_audio_pts,
        stats.last_audio_pts
    );
}

fn cmd_verify(path: PathBuf, deep: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let features = vfs.features().clone();
    println!(
        "Verifying {:?} ({:?}{})...",
        path.file_name().unwrap_or_default(),
        features.generation,
        if deep { ", deep" } else { "" }
    );

    if features.is_loose_filesystem {
        return verify_loose_gen10_disc(&mut vfs, deep);
    }
    if features.generation == EngineGeneration::CpkAno {
        return verify_cpk_ano_disc(&mut vfs, deep);
    }
    if features.generation == EngineGeneration::CpkSsb {
        return verify_cpk_ssb_disc(&mut vfs, deep);
    }
    if features.generation == EngineGeneration::Gen3_0 {
        return verify_gen30_disc(&mut vfs, deep);
    }

    // 1. Verify first.dat GPDA + nested GPDAs
    let first_gpda = vfs.first_dat()?;
    println!(
        "  [OK] first.dat GPDA ({} top entries)",
        first_gpda.entries().len()
    );

    // 2. Verify seekmap bounds against main archive file size
    let (map, nested_sm) = load_seekmap_from_first_dat(&first_gpda)?;
    if let Some(res_path) = &features.resource_archive_path {
        let res_size = vfs.umd().find(res_path).map(|e| e.size).unwrap_or(0);
        let mut out_of_bounds = 0usize;
        for entry in &map.entries {
            if entry.offset.saturating_add(entry.size) > res_size {
                out_of_bounds += 1;
            }
        }
        if out_of_bounds > 0 {
            return Err(format!(
                "{out_of_bounds} seekmap entries exceed {res_path} size ({res_size})"
            )
            .into());
        }
        println!(
            "  [OK] seekmap ({} entries, nested={nested_sm}) all within {res_path} ({res_size} bytes)",
            map.entries.len()
        );
    }

    // 3. Verify zz1/zz2/zz3 tables + invariant against .obj.gz count
    let script_gpda = first_gpda.open_nested("script")?;
    let z1 = Zz1Table::parse(script_gpda.read_raw("zz1.tmp")?)?;
    let z2 = Zz2Table::parse(script_gpda.read_raw("zz2.tmp")?)?;
    let z3 = Zz3Table::parse(script_gpda.read_raw("zz3.tmp")?)?;
    let obj_count = map
        .extension_histogram()
        .get("obj.gz")
        .copied()
        .unwrap_or(0);
    if obj_count > 0 && z1.entries.len() != obj_count {
        return Err(format!(
            "zz1.tmp script count ({}) != seekmap .obj.gz count ({obj_count})",
            z1.entries.len()
        )
        .into());
    }
    println!(
        "  [OK] zz tables (zz1={}, zz2={}, zz3={}, matches {} .obj.gz scripts)",
        z1.entries.len(),
        z2.records.len(),
        z3.records.len(),
        obj_count
    );

    // 4. Decode EVERY GIM inside first.dat/logo and first.dat/image_sharing in memory
    let mut gim_ok = 0usize;
    for group in ["logo", "image_sharing"] {
        if let Ok(sub) = first_gpda.open_nested(group) {
            for (idx, e) in sub.entries().iter().enumerate() {
                let low = e.name.to_ascii_lowercase();
                if low.ends_with(".gim") || low.ends_with(".gim.gz") {
                    let payload = sub.entry_bytes(idx)?;
                    let img = decode_gim(payload)?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("decoded 0x0 GIM: {group}/{}", e.name).into());
                    }
                    gim_ok += 1;
                }
            }
        }
    }
    println!("  [OK] Decoded {gim_ok} resident GIM images from first.dat (100% pass)");

    if !deep {
        return Ok(());
    }

    // 5. Deep: Stream & decode 100% of .gim / .gim.gz in resource.dat / INSDIR/RES.DAT with CRC32
    // Content-sniffs each entry: standalone GIMs decode directly; GPDA-wrapped character sprite
    // bundles (e.g. `image_charactor/*.gim`) are opened recursively and every embedded GIM is decoded.
    vfs.set_verify_crc(true);
    let gim_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".gim") || low.ends_with(".gim.gz")
        })
        .cloned()
        .collect();
    let mut res_gim_ok = 0usize;
    let mut gpda_sprite_bundles = 0usize;
    let mut bustup_bundles = 0usize;
    for entry in &gim_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let decompressed = ogw_vfs::maybe_gunzip(&raw)?;
        if BustUpBundle::is_bustup_bundle(&decompressed) {
            let bundle = BustUpBundle::parse(&decompressed)
                .map_err(|err| format!("failed to parse bust-up bundle {}: {err}", entry.path))?;
            let base = bundle
                .decode_base()
                .map_err(|err| format!("failed to decode bust-up base {}: {err}", entry.path))?;
            if base.width == 0 || base.height == 0 {
                return Err(format!("decoded 0x0 bust-up base: {}", entry.path).into());
            }
            res_gim_ok += 1;
            for slot in bundle.non_empty_patch_slots() {
                if let Some(patch) = bundle.decode_patch(slot).map_err(|err| {
                    format!(
                        "failed to decode bust-up patch {}[#{slot}]: {err}",
                        entry.path
                    )
                })? {
                    if patch.width == 0 || patch.height == 0 {
                        return Err(
                            format!("decoded 0x0 bust-up patch: {}[#{slot}]", entry.path).into(),
                        );
                    }
                    res_gim_ok += 1;
                }
            }
            bustup_bundles += 1;
        } else if GpdaArchive::is_gpda(&decompressed) {
            let bundle = GpdaArchive::parse(&decompressed).map_err(|err| {
                format!("failed to parse GPDA sprite bundle {}: {err}", entry.path)
            })?;
            let mut decoded_any = false;
            for idx in 0..bundle.entries().len() {
                let sub_raw = bundle.entry_bytes(idx)?;
                let sub_dec = ogw_vfs::maybe_gunzip(sub_raw)?;
                if sub_dec.len() >= 11 && &sub_dec[0..11] == ogw_gfx::GIM_MAGIC {
                    let img = decode_gim(&sub_dec).map_err(|err| {
                        format!("failed to decode GIM inside {}[#{idx}]: {err}", entry.path)
                    })?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("decoded 0x0 GIM: {}[#{idx}]", entry.path).into());
                    }
                    res_gim_ok += 1;
                    decoded_any = true;
                }
            }
            if !decoded_any {
                return Err(format!("GPDA sprite bundle {} contained 0 GIMs", entry.path).into());
            }
            gpda_sprite_bundles += 1;
        } else {
            let img = decode_gim(&decompressed).map_err(|err| {
                format!(
                    "failed to decode GIM {} (off=0x{:x}, size={}): {err}",
                    entry.path, entry.offset, entry.size
                )
            })?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("decoded 0x0 GIM: {}", entry.path).into());
            }
            res_gim_ok += 1;
        }
    }
    println!(
        "  [OK] Streamed & decoded {res_gim_ok} archive GIM images across {} seekmap entries ({gpda_sprite_bundles} GPDA sprite bundles, {bustup_bundles} bust-up bundles, CRC32 verified, 100% pass)",
        gim_entries.len()
    );

    // 6. Deep: Verify all .wav.vol lip-sync files in resource archive (Gen 1.1)
    let vol_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| e.name.to_ascii_lowercase().ends_with(".vol"))
        .cloned()
        .collect();
    if !vol_entries.is_empty() {
        for entry in &vol_entries {
            let raw = vfs.read_seekmap_entry(entry)?;
            let env = VolEnvelope::parse(&raw)
                .map_err(|err| format!("failed to parse .vol {}: {err}", entry.path))?;
            if env.steps.is_empty() {
                return Err(format!("empty .vol envelope: {}", entry.path).into());
            }
        }
        println!(
            "  [OK] Parsed {}/{} .wav.vol lip-sync envelopes (100% pass)",
            vol_entries.len(),
            vol_entries.len()
        );
    }

    // 7. Deep: Verify resident audio in first.dat (systemse / voice) + 100% of .afs/.awb banks
    let mut audio_headers_ok = 0usize;
    let mut audio_encrypted = 0usize;
    let mut audio_decoded_samples = 0usize;
    {
        let first_gpda = vfs.first_dat()?;
        for group in ["systemse", "voice"] {
            if let Ok(sub) = first_gpda.open_nested(group) {
                for (idx, e) in sub.entries().iter().enumerate() {
                    let payload = sub.entry_bytes(idx)?;
                    let info = inspect_audio(payload)
                        .map_err(|err| format!("first.dat/{group}/{}: {err}", e.name))?;
                    if info.encrypted {
                        audio_encrypted += 1;
                    }
                    audio_headers_ok += 1;
                    if idx == 0 && !info.encrypted {
                        let dec = decode_audio(payload)?;
                        if dec.samples.is_empty() {
                            return Err(format!(
                                "decoded 0 PCM samples: first.dat/{group}/{}",
                                e.name
                            )
                            .into());
                        }
                        audio_decoded_samples += 1;
                    }
                }
            }
        }
    }

    let umd_files = vfs.umd().list_files();
    let mut banks_ok = 0usize;
    for f in &umd_files {
        let low = f.path.to_ascii_lowercase();
        if low.ends_with(".afs") {
            let reader = vfs.open_umd_reader(&f.path)?;
            let mut afs = AfsReader::open(reader)?;
            for i in 0..afs.len() {
                let prefix = afs.read_entry_prefix(i, 2048)?;
                let info =
                    inspect_audio(&prefix).map_err(|err| format!("{}[{i}]: {err}", f.path))?;
                if info.encrypted {
                    audio_encrypted += 1;
                }
                audio_headers_ok += 1;
            }
            if !afs.is_empty() {
                let raw0 = afs.read_entry(0)?;
                let dec = decode_audio(&raw0)?;
                if dec.samples.is_empty() {
                    return Err(format!("decoded 0 PCM samples: {}[0]", f.path).into());
                }
                audio_decoded_samples += 1;
            }
            banks_ok += 1;
        } else if low.ends_with(".awb") {
            let reader = vfs.open_umd_reader(&f.path)?;
            let mut awb = AwbReader::open(reader)?;
            for i in 0..awb.len() {
                let prefix = awb.read_entry_prefix(i, 2048)?;
                let info =
                    inspect_audio(&prefix).map_err(|err| format!("{}[{i}]: {err}", f.path))?;
                if info.encrypted {
                    audio_encrypted += 1;
                }
                audio_headers_ok += 1;
            }
            if !awb.is_empty() {
                let raw0 = awb.read_entry(0)?;
                let dec = decode_audio(&raw0)?;
                if dec.samples.is_empty() {
                    return Err(format!("decoded 0 PCM samples: {}[0]", f.path).into());
                }
                audio_decoded_samples += 1;
            }
            banks_ok += 1;
        }
    }
    println!(
        "  [OK] Verified {audio_headers_ok} CRI audio stream headers across {banks_ok} banks + first.dat (encrypted={audio_encrypted}, sample_decodes_ok={audio_decoded_samples}, 100% pass)"
    );

    // 8. Deep: Validate 100% of .pmf cutscenes (header + MPEG-PS H.264/ATRAC3+ packet demux)
    let pmf_files: Vec<_> = umd_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .collect();
    let mut pmf_ok = 0usize;
    for f in &pmf_files {
        let reader = vfs.open_umd_reader(&f.path)?;
        let mut demux =
            PsmfDemuxer::open(reader).map_err(|err| format!("PMF header {}: {err}", f.path))?;
        let hdr = demux.header().clone();
        if hdr.video_width == 0 || hdr.video_height == 0 {
            return Err(format!("PMF {} has 0x0 video resolution", f.path).into());
        }
        let stats = demux
            .scan_stats(Some(200))
            .map_err(|err| format!("PMF demux {}: {err}", f.path))?;
        if stats.video_packets == 0 || stats.audio_packets == 0 || stats.first_video_pts.is_none() {
            return Err(format!(
                "PMF {} missing expected ES packets (video={}, audio={}, pts={:?})",
                f.path, stats.video_packets, stats.audio_packets, stats.first_video_pts
            )
            .into());
        }
        pmf_ok += 1;
    }
    println!(
        "  [OK] Verified & demuxed {pmf_ok}/{} PSMF (.pmf) cutscenes (100% pass)",
        pmf_files.len()
    );

    // 9. Deep: Verify 100% of text tables, .obj scripts, voicepacks, zz1-3 cross-refs, and headless VM smoke test
    verify_scripts_on_vfs(&mut vfs)?;

    // 10. Deep: Verify 100% of Live2D .moc / .mtn / hit*.txt / texture atlases when present on disc
    let has_live2d = map
        .leaf_entries()
        .any(|e| e.name.to_ascii_lowercase().ends_with(".moc"));
    if has_live2d {
        verify_live2d_on_vfs(&mut vfs)?;
    }

    // 11. Deep: Verify 100% of MotionPortrait / 3D rig assets when present on disc
    let has_mp = features.has_funi_union
        || map.leaf_entries().any(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".fmdl") || low == "face.dat"
        });
    if has_mp {
        verify_motionportrait_on_vfs(&mut vfs)?;
    }

    // 12. Deep: Verify generation-specific tables & font atlases
    if features.generation == EngineGeneration::Gen1_1b {
        verify_ookami_tables_on_vfs(&mut vfs)?;
    }
    if features.generation == EngineGeneration::Gen2_0c {
        verify_haganai_tables_on_vfs(&mut vfs, &map)?;
    }
    if features.generation == EngineGeneration::Gen2_2 {
        verify_henneko_tables_and_hca_on_vfs(&mut vfs, &map)?;
    }

    Ok(())
}

fn verify_gen30_disc(vfs: &mut MountedVfs, deep: bool) -> Result<(), Box<dyn std::error::Error>> {
    let features = vfs.features().clone();

    // 1. Verify FIRST.DAT (GPDA64BY) + nested GPDAs
    let (
        map,
        nested_sm,
        first_entries,
        first_is_64,
        first_tex_ok,
        first_tex_unsupported,
        first_tex_count,
    ) = {
        let first_gpda = vfs.first_dat()?;
        let (map, nested_sm) = load_seekmap_from_first_dat(&first_gpda)?;
        let mut first_tex_ok = 0usize;
        let mut first_tex_unsupported: BTreeMap<u16, usize> = BTreeMap::new();
        let mut first_tex_count = 0usize;
        for group in ["logo", "image_sharing"] {
            if let Ok(sub) = first_gpda.open_nested(group) {
                for (idx, e) in sub.entries().iter().enumerate() {
                    let low = e.name.to_ascii_lowercase();
                    if low.ends_with(".dds.phyre")
                        || low.ends_with(".tga.phyre")
                        || low.ends_with(".gim")
                        || low.ends_with(".gim.gz")
                    {
                        first_tex_count += 1;
                        let payload = sub.entry_bytes(idx)?;
                        let dec = ogw_vfs::maybe_gunzip(payload)?;
                        if is_phyre(&dec) {
                            match decode_phyre_texture_as_gim(&dec) {
                                Ok(img) => {
                                    if img.width == 0 || img.height == 0 {
                                        return Err(format!(
                                            "decoded 0x0 Phyre texture: {group}/{}",
                                            e.name
                                        )
                                        .into());
                                    }
                                    first_tex_ok += 1;
                                }
                                Err(GfxError::UnsupportedFormat(fmt)) => {
                                    *first_tex_unsupported.entry(fmt).or_default() += 1;
                                }
                                Err(err) => {
                                    return Err(
                                        format!("first.dat/{group}/{}: {err}", e.name).into()
                                    );
                                }
                            }
                        } else {
                            let img = decode_gim(&dec)
                                .map_err(|err| format!("first.dat/{group}/{}: {err}", e.name))?;
                            if img.width == 0 || img.height == 0 {
                                return Err(format!("decoded 0x0 GIM: {group}/{}", e.name).into());
                            }
                            first_tex_ok += 1;
                        }
                    }
                }
            }
        }
        (
            map,
            nested_sm,
            first_gpda.entries().len(),
            first_gpda.is_64bit,
            first_tex_ok,
            first_tex_unsupported,
            first_tex_count,
        )
    };
    println!(
        "  [OK] FIRST.DAT {} ({first_entries} top entries)",
        if first_is_64 { "GPDA64BY" } else { "GPDA" }
    );

    // 2. Verify seekmap bounds against PS3_GAME/USRDIR/resource.dat size
    if let Some(res_path) = &features.resource_archive_path {
        let res_size = vfs.umd().find(res_path).map(|e| e.size).unwrap_or(0);
        let mut out_of_bounds = 0usize;
        for entry in &map.entries {
            if entry.offset.saturating_add(entry.size) > res_size {
                out_of_bounds += 1;
            }
        }
        if out_of_bounds > 0 {
            return Err(format!(
                "{out_of_bounds} seekmap entries exceed {res_path} size ({res_size})"
            )
            .into());
        }
        println!(
            "  [OK] seekmap ({} entries, nested={nested_sm}) all within {res_path} ({res_size} bytes)",
            map.entries.len()
        );
    }

    // 3. Verify zz1/zz2/zz3 tables + invariant against .obj.gz count
    let (zz1_count, zz2_count, zz3_count) = {
        let first_gpda = vfs.first_dat()?;
        let script_gpda = first_gpda.open_nested("script")?;
        let z1 = Zz1Table::parse(script_gpda.read_raw("zz1.tmp")?)?;
        let z2 = Zz2Table::parse(script_gpda.read_raw("zz2.tmp")?)?;
        let z3 = Zz3Table::parse(script_gpda.read_raw("zz3.tmp")?)?;
        (z1.entries.len(), z2.records.len(), z3.records.len())
    };
    let obj_count = map
        .extension_histogram()
        .get("obj.gz")
        .copied()
        .unwrap_or(0);
    if obj_count > 0 && zz1_count != obj_count {
        return Err(format!(
            "zz1.tmp script count ({zz1_count}) != seekmap .obj.gz count ({obj_count})"
        )
        .into());
    }
    println!(
        "  [OK] zz tables (zz1={zz1_count}, zz2={zz2_count}, zz3={zz3_count}, matches {obj_count} .obj.gz scripts)"
    );
    if first_tex_unsupported.is_empty() {
        println!(
            "  [OK] Decoded {first_tex_ok}/{first_tex_count} resident textures from FIRST.DAT (100% pass)"
        );
    } else {
        println!(
            "  [OK] Decoded {first_tex_ok}/{first_tex_count} resident textures from FIRST.DAT (unsupported_gcm_formats={first_tex_unsupported:?})"
        );
    }

    // 4. Parse FONT.GF (glyph atlases + glyph table)
    let font_candidates = [
        format!("{}/USRDIR/FONT.GF", vfs.game_root()),
        format!("{}/USRDIR/Font.gf", vfs.game_root()),
    ];
    let mut font_raw = None;
    for cand in &font_candidates {
        if vfs.umd().exists(cand) {
            font_raw = Some((cand.clone(), vfs.umd_mut().read_file(cand)?));
            break;
        }
    }
    if let Some((font_path, raw)) = font_raw {
        let font_arc = FontGfArchive::parse(&raw)?;
        match FontGfAtlasSet::from_archive(&font_arc) {
            Ok(atlas_set) => {
                for (i, atlas) in atlas_set.atlases.iter().enumerate() {
                    if atlas.width == 0 || atlas.height == 0 {
                        return Err(format!("0x0 FONT.GF atlas #{i}").into());
                    }
                }
                println!(
                    "  [OK] {font_path} ({}/{} atlases decoded, {} glyphs)",
                    font_arc.atlas_count(),
                    atlas_set.atlases.len(),
                    font_arc.glyphs().len()
                );
            }
            Err(GfxError::UnsupportedFormat(fmt)) => {
                println!(
                    "  [WARN] {font_path} parsed ({} atlases, {} glyphs), atlas decode skipped (unsupported pixel format: {fmt})",
                    font_arc.atlas_count(),
                    font_arc.glyphs().len()
                );
            }
            Err(err) => return Err(err.into()),
        }
    }

    // 5. Verify all MOVIE/*.USM headers via UsmDemuxer::open
    let disc_files = vfs.umd().list_files();
    let usm_files: Vec<_> = disc_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".usm"))
        .collect();
    let mut usm_ok = 0usize;
    for f in &usm_files {
        let reader = vfs.open_umd_reader(&f.path)?;
        let demux =
            UsmDemuxer::open(reader).map_err(|err| format!("USM header {}: {err}", f.path))?;
        let info = demux.info();
        if info.width == 0 || info.height == 0 {
            return Err(format!("USM {} has 0x0 video resolution", f.path).into());
        }
        usm_ok += 1;
    }
    println!(
        "  [OK] Verified {usm_ok}/{} CRI Sofdec2 (.usm) movie headers (100% pass)",
        usm_files.len()
    );

    if !deep {
        return Ok(());
    }

    // 6. Deep: Enable CRC32 verification and decode .dds.phyre/.tga.phyre textures & .dae.phyre meshes
    vfs.set_verify_crc(true);
    let phyre_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| e.name.to_ascii_lowercase().ends_with(".phyre"))
        .cloned()
        .collect();
    let mut phyre_tex_ok = 0usize;
    let mut phyre_tex_unsupported: BTreeMap<u16, usize> = BTreeMap::new();
    let mut phyre_mesh_ok = 0usize;
    let mut phyre_mesh_submeshes = 0usize;
    let mut phyre_other_ok = 0usize;
    let mut phyre_decode_errors = 0usize;
    let mut first_phyre_error: Option<String> = None;
    for entry in &phyre_entries {
        let low = entry.name.to_ascii_lowercase();
        let raw = vfs.read_seekmap_entry(entry)?;
        let dec = ogw_vfs::maybe_gunzip(&raw)?;
        if low.ends_with(".dds.phyre") || low.ends_with(".tga.phyre") {
            match decode_phyre_texture_as_gim(&dec) {
                Ok(img) => {
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("0x0 Phyre texture: {}", entry.path).into());
                    }
                    phyre_tex_ok += 1;
                }
                Err(GfxError::UnsupportedFormat(fmt)) => {
                    *phyre_tex_unsupported.entry(fmt).or_default() += 1;
                }
                Err(err) => {
                    phyre_decode_errors += 1;
                    if first_phyre_error.is_none() {
                        first_phyre_error = Some(format!("{} ({err})", entry.path));
                    }
                }
            }
        } else if low.ends_with(".dae.phyre") || is_phyre_mesh(&dec) {
            match decode_phyre_mesh(&dec) {
                Ok(mesh) => {
                    phyre_mesh_submeshes += mesh.submeshes.len();
                    phyre_mesh_ok += 1;
                }
                Err(err) => {
                    phyre_decode_errors += 1;
                    if first_phyre_error.is_none() {
                        first_phyre_error = Some(format!("{} ({err})", entry.path));
                    }
                }
            }
        } else {
            phyre_other_ok += 1;
        }
    }
    println!(
        "  [{}] Streamed & verified {}/{} seekmap .phyre assets (textures={phyre_tex_ok}, unsupported_gcm={phyre_tex_unsupported:?}, meshes={phyre_mesh_ok} [{phyre_mesh_submeshes} submeshes], other={phyre_other_ok}, decode_errors={phyre_decode_errors}, CRC32 verified)",
        if phyre_decode_errors == 0 && phyre_tex_unsupported.is_empty() {
            "OK"
        } else {
            "WARN"
        },
        phyre_entries.len(),
        phyre_entries.len()
    );
    if let Some(ref err) = first_phyre_error {
        println!("  [WARN] First .phyre decode error: {err}");
    }

    // 7. Deep: Verify all *.AWB banks + FIRST.DAT/systemse + sampled RESOURCE.DAT .hca streams
    let mut audio_headers_ok = 0usize;
    let mut audio_encrypted = 0usize;
    let mut audio_decoded_samples = 0usize;
    {
        let first_gpda = vfs.first_dat()?;
        if let Ok(sub) = first_gpda.open_nested("systemse") {
            for (idx, e) in sub.entries().iter().enumerate() {
                let payload = sub.entry_bytes(idx)?;
                let info = inspect_audio(payload)
                    .map_err(|err| format!("FIRST.DAT/systemse/{}: {err}", e.name))?;
                if info.encrypted {
                    audio_encrypted += 1;
                }
                audio_headers_ok += 1;
                if idx == 0 && !info.encrypted {
                    let dec = decode_audio(payload)?;
                    if dec.samples.is_empty() {
                        return Err(format!(
                            "decoded 0 PCM samples: FIRST.DAT/systemse/{}",
                            e.name
                        )
                        .into());
                    }
                    audio_decoded_samples += 1;
                }
            }
        }
    }

    let awb_files: Vec<_> = disc_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".awb"))
        .collect();
    for f in &awb_files {
        let reader = vfs.open_umd_reader(&f.path)?;
        let mut awb = AwbReader::open(reader)?;
        for i in 0..awb.len() {
            let prefix = awb.read_entry_prefix(i, 2048)?;
            let info = inspect_audio(&prefix).map_err(|err| format!("{}[{i}]: {err}", f.path))?;
            if info.encrypted {
                audio_encrypted += 1;
            }
            audio_headers_ok += 1;
        }
        if !awb.is_empty() {
            let raw0 = awb.read_entry(0)?;
            let info0 = inspect_audio(&raw0)?;
            if !info0.encrypted {
                let dec = decode_audio(&raw0)?;
                if dec.samples.is_empty() {
                    return Err(format!("decoded 0 PCM samples: {}[0]", f.path).into());
                }
                audio_decoded_samples += 1;
            }
        }
    }
    println!(
        "  [OK] Verified {audio_headers_ok} CRI audio stream headers across {} .awb banks + FIRST.DAT/systemse (encrypted={audio_encrypted}, sample_decodes_ok={audio_decoded_samples})",
        awb_files.len()
    );

    // 7b. Deep: Verify resource.dat embedded .hca streams (headers + sample decode)
    let hca_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".hca") || low.ends_with(".hca.gz")
        })
        .cloned()
        .collect();
    if !hca_entries.is_empty() {
        let mut hca_sample_decodes = 0usize;
        let mut hca_encrypted = 0usize;
        for entry in &hca_entries {
            let raw = vfs.read_seekmap_entry(entry)?;
            let dec = ogw_vfs::maybe_gunzip(&raw)?;
            let info =
                inspect_audio(&dec).map_err(|e| format!("resource.dat HCA {}: {e}", entry.path))?;
            if info.encrypted {
                hca_encrypted += 1;
            } else if hca_sample_decodes < 4 {
                let pcm = decode_audio(&dec)
                    .map_err(|e| format!("resource.dat HCA decode {}: {e}", entry.path))?;
                if pcm.samples.is_empty() {
                    return Err(format!("0 PCM samples in resource.dat HCA {}", entry.path).into());
                }
                hca_sample_decodes += 1;
            }
        }
        println!(
            "  [OK] Verified {}/{} resource.dat .hca streams (encrypted={hca_encrypted}, sample_decodes_ok={hca_sample_decodes})",
            hca_entries.len(),
            hca_entries.len()
        );
    }

    // 8. Deep: Verify all 605 nested script.dat/*.dat (.obj.gz / .dat.gz) + zz1..3 + VM smoke
    verify_scripts_on_vfs(vfs)?;

    if let Some(err) = first_phyre_error {
        return Err(format!("{phyre_decode_errors} .phyre decode error(s), first: {err}").into());
    }

    Ok(())
}

fn verify_ookami_tables_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let tables = load_disc_text_tables(vfs)?;
    let ap_count = tables
        .ookami_actpedia
        .as_ref()
        .ok_or("missing Ookami Actpedia ap.dat.gz")?
        .entries
        .len();
    let apmap_count = tables
        .ookami_actpedia_map
        .as_ref()
        .ok_or("missing Ookami apmap.dat.gz")?
        .snapshots
        .len();
    let album_count = tables
        .ookami_album_list
        .as_ref()
        .ok_or("missing Ookami albumlist.txt.gz")?
        .slots
        .len();
    let layout_lines = tables
        .ookami_actpedia_layout
        .as_ref()
        .map(|l| l.lines.len())
        .unwrap_or(0);
    let links_count = tables
        .ookami_actpedia_links
        .as_ref()
        .map(|l| l.links.len())
        .unwrap_or(0);
    println!(
        "  [OK] Gen 1.1b Actpedia & Gallery tables (ap={ap_count}, apmap={apmap_count}, layout_lines={layout_lines}, links={links_count}, album={album_count})"
    );
    Ok(())
}

fn verify_henneko_tables_and_hca_on_vfs(
    vfs: &mut MountedVfs,
    map: &ogw_vfs::Seekmap,
) -> Result<(), Box<dyn std::error::Error>> {
    // a. USRDIR/Font.gf (5 swizzled glyph atlas pages + 2,292 glyphs)
    let font_raw = vfs.umd_mut().read_file("PSP_GAME/USRDIR/Font.gf")?;
    let font_arc = FontGfArchive::parse(&font_raw)?;
    let atlas_set = FontGfAtlasSet::from_archive(&font_arc)?;
    let atlas_count = font_arc.atlas_count();
    let glyph_count = font_arc.glyphs().len();
    for (i, atlas) in atlas_set.atlases.iter().enumerate() {
        if atlas.width == 0 || atlas.height == 0 {
            return Err(format!("0x0 Font.gf atlas #{i}").into());
        }
    }

    // b. RES.DAT embedded .hca streams (headers + sample decode)
    let hca_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".hca") || low.ends_with(".hca.gz")
        })
        .cloned()
        .collect();
    let mut hca_sample_decodes = 0usize;
    for (idx, entry) in hca_entries.iter().enumerate() {
        let raw = vfs.read_seekmap_entry(entry)?;
        let dec = ogw_vfs::maybe_gunzip(&raw)?;
        let _info = inspect_audio(&dec).map_err(|e| format!("RES.DAT HCA {}: {e}", entry.path))?;
        if idx < 4 {
            let pcm = decode_audio(&dec)
                .map_err(|e| format!("RES.DAT HCA decode {}: {e}", entry.path))?;
            if pcm.samples.is_empty() {
                return Err(format!("0 PCM samples in RES.DAT HCA {}", entry.path).into());
            }
            hca_sample_decodes += 1;
        }
    }

    // c. Henneko text/CSV tables
    let tables = load_disc_text_tables(vfs)?;
    let names_count = tables
        .henneko_names
        .as_ref()
        .ok_or("missing Henneko Name.csv")?
        .entries
        .len();
    let flowchart_files = tables.henneko_flowcharts.len();
    let flowchart_rows: usize = tables.henneko_flowcharts.iter().map(|f| f.rows.len()).sum();
    let album_count = tables
        .henneko_album_list
        .as_ref()
        .ok_or("missing Henneko AlbumList.txt")?
        .entries
        .len();
    let nekogami_count = tables
        .henneko_nekogami
        .as_ref()
        .ok_or("missing Henneko nekogami_data.csv")?
        .wishes
        .len();
    let map_places = tables
        .henneko_map_select
        .as_ref()
        .map(|m| m.places.len())
        .unwrap_or(0);
    let chara_faces = tables
        .henneko_chara_faces
        .as_ref()
        .map(|c| c.entries.len())
        .unwrap_or(0);

    println!(
        "  [OK] Gen 2.2 Font.gf ({atlas_count}/{} atlases decoded, {glyph_count} glyphs) + RES.DAT HCA ({}/{} headers, sample_decodes={hca_sample_decodes})",
        atlas_set.atlases.len(),
        hca_entries.len(),
        hca_entries.len(),
    );
    println!(
        "  [OK] Gen 2.2 tables (Name.csv={names_count}, flowcharts={flowchart_files} files/{flowchart_rows} rows, AlbumList={album_count}, nekogami={nekogami_count}, map_places={map_places}, chara_faces={chara_faces})"
    );
    Ok(())
}

fn verify_cpk_ano_disc(vfs: &mut MountedVfs, deep: bool) -> Result<(), Box<dyn std::error::Error>> {
    // 1. Mount and verify SCRIPT.cpk, GRAPH.CPK, SE.CPK
    let script_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
    let script_cpk = CpkArchive::parse(&script_bytes)?;
    let graph_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
    let graph_cpk = CpkArchive::parse(&graph_bytes)?;
    let se_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SE.CPK")?;
    let se_cpk = CpkArchive::parse(&se_bytes)?;
    println!(
        "  [OK] CPK archives: SCRIPT.cpk={}, GRAPH.CPK={}, SE.CPK={}",
        script_cpk.len(),
        graph_cpk.len(),
        se_cpk.len(),
    );

    // 2. Verify FONT00.PGF header
    let pgf_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/FONT00.PGF")?;
    let pgf = PgfFontHeader::parse(&pgf_bytes)?;
    println!(
        "  [OK] FONT00.PGF parsed ({} glyphs, font_name={:?}, font_style={:?})",
        pgf.charmap_len, pgf.font_name, pgf.font_style,
    );

    if !deep {
        return Ok(());
    }

    // 3. Graphics / 3D in GRAPH.CPK: 100% .PSP, .gim, and .gmo (incl. embedded GIMs)
    let mut psp_ok = 0usize;
    let mut gim_ok = 0usize;
    let mut gmo_ok = 0usize;
    let mut gmo_embedded_gims = 0usize;
    for entry in graph_cpk.entries() {
        let low = entry.file_name.to_ascii_lowercase();
        let raw = graph_cpk.read_entry_decompressed(&graph_bytes, entry)?;
        if low.ends_with(".psp") {
            let tex =
                decode_psp_tex(&raw).map_err(|e| format!("GRAPH.CPK/{}: {e}", entry.file_name))?;
            if tex.width == 0 || tex.height == 0 {
                return Err(format!("0x0 .PSP texture: {}", entry.file_name).into());
            }
            psp_ok += 1;
        } else if low.ends_with(".gim") {
            let img =
                decode_gim(&raw).map_err(|e| format!("GRAPH.CPK/{}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 .gim texture: {}", entry.file_name).into());
            }
            gim_ok += 1;
        } else if low.ends_with(".gmo") {
            let gmo =
                GmoFile::parse(&raw).map_err(|e| format!("GRAPH.CPK/{}: {e}", entry.file_name))?;
            for (gname, gbytes) in gmo.embedded_gim_images() {
                let img = decode_gim(gbytes)
                    .map_err(|e| format!("GRAPH.CPK/{}/{gname}: {e}", entry.file_name))?;
                if img.width == 0 || img.height == 0 {
                    return Err(format!("0x0 embedded GIM in {}: {gname}", entry.file_name).into());
                }
                gmo_embedded_gims += 1;
            }
            gmo_ok += 1;
        }
    }
    println!(
        "  [OK] GRAPH.CPK graphics/3D: {psp_ok} .PSP, {gim_ok} .gim, {gmo_ok} .gmo ({gmo_embedded_gims} embedded GIMs) — 100% pass"
    );

    // 4. Audio: BGM.acb+BGM.AWB, VOICE.acb+VOICE.AWB, SE.CPK headers + sample decodes
    let mut sample_decodes = 0usize;
    let bgm_acb_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/BGM.acb")?;
    let bgm_acb = AcbCueTable::parse(&bgm_acb_bytes)?;
    let bgm_reader = vfs.open_umd_reader("PSP_GAME/USRDIR/BGM.AWB")?;
    let mut bgm_awb = AwbReader::open(bgm_reader)?;
    for i in 0..bgm_awb.len() {
        let prefix = bgm_awb.read_entry_prefix(i, 2048)?;
        let _ = inspect_audio(&prefix).map_err(|e| format!("BGM.AWB[{i}]: {e}"))?;
    }
    if !bgm_awb.is_empty() {
        let dec = decode_audio(&bgm_awb.read_entry(0)?)?;
        if dec.samples.is_empty() {
            return Err("0 PCM samples in BGM.AWB[0]".into());
        }
        sample_decodes += 1;
    }

    let voice_acb_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/VOICE.acb")?;
    let voice_acb = AcbCueTable::parse(&voice_acb_bytes)?;
    let voice_reader = vfs.open_umd_reader("PSP_GAME/USRDIR/VOICE.AWB")?;
    let mut voice_awb = AwbReader::open(voice_reader)?;
    for i in 0..voice_awb.len() {
        let prefix = voice_awb.read_entry_prefix(i, 2048)?;
        let _ = inspect_audio(&prefix).map_err(|e| format!("VOICE.AWB[{i}]: {e}"))?;
    }
    if !voice_awb.is_empty() {
        let dec = decode_audio(&voice_awb.read_entry(0)?)?;
        if dec.samples.is_empty() {
            return Err("0 PCM samples in VOICE.AWB[0]".into());
        }
        sample_decodes += 1;
    }

    let mut se_ok = 0usize;
    for (idx, entry) in se_cpk.entries().iter().enumerate() {
        let raw = se_cpk.read_entry_decompressed(&se_bytes, entry)?;
        let _ = inspect_audio(&raw).map_err(|e| format!("SE.CPK/{}: {e}", entry.file_name))?;
        if idx == 0 {
            let dec = decode_audio(&raw)?;
            if dec.samples.is_empty() {
                return Err(format!("0 PCM samples in SE.CPK/{}", entry.file_name).into());
            }
            sample_decodes += 1;
        }
        se_ok += 1;
    }
    println!(
        "  [OK] Audio verified: BGM.acb({})/BGM.AWB({}), VOICE.acb({})/VOICE.AWB({}), SE.CPK({se_ok}) — sample_decodes={sample_decodes}, 100% pass",
        bgm_acb.len(),
        bgm_awb.len(),
        voice_acb.len(),
        voice_awb.len(),
    );

    // 5. Video: 3 PSMF0015 .pmf cutscenes
    let pmf_files: Vec<String> = vfs
        .umd()
        .list_files()
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .map(|f| f.path)
        .collect();
    for p in &pmf_files {
        let reader = vfs.open_umd_reader(p)?;
        let mut demux = PsmfDemuxer::open(reader).map_err(|e| format!("PMF {p}: {e}"))?;
        let hdr = demux.header().clone();
        if hdr.video_width == 0 || hdr.video_height == 0 {
            return Err(format!("0x0 PMF resolution in {p}").into());
        }
        let stats = demux
            .scan_stats(Some(200))
            .map_err(|e| format!("PMF demux {p}: {e}"))?;
        if stats.video_packets == 0 || stats.audio_packets == 0 || stats.first_video_pts.is_none() {
            return Err(format!("PMF {p} missing expected ES packets").into());
        }
    }
    println!(
        "  [OK] Verified & demuxed {}/{} PSMF (.pmf) cutscenes (100% pass)",
        pmf_files.len(),
        pmf_files.len(),
    );

    // 6. Scripts & tables
    verify_cpk_ano_scripts_on_vfs(vfs)?;
    Ok(())
}

fn verify_cpk_ssb_disc(vfs: &mut MountedVfs, deep: bool) -> Result<(), Box<dyn std::error::Error>> {
    // 1. Mount and verify DATA.cpk and STRM.cpk
    let data_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
    let data_cpk = CpkArchive::parse(&data_bytes)?;
    let strm_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/STRM.cpk")?;
    let strm_cpk = CpkArchive::parse(&strm_bytes)?;
    println!(
        "  [OK] CPK archives: DATA.cpk={}, STRM.cpk={}",
        data_cpk.len(),
        strm_cpk.len(),
    );

    if !deep {
        return Ok(());
    }

    // 2. DATA.cpk containers, graphics, Live2D .lbd, tables, and systemSE.awb
    let mut tar_count = 0usize;
    let mut tar_gim_ok = 0usize;
    let mut tar_png_ok = 0usize;
    let mut tar_fnt_ok = 0usize;
    let mut tkm_gim_ok = 0usize;
    let mut map_entries = 0usize;
    let mut album_entries = 0usize;
    let mut sup_ok = 0usize;
    let mut gim_ok = 0usize;
    let mut sbd_ok = 0usize;
    let mut lbd_ok = 0usize;
    let mut lbd_mtn_ok = 0usize;
    let mut lbd_gim_ok = 0usize;
    let mut sys_se_count = 0usize;
    let mut sample_decodes = 0usize;

    for entry in data_cpk.entries() {
        let low = entry.file_name.to_ascii_lowercase();
        let raw = data_cpk.read_entry_decompressed(&data_bytes, entry)?;
        if low.ends_with(".tar") {
            let tar = TarArchive::parse(&raw)
                .map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            for (ti, te) in tar.entries().iter().enumerate() {
                let tlow = te.name.to_ascii_lowercase();
                let tbytes = tar.entry_bytes(ti)?;
                if tlow.ends_with(".gim") {
                    let img = decode_gim(tbytes)
                        .map_err(|e| format!("DATA.cpk/{}/{}: {e}", entry.file_name, te.name))?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("0x0 TAR GIM {}/{}", entry.file_name, te.name).into());
                    }
                    tar_gim_ok += 1;
                } else if tlow.ends_with(".png") {
                    let img = decode_png_rgba(tbytes)
                        .map_err(|e| format!("DATA.cpk/{}/{}: {e}", entry.file_name, te.name))?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("0x0 TAR PNG {}/{}", entry.file_name, te.name).into());
                    }
                    tar_png_ok += 1;
                } else if tlow.ends_with(".fnt") {
                    let fnt = ToaruBitmapFont::parse(tbytes)
                        .map_err(|e| format!("DATA.cpk/{}/{}: {e}", entry.file_name, te.name))?;
                    if fnt.glyph_count == 0 {
                        return Err(format!("0-glyph .fnt {}/{}", entry.file_name, te.name).into());
                    }
                    tar_fnt_ok += 1;
                }
            }
            tar_count += 1;
        } else if low == "map_parts.dat" {
            let tkm = TkmArchive::parse(&raw)
                .map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            for (ti, te) in tkm.entries().iter().enumerate() {
                let tbytes = tkm.entry_bytes(ti)?;
                let img =
                    decode_gim(tbytes).map_err(|e| format!("MAP_PARTS.dat/{}: {e}", te.name))?;
                if img.width == 0 || img.height == 0 {
                    return Err(format!("0x0 TKM GIM {}", te.name).into());
                }
                tkm_gim_ok += 1;
            }
        } else if low == "mapdata.dat" {
            let map = TmkMapData::parse(&raw)
                .map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            map_entries = map.entries.len();
        } else if low == "albumdata.bin" {
            let album = ToaruAlbumTable::parse(&raw)
                .map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            album_entries = album.entries.len();
        } else if low.ends_with(".sup") {
            let sup =
                SupSprite::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            let img = sup
                .decode_rgba()
                .map_err(|e| format!("DATA.cpk/{} rgba: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 .sup {}", entry.file_name).into());
            }
            sup_ok += 1;
        } else if low.ends_with(".gim") {
            let img = decode_gim(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 .gim {}", entry.file_name).into());
            }
            gim_ok += 1;
        } else if low.ends_with(".sbd") {
            let sbd =
                SbdStrip::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            let img = sbd
                .decode_rgba()
                .map_err(|e| format!("DATA.cpk/{} rgba: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 .sbd {}", entry.file_name).into());
            }
            sbd_ok += 1;
        } else if low.ends_with(".lbd") {
            let lbd =
                LbdBundle::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
            let moc = lbd
                .parse_moc()
                .map_err(|e| format!("DATA.cpk/{} moc: {e}", entry.file_name))?;
            if moc.drawables.is_empty() {
                return Err(format!("empty .moc in {}", entry.file_name).into());
            }
            let motions = lbd
                .parse_motions()
                .map_err(|e| format!("DATA.cpk/{} motions: {e}", entry.file_name))?;
            lbd_mtn_ok += motions.len();
            for (gi, gbytes) in lbd.gim_atlases().iter().enumerate() {
                let img = decode_gim(gbytes)
                    .map_err(|e| format!("DATA.cpk/{} gim#{gi}: {e}", entry.file_name))?;
                if img.width == 0 || img.height == 0 {
                    return Err(format!("0x0 .lbd GIM {}#{gi}", entry.file_name).into());
                }
                lbd_gim_ok += 1;
            }
            lbd_ok += 1;
        } else if low == "systemse.awb" {
            let mut awb = AwbReader::open(std::io::Cursor::new(&raw))?;
            for i in 0..awb.len() {
                let prefix = awb.read_entry_prefix(i, 2048)?;
                let _ = inspect_audio(&prefix).map_err(|e| format!("systemSE.awb[{i}]: {e}"))?;
            }
            if !awb.is_empty() {
                let dec = decode_audio(&awb.read_entry(0)?)?;
                if dec.samples.is_empty() {
                    return Err("0 PCM samples in systemSE.awb[0]".into());
                }
                sample_decodes += 1;
            }
            sys_se_count = awb.len();
        }
    }
    println!(
        "  [OK] DATA.cpk containers & tables: {tar_count} .tar (gim={tar_gim_ok}, png={tar_png_ok}, fnt={tar_fnt_ok}), MAP_PARTS.dat({tkm_gim_ok} .gim), MapData.dat({map_entries} entries), albumData.bin({album_entries} entries)"
    );
    println!(
        "  [OK] DATA.cpk graphics & Live2D: {sup_ok} .sup, {gim_ok} .gim, {sbd_ok} .sbd, {lbd_ok} .lbd ({lbd_ok} .moc, {lbd_mtn_ok} .mtn, {lbd_gim_ok} .gim)"
    );

    // 3. STRM.cpk audio headers + sample decodes (ADX + HCA)
    let mut strm_ok = 0usize;
    let mut decoded_adx = false;
    let mut decoded_hca = false;
    for entry in strm_cpk.entries() {
        let low = entry.file_name.to_ascii_lowercase();
        if !(low.ends_with(".adx") || low.ends_with(".hca") || low.ends_with(".ahx")) {
            continue;
        }
        let raw = strm_cpk.read_entry_decompressed(&strm_bytes, entry)?;
        let _ = inspect_audio(&raw).map_err(|e| format!("STRM.cpk/{}: {e}", entry.file_name))?;
        if !decoded_adx && low.ends_with(".adx") {
            let dec = decode_audio(&raw)?;
            if dec.samples.is_empty() {
                return Err(format!("0 PCM samples in STRM.cpk/{}", entry.file_name).into());
            }
            decoded_adx = true;
            sample_decodes += 1;
        } else if !decoded_hca && low.ends_with(".hca") {
            let dec = decode_audio(&raw)?;
            if dec.samples.is_empty() {
                return Err(format!("0 PCM samples in STRM.cpk/{}", entry.file_name).into());
            }
            decoded_hca = true;
            sample_decodes += 1;
        }
        strm_ok += 1;
    }
    println!(
        "  [OK] Audio verified: DATA.cpk/systemSE.awb({sys_se_count}), STRM.cpk({strm_ok} headers, adx_dec={decoded_adx}, hca_dec={decoded_hca}, sample_decodes={sample_decodes}, 100% pass)"
    );

    // 4. Video: 2 PSMF0015 .pmf cutscenes
    let pmf_files: Vec<String> = vfs
        .umd()
        .list_files()
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .map(|f| f.path)
        .collect();
    for p in &pmf_files {
        let reader = vfs.open_umd_reader(p)?;
        let mut demux = PsmfDemuxer::open(reader).map_err(|e| format!("PMF {p}: {e}"))?;
        let hdr = demux.header().clone();
        if hdr.video_width == 0 || hdr.video_height == 0 {
            return Err(format!("0x0 PMF resolution in {p}").into());
        }
        let stats = demux
            .scan_stats(Some(200))
            .map_err(|e| format!("PMF demux {p}: {e}"))?;
        if stats.video_packets == 0 || stats.audio_packets == 0 || stats.first_video_pts.is_none() {
            return Err(format!("PMF {p} missing expected ES packets").into());
        }
    }
    println!(
        "  [OK] Verified & demuxed {}/{} PSMF (.pmf) cutscenes (100% pass)",
        pmf_files.len(),
        pmf_files.len(),
    );

    // 5. Scripts: 220/220 .ssb + to_ir
    verify_cpk_ssb_scripts_on_vfs(vfs)?;
    Ok(())
}

fn verify_haganai_tables_on_vfs(
    vfs: &mut MountedVfs,
    map: &ogw_vfs::Seekmap,
) -> Result<(), Box<dyn std::error::Error>> {
    // a. USRDIR/font.dat (6 swizzled 512x512 INDEX4 glyph atlas pages)
    let font_dat = vfs.umd_mut().read_file("PSP_GAME/USRDIR/font.dat")?;
    let font_arc = GpdaArchive::parse(&font_dat)?;
    let mut font_pages_ok = 0usize;
    for idx in 0..font_arc.entries().len() {
        let name = font_arc.entries()[idx].name.clone();
        let raw = font_arc.read_raw(&name)?;
        let dec = ogw_vfs::maybe_gunzip(raw)?;
        let gim = decode_gim(&dec)?;
        if gim.width == 0 || gim.height == 0 {
            return Err(format!("0x0 font atlas page {name}").into());
        }
        font_pages_ok += 1;
    }

    // b. first.dat/font_location.dat (8-byte glyph records)
    let font_loc_raw = vfs.read_virtual("first.dat/font_location.dat")?;
    if font_loc_raw.len() < 8 || font_loc_raw.len() % 8 != 0 {
        return Err(format!(
            "unexpected font_location.dat byte length {}",
            font_loc_raw.len()
        )
        .into());
    }
    let font_loc_count = font_loc_raw.len() / 8;

    // c. main_resource.dat/.../flowmap.dat/map.dat
    let flowmap_entry = map
        .leaf_entries()
        .find(|e| {
            e.path.to_ascii_lowercase().contains("flowmap.dat/")
                && e.name.eq_ignore_ascii_case("map.dat")
        })
        .cloned()
        .ok_or("missing flowmap.dat/map.dat")?;
    let flowmap_raw = vfs.read_seekmap_entry(&flowmap_entry)?;
    let flowmap = parse_haganai_flowmap_dat(&flowmap_raw)?;

    // d. omake.dat/omake_cg.dat/data.dat/AlbumList.txt
    let album_entry = map
        .leaf_entries()
        .find(|e| e.name.eq_ignore_ascii_case("AlbumList.txt"))
        .cloned()
        .ok_or("missing AlbumList.txt")?;
    let album_raw = vfs.read_seekmap_entry(&album_entry)?;
    let album = HaganaiAlbumList::parse(&album_raw)?;

    println!(
        "  [OK] Gen 2.0c tables (font_pages={font_pages_ok}, font_loc_glyphs={font_loc_count}, flowmap_nodes={}, flowmap_edges={}, album_entries={})",
        flowmap.nodes.len(),
        flowmap.edges.len(),
        album.entries.len(),
    );
    Ok(())
}

fn verify_loose_gen10_disc(
    vfs: &mut MountedVfs,
    deep: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let all_files = vfs.umd().list_files();
    let gim_files: Vec<String> = all_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".gim"))
        .map(|f| f.path.clone())
        .collect();
    let tga_files: Vec<String> = all_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".tga"))
        .map(|f| f.path.clone())
        .collect();
    let pkg_files: Vec<String> = all_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pkg"))
        .map(|f| f.path.clone())
        .collect();
    let pmf_files: Vec<String> = all_files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .map(|f| f.path.clone())
        .collect();
    let adx_files: Vec<String> = all_files
        .iter()
        .filter(|f| {
            let low = f.path.to_ascii_lowercase();
            low.ends_with(".adx") || low.ends_with(".ahx")
        })
        .map(|f| f.path.clone())
        .collect();
    let voice_dat_files: Vec<String> = all_files
        .iter()
        .filter(|f| {
            let low = f.path.to_ascii_lowercase();
            low.contains("sound/voice/") && low.ends_with(".dat")
        })
        .map(|f| f.path.clone())
        .collect();

    println!(
        "  [OK] Loose Gen 1.0 UMD layout: {} total files (.gim={}, .tga={}, .pkg={}, .adx/.ahx={}, voice.dat={}, .pmf={})",
        all_files.len(),
        gim_files.len(),
        tga_files.len(),
        pkg_files.len(),
        adx_files.len(),
        voice_dat_files.len(),
        pmf_files.len()
    );

    // 1. Decode GIM images (sample 16 in quick mode, 100% in --deep mode)
    let gim_limit = if deep {
        gim_files.len()
    } else {
        gim_files.len().min(16)
    };
    for p in gim_files.iter().take(gim_limit) {
        let raw = vfs.umd_mut().read_file(p)?;
        let img = decode_gim(&raw).map_err(|e| format!("GIM decode {p}: {e}"))?;
        if img.width == 0 || img.height == 0 {
            return Err(format!("decoded 0x0 GIM: {p}").into());
        }
    }
    println!(
        "  [OK] Decoded {gim_limit}/{} loose .gim images (100% pass)",
        gim_files.len()
    );

    if !deep {
        return Ok(());
    }

    // 2. Decode 100% of grayscale .tga depth maps
    for p in &tga_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let tga = decode_tga_grayscale(&raw).map_err(|e| format!("TGA decode {p}: {e}"))?;
        if tga.width == 0 || tga.height == 0 {
            return Err(format!("decoded 0x0 TGA: {p}").into());
        }
    }
    println!(
        "  [OK] Decoded {}/{} grayscale .tga depth maps (100% pass)",
        tga_files.len(),
        tga_files.len()
    );

    // 3. Parse 100% of .pkg UI sprite sheets
    let mut pkg_sprites = 0usize;
    for p in &pkg_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let pkg = PkgSpriteSheet::parse(&raw).map_err(|e| format!("PKG parse {p}: {e}"))?;
        pkg_sprites += pkg.cells.len();
    }
    println!(
        "  [OK] Parsed {}/{} .pkg UI sprite sheets ({pkg_sprites} sprites, 100% pass)",
        pkg_files.len(),
        pkg_files.len()
    );

    // 4. Verify 100% of loose ADX/AHX headers + 100% of sound/voice/*.dat wrappers + sample decodes
    let mut bgm_decoded = false;
    let mut se_decoded = false;
    for p in &adx_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let _info = inspect_audio(&raw).map_err(|e| format!("audio inspect {p}: {e}"))?;
        let low = p.to_ascii_lowercase();
        if !bgm_decoded && low.contains("sound/bgm/") {
            let dec = decode_audio(&raw).map_err(|e| format!("BGM decode {p}: {e}"))?;
            if dec.samples.is_empty() {
                return Err(format!("0 PCM samples in {p}").into());
            }
            bgm_decoded = true;
        } else if !se_decoded && low.contains("sound/se/") {
            let dec = decode_audio(&raw).map_err(|e| format!("SE decode {p}: {e}"))?;
            if dec.samples.is_empty() {
                return Err(format!("0 PCM samples in {p}").into());
            }
            se_decoded = true;
        }
    }
    let mut voice_decoded = 0usize;
    for (idx, p) in voice_dat_files.iter().enumerate() {
        let raw = vfs.umd_mut().read_file(p)?;
        if !is_yakusoku_voice_dat(&raw) {
            return Err(format!("invalid Gen 1.0 voice wrapper: {p}").into());
        }
        let parsed = parse_yakusoku_voice_dat(&raw).map_err(|e| format!("voice {p}: {e}"))?;
        if parsed.ahx_header.sample_rate == 0 {
            return Err(format!("0 Hz AHX header in {p}").into());
        }
        if idx < 4 {
            let (dec, env) =
                decode_yakusoku_voice_dat(&raw).map_err(|e| format!("voice decode {p}: {e}"))?;
            if dec.samples.is_empty() || env.steps.is_empty() {
                return Err(format!("empty voice decode or envelope in {p}").into());
            }
            voice_decoded += 1;
        }
    }
    println!(
        "  [OK] Verified {}/{} loose ADX/AHX + {}/{} voice .dat lip-sync+AHX wrappers (bgm_dec={bgm_decoded}, se_dec={se_decoded}, voice_dec={voice_decoded}, 100% pass)",
        adx_files.len(),
        adx_files.len(),
        voice_dat_files.len(),
        voice_dat_files.len()
    );

    // 5. Validate & demux 100% of .pmf cutscenes
    for p in &pmf_files {
        let reader = vfs.open_umd_reader(p)?;
        let mut demux = PsmfDemuxer::open(reader).map_err(|e| format!("PMF {p}: {e}"))?;
        let hdr = demux.header().clone();
        if hdr.video_width == 0 || hdr.video_height == 0 {
            return Err(format!("0x0 PMF resolution in {p}").into());
        }
        let stats = demux
            .scan_stats(Some(200))
            .map_err(|e| format!("PMF demux {p}: {e}"))?;
        if stats.video_packets == 0 || stats.audio_packets == 0 || stats.first_video_pts.is_none() {
            return Err(format!("PMF {p} missing ES packets").into());
        }
    }
    println!(
        "  [OK] Verified & demuxed {}/{} PSMF (.pmf) cutscenes (100% pass)",
        pmf_files.len(),
        pmf_files.len()
    );

    // 6. Scripts (.dat + .btd + map*.bin + VM smoke)
    verify_scripts_on_vfs(vfs)?;

    // 7. MotionPortrait v1 (.mpb + .tga + face/hair/lip GIM + 0x20/0x66 bindings)
    if vfs.features().has_mpb_v1 {
        verify_motionportrait_on_vfs(vfs)?;
    }
    Ok(())
}

fn cmd_disasm(
    path: PathBuf,
    script_query: String,
    limit: Option<usize>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let mut host = VfsScriptHost::open(&mut vfs)?;

    let resolved = host
        .find_script(&script_query)
        .ok_or_else(|| {
            format!(
                "script {script_query:?} not found (total scripts: {})",
                host.resolved_scripts().len()
            )
        })?
        .clone();

    if host.generation() == EngineGeneration::Gen1_0 {
        let obj = host.parse_obj_v1(resolved.script_id)?;
        println!(
            "; Script #{} ({}) | path={}",
            resolved.script_id,
            resolved.stem,
            resolved
                .loose_umd_path
                .as_deref()
                .unwrap_or(&resolved.obj_entry.path),
        );
        print!("{}", obj.disassemble(limit));
        return Ok(());
    }
    if matches!(
        host.generation(),
        EngineGeneration::CpkAno | EngineGeneration::CpkSsb
    ) {
        let ir = host.parse_ir(resolved.script_id)?;
        println!(
            "; Script #{} ({}) | gen={:?} | insns={}",
            resolved.script_id,
            resolved.stem,
            host.generation(),
            ir.instructions.len()
        );
        let max_n = limit.unwrap_or(ir.instructions.len());
        for (i, insn) in ir.instructions.iter().take(max_n).enumerate() {
            println!("  [{i:04}] {:?}", insn.op);
        }
        return Ok(());
    }

    let obj = host.parse_obj(resolved.script_id)?;
    let vp = host.parse_voicepack(resolved.script_id)?;

    println!(
        "; Script #{} ({}) | obj={} | voicepack={} ({} lip-sync entries)",
        resolved.script_id,
        resolved.stem,
        resolved.obj_entry.path,
        resolved
            .voicepack_entry
            .as_ref()
            .map(|e| e.name.as_str())
            .unwrap_or("(none)"),
        vp.as_ref().map(|v| v.len()).unwrap_or(0)
    );
    print!("{}", obj.disassemble(limit));
    Ok(())
}

fn cmd_verify_scripts(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying scripts for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_scripts_on_vfs(&mut vfs)?;
    Ok(())
}

fn cmd_verify_live2d(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying Live2D assets for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_live2d_on_vfs(&mut vfs)?;
    Ok(())
}

fn cmd_verify_motionportrait(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    vfs.set_verify_crc(true);
    println!(
        "Verifying MotionPortrait & 3D rig assets for {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        vfs.features().generation
    );
    verify_motionportrait_on_vfs(&mut vfs)?;
    Ok(())
}

fn verify_motionportrait_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().generation == EngineGeneration::CpkAno {
        return verify_anohana_gmo_on_vfs(vfs);
    }
    if vfs.features().has_mpb_v1 {
        return verify_motionportrait_v1_on_vfs(vfs);
    }
    if vfs.features().has_funi_union {
        return verify_motionportrait_funi_on_vfs(vfs);
    }
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();

    // 1. Parse manifests & emotion table from first.dat/text
    let mut manifests: Vec<(String, Arc<RigManifest>)> = Vec::new();
    let mut mptable_chars = 0usize;
    let mut mptable_rows = 0usize;
    {
        let first = vfs.first_dat()?;
        let text_gpda = first
            .open_nested("text")
            .map_err(|e| format!("first.dat/text missing: {e}"))?;
        for fname in ["aim.res.gz", "amm.res.gz", "act.res.gz", "card.res.gz"] {
            if let Ok(raw) = text_gpda.read_raw(fname) {
                let m = RigManifest::parse(raw)
                    .map_err(|e| format!("failed to parse first.dat/text/{fname}: {e}"))?;
                manifests.push((fname.to_string(), Arc::new(m)));
            }
        }
        if let Ok(raw) = text_gpda.read_raw("mptable.dat.gz") {
            let tbl = MpEmotionTable::parse(raw)
                .map_err(|e| format!("failed to parse first.dat/text/mptable.dat.gz: {e}"))?;
            mptable_chars = tbl.characters.len();
            mptable_rows = tbl.characters.iter().map(|c| c.entries.len()).sum();
        }
    }
    if manifests.is_empty() {
        return Err(
            "no MotionPortrait / 3D rig manifests (aim.res / amm.res / act.res) found".into(),
        );
    }
    println!(
        "  [OK] Manifests & mptable: {} manifests ({}), mptable={} chars / {} rows (100% pass)",
        manifests.len(),
        manifests
            .iter()
            .map(|(n, m)| format!(
                "{n}[skl={},tex={},mdl={},chr={},mot={}]",
                m.skeletons.len(),
                m.textures.len(),
                m.models.len(),
                m.characters.len(),
                m.motions.len()
            ))
            .collect::<Vec<_>>()
            .join(", "),
        mptable_chars,
        mptable_rows
    );

    // 2. Parse 100% of .fskl, .fmdl, .fgeo2, .fmot, .aim files across seekmap
    let mut fskl_entries = Vec::new();
    let mut fmdl_entries = Vec::new();
    let mut fgeo2_entries = Vec::new();
    let mut fmot_entries = Vec::new();
    let mut aim_entries = Vec::new();
    let mut mp_list_entries = Vec::new();

    for entry in map.leaf_entries() {
        let low = entry.name.to_ascii_lowercase();
        if low.ends_with(".fskl") {
            fskl_entries.push(entry.clone());
        } else if low.ends_with(".fmdl") {
            fmdl_entries.push(entry.clone());
        } else if low.ends_with(".fgeo2") {
            fgeo2_entries.push(entry.clone());
        } else if low.ends_with(".fmot") {
            fmot_entries.push(entry.clone());
        } else if low.ends_with(".aim") {
            aim_entries.push(entry.clone());
        } else if low == "_list.txt.gz" || low == "_list.txt" {
            mp_list_entries.push(entry.clone());
        }
    }

    let mut total_bones = 0usize;
    for entry in &fskl_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let skl = FsklSkeleton::parse(&raw)
            .map_err(|e| format!("failed to parse .fskl {}: {e}", entry.path))?;
        if skl.bones.is_empty() {
            return Err(format!("empty .fskl skeleton: {}", entry.path).into());
        }
        let topo = skl.topological_order();
        if topo.len() != skl.bones.len() {
            return Err(format!("incomplete topological order in {}", entry.path).into());
        }
        total_bones += skl.bones.len();
    }

    let mut total_verts = 0usize;
    let mut total_tris = 0usize;
    for entry in &fmdl_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let mdl = FmdlModel::parse(&raw)
            .map_err(|e| format!("failed to parse .fmdl {}: {e}", entry.path))?;
        if mdl.vertices.is_empty() || mdl.batches.is_empty() {
            return Err(format!("empty .fmdl geometry: {}", entry.path).into());
        }
        for v in &mdl.vertices {
            if !v.position[0].is_finite()
                || !v.position[1].is_finite()
                || !v.position[2].is_finite()
                || !v.uv[0].is_finite()
                || !v.uv[1].is_finite()
            {
                return Err(format!("non-finite vertex in {}", entry.path).into());
            }
        }
        for b in &mdl.batches {
            if b.triangles.len() % 3 != 0 {
                return Err(format!("non-triangle index buffer in {}", entry.path).into());
            }
            for &tri_i in &b.triangles {
                if (tri_i as usize) >= b.batch_vertices.len() {
                    return Err(format!("OOB batch triangle index in {}", entry.path).into());
                }
            }
            total_tris += b.triangles.len() / 3;
        }
        total_verts += mdl.vertices.len();
    }

    let mut total_geo_segs = 0usize;
    for entry in &fgeo2_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let geo = Fgeo2Geometry::parse(&raw)
            .map_err(|e| format!("failed to parse .fgeo2 {}: {e}", entry.path))?;
        total_geo_segs += geo.segments.len();
    }

    let mut total_fmot_tracks = 0usize;
    for entry in &fmot_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let clip = FmotClip::parse(&raw)
            .map_err(|e| format!("failed to parse .fmot {}: {e}", entry.path))?;
        total_fmot_tracks += clip.total_tracks;
        let dur = clip.duration_seconds();
        for t in [0.0f32, dur * 0.5, dur] {
            for sample in clip.sample_pose(t, false).values() {
                for v in [
                    sample.pos[0],
                    sample.pos[1],
                    sample.pos[2],
                    sample.rot_deg[0],
                    sample.rot_deg[1],
                    sample.rot_deg[2],
                    sample.scale[0],
                    sample.scale[1],
                    sample.scale[2],
                ]
                .into_iter()
                .flatten()
                {
                    if !v.is_finite() {
                        return Err(format!("non-finite .fmot sample in {}", entry.path).into());
                    }
                }
            }
        }
    }

    let mut total_aim_nodes = 0usize;
    let mut total_aim_links = 0usize;
    for entry in &aim_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let scene = AimScene::parse(&raw)
            .map_err(|e| format!("failed to parse .aim {}: {e}", entry.path))?;
        total_aim_nodes += scene.nodes.len();
        total_aim_links += scene.links.len();
    }

    for entry in &mp_list_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let list = MpLayerList::parse(&raw)
            .map_err(|e| format!("failed to parse MP layer list {}: {e}", entry.path))?;
        if list.entries.is_empty() {
            return Err(format!("empty _list.txt in {}", entry.path).into());
        }
    }

    println!(
        "  [OK] 3D rig binaries: .fskl={}/{} ({total_bones} bones), .fmdl={}/{} ({total_verts} verts, {total_tris} tris), .fgeo2={}/{} ({total_geo_segs} segs), .fmot={}/{} ({total_fmot_tracks} tracks), .aim={}/{} ({total_aim_nodes} nodes, {total_aim_links} links) — 100% pass",
        fskl_entries.len(),
        fskl_entries.len(),
        fmdl_entries.len(),
        fmdl_entries.len(),
        fgeo2_entries.len(),
        fgeo2_entries.len(),
        fmot_entries.len(),
        fmot_entries.len(),
        aim_entries.len(),
        aim_entries.len(),
    );

    // 3. Parse, decode all .gim textures, and evaluate 100% of 2.5D MP_*.dat bundles
    let mut resolver = SceneAssetResolver::index(vfs);
    let mp_bundles = resolver.mp_bundles().to_vec();
    let mut mp_gims_ok = 0usize;
    let mut mp_meshes_eval = 0usize;
    for bundle_idx in &mp_bundles {
        let (bundle, decoded_textures) = resolver
            .load_mp_bundle_index(vfs, bundle_idx)
            .map_err(|e| format!("failed to load MP bundle {}: {e}", bundle_idx.bundle_prefix))?;
        mp_gims_ok += decoded_textures.len();
        let preset_count = bundle.change_list.presets.len().max(1);
        let mut inst = MotionPortraitInstance::from_mp_bundle(bundle);
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        for pass in 0..3 {
            match pass {
                0 => {
                    inst.set_preset(0);
                    inst.set_mouth_open(0.0);
                }
                1 => {
                    inst.set_preset(preset_count / 2);
                    inst.set_head_pose(-1.5, 2.0, -2.5, 0);
                    inst.set_gaze_target(0.03, -0.02, 0.03, -0.02, 0);
                    inst.set_mouth_open(0.85);
                    inst.set_manual_blink(Some(0.7));
                }
                _ => {
                    inst.set_preset(preset_count - 1);
                    inst.set_head_pose(1.5, -2.0, 2.5, 0);
                    inst.set_manual_blink(None);
                    inst.set_mouth_open(0.4);
                }
            }
            inst.update(0.08);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!(
                    "MP bundle {} evaluated 0 meshes on pass {pass}",
                    bundle_idx.bundle_prefix
                )
                .into());
            }
            validate_evaluated_render_meshes(&bundle_idx.bundle_prefix, &meshes)?;
            for m in &meshes {
                if !decoded_textures.contains_key(&m.texture_key) {
                    return Err(format!(
                        "MP bundle {} mesh {} references missing texture key {}",
                        bundle_idx.bundle_prefix, m.name, m.texture_key
                    )
                    .into());
                }
            }
            mp_meshes_eval += meshes.len();
        }
    }
    println!(
        "  [OK] 2.5D MP_*.dat bundles: {}/{} parsed & evaluated ({mp_gims_ok} .gim layers decoded, {} _list.txt verified, {mp_meshes_eval} evaluated meshes, 100% pass)",
        mp_bundles.len(),
        mp_bundles.len(),
        mp_list_entries.len(),
    );

    // 4. Assemble and evaluate 100% of manifest 3D character rigs + decode all manifest TEX .gim textures
    let mut rig_chars_ok = 0usize;
    let mut rig_meshes_eval = 0usize;
    let mut unique_manifest_tex_stems = BTreeSet::new();
    for (mname, manifest) in &manifests {
        for (_, stem) in &manifest.texture_order {
            unique_manifest_tex_stems.insert(stem.clone());
        }
        let sample_fmot = manifest
            .motions
            .first()
            .and_then(|ms| resolver.resolve_fmot(vfs, ms).ok().flatten());
        for chr in &manifest.characters {
            let (mut inst, _textures) = resolver
                .assemble_3d_character_rig(vfs, manifest, &chr.id, 0, 0)
                .map_err(|e| format!("failed to assemble 3D rig {} ({mname}): {e}", chr.id))?
                .ok_or_else(|| format!("3D rig {} ({mname}) resolved to None", chr.id))?;
            if let Some(ref clip) = sample_fmot {
                inst.play_fmot(Arc::clone(clip), true);
            }
            inst.set_head_pose(1.0, -1.5, 0.5, 0);
            inst.set_mouth_open(0.6);
            inst.update(0.15);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("3D rig {} ({mname}) evaluated 0 meshes", chr.id).into());
            }
            validate_evaluated_render_meshes(&format!("{mname}/{}", chr.id), &meshes)?;
            rig_meshes_eval += meshes.len();
            rig_chars_ok += 1;
        }
    }
    let mut manifest_gims_decoded = 0usize;
    for stem in &unique_manifest_tex_stems {
        if let Some(img) = resolver
            .resolve_rig_gim(vfs, stem)
            .map_err(|e| format!("failed to decode 3D rig GIM {stem}: {e}"))?
        {
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 3D rig GIM: {stem}").into());
            }
            manifest_gims_decoded += 1;
        }
    }
    println!(
        "  [OK] Assembled 3D character rigs: {rig_chars_ok} characters evaluated ({rig_meshes_eval} skinned meshes, {manifest_gims_decoded}/{} manifest .gim textures decoded incl. PSP DXT1, 100% pass)",
        unique_manifest_tex_stems.len(),
    );

    // 5. Cross-verify 100% of OP 800..823 instructions across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op8xx_total = 0usize;
    let mut op800_inits = 0usize;
    let mut op803_menus = 0usize;
    let mut op803_targets = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            if (800..=823).contains(&insn.opcode) {
                op8xx_total += 1;
                match (insn.opcode, &insn.operands) {
                    (800, ObjOperands::FixedI16(vals)) => {
                        let model_id = vals.first().copied().unwrap_or(0);
                        let resolved_bundle = mp_bundles.iter().any(|b| {
                            b.script_stem
                                .as_deref()
                                .is_some_and(|s| s.eq_ignore_ascii_case(&stem))
                                || mp_bundle_name_for_model_id(model_id)
                                    .is_some_and(|bn| b.bundle_name.eq_ignore_ascii_case(bn))
                        });
                        if !resolved_bundle {
                            return Err(format!(
                                "OP 800 model_id={model_id} in #{sid} ({stem})[{}] has no matching MP_*.dat bundle",
                                insn.index
                            )
                            .into());
                        }
                        op800_inits += 1;
                    }
                    (803, ObjOperands::ToradoraTopicMenu { options, .. }) => {
                        if options.is_empty() {
                            return Err(format!(
                                "OP 803 in #{sid} ({stem})[{}] parsed 0 topic options",
                                insn.index
                            )
                            .into());
                        }
                        for opt in options {
                            for &tgt in &opt.emotion_targets {
                                if (tgt as usize) >= n {
                                    return Err(format!(
                                        "OOB OP 803 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                                        insn.index
                                    )
                                    .into());
                                }
                                op803_targets += 1;
                            }
                        }
                        op803_menus += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    println!(
        "  [OK] OP 800..823 script bindings verified: {op8xx_total} instructions ({op800_inits} OP 800 inits, {op803_menus} OP 803 topic menus / {op803_targets} jump targets, errors=0)"
    );

    Ok(())
}

fn verify_motionportrait_v1_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let mut resolver = SceneAssetResolver::index(vfs);
    let rigs = resolver.mp_v1_rigs().to_vec();
    if rigs.is_empty() {
        return Err("no Gen 1.0 .mpb MotionPortrait v1 rigs indexed".into());
    }

    let mut total_gims = 0usize;
    let mut total_meshes = 0usize;
    for rig in &rigs {
        let mpb_raw = vfs.read_virtual(&rig.mpb_path)?;
        let _face = ItomFaceData::parse(&mpb_raw)
            .map_err(|e| format!("failed to parse {}: {e}", rig.mpb_path))?;
        let (bundle, decoded_textures) = resolver
            .load_mp_v1_rig_index(vfs, rig)
            .map_err(|e| format!("failed to load MP v1 rig {}: {e}", rig.variant))?;
        total_gims += decoded_textures.len();

        let mut inst = MotionPortraitInstance::from_mp_bundle(bundle);
        inst.set_viewport(40.0, -88.0, 400.0, 400.0);
        for pass in 0..3 {
            match pass {
                0 => inst.set_mouth_open(0.0),
                1 => {
                    inst.set_head_pose(-1.5, 2.0, -2.0, 0);
                    inst.set_gaze_target(0.02, -0.02, 0.02, -0.02, 0);
                    inst.set_mouth_open(0.8);
                    inst.set_manual_blink(Some(0.65));
                }
                _ => {
                    inst.set_head_pose(1.5, -2.0, 2.0, 0);
                    inst.set_manual_blink(None);
                    inst.set_mouth_open(0.35);
                }
            }
            inst.update(0.08);
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("MP v1 rig {} evaluated 0 meshes", rig.variant).into());
            }
            validate_evaluated_render_meshes(&rig.variant, &meshes)?;
            for m in &meshes {
                if !decoded_textures.contains_key(&m.texture_key) {
                    return Err(format!(
                        "MP v1 rig {} mesh {} references missing texture {}",
                        rig.variant, m.name, m.texture_key
                    )
                    .into());
                }
            }
            total_meshes += meshes.len();
        }
    }

    // Cross-verify 0x20 (SOS_TALK -> data/mp/<stem>.btd) and 0x66..0x6b MP instructions across all scripts
    let mut btd_refs: Vec<(String, String, bool)> = Vec::new();
    let mut mp_ops = 0usize;
    {
        let mut host = VfsScriptHost::open(vfs)?;
        let n_scripts = host.resolved_scripts().len();
        for sid in 0..n_scripts {
            let stem = host.resolved_scripts()[sid].stem.clone();
            let obj = host.parse_obj_v1(sid)?;
            for insn in &obj.instructions {
                match insn.opcode {
                    0x20 => {
                        if let Some(ref btd_name) = insn.text {
                            let clean = btd_name.trim();
                            if !clean.is_empty() {
                                btd_refs.push((stem.clone(), clean.to_string(), true));
                            }
                        } else {
                            let mode = if insn.raw_args.len() >= 2 {
                                u16::from_le_bytes([insn.raw_args[0], insn.raw_args[1]])
                            } else {
                                0
                            };
                            if mode != 0 {
                                let derived = stem
                                    .strip_prefix("s_")
                                    .or_else(|| stem.strip_prefix("S_"))
                                    .unwrap_or(&stem)
                                    .to_string();
                                btd_refs.push((stem.clone(), derived, false));
                            }
                        }
                    }
                    0x66 | 0x67 | 0x6a | 0x6b => {
                        mp_ops += 1;
                    }
                    _ => {}
                }
            }
        }
    }
    let mut sos_calls = 0usize;
    for (stem, clean, explicit) in &btd_refs {
        let found = resolver
            .load_btd_table(vfs, clean)
            .map_err(|e| format!("0x20 {clean} in {stem}: {e}"))?;
        if found.is_some() {
            sos_calls += 1;
        } else if *explicit {
            return Err(format!("0x20 SOS_TALK in {stem} references missing BTD {clean:?}").into());
        }
    }

    println!(
        "  [OK] Gen 1.0 MotionPortrait v1 (.mpb + .tga): {}/{} rigs parsed & evaluated ({total_gims} .gim layers, {total_meshes} meshes, 100% pass)",
        rigs.len(),
        rigs.len()
    );
    println!(
        "  [OK] Gen 1.0 S.O.S. / MP bindings verified: {sos_calls} 0x20 SOS_TALK -> .btd refs, {mp_ops} 0x66/67/6a/6b MP ops (errors=0)"
    );
    Ok(())
}

fn verify_motionportrait_funi_on_vfs(
    vfs: &mut MountedVfs,
) -> Result<(), Box<dyn std::error::Error>> {
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();
    let mut resolver = SceneAssetResolver::index(vfs);
    let funi_entries = resolver.funi_entries().to_vec();
    if funi_entries.is_empty() {
        return Err("no Gen 2.0b .funi 3D Union archives found in seekmap".into());
    }

    // 1. Parse Actor.csv / Scene.csv union binding tables
    let csv_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            (n == "actor.csv" || n == "scene.csv") && p.contains("union")
        })
        .cloned()
        .collect();
    let mut csv_rows = 0usize;
    for entry in &csv_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let tbl = UnionBindingTable::parse(&raw)
            .map_err(|e| format!("failed to parse {}: {e}", entry.path))?;
        csv_rows += tbl.rows.len();
    }
    println!(
        "  [OK] Union CSV manifests: {}/{} parsed ({csv_rows} ON,ACTOR/SCENE/UNIT directives)",
        csv_entries.len(),
        csv_entries.len()
    );

    // 2. Parse 100% of .funi archives and every embedded FSKL, FMDL v2, FMOT, and GIM!
    let mut total_fskl = 0usize;
    let mut total_fmdl = 0usize;
    let mut total_fmot = 0usize;
    let mut total_gim = 0usize;
    let mut external_refs = 0usize;
    let mut total_verts = 0usize;
    let mut total_tris = 0usize;
    let mut rigs_evaluated = 0usize;
    let mut eval_meshes = 0usize;

    for entry in &funi_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let funi = FuniArchive::parse(&raw)
            .map_err(|e| format!("failed to parse .funi {}: {e}", entry.path))?;
        let mut has_skl = false;
        let mut has_mdl = false;
        let mut sampled_fmot_in_funi = 0usize;

        for (idx, sub) in funi.entries.iter().enumerate() {
            // Skip 0-byte external/shared asset placeholders (e.g. shared body GIM references)
            if sub.size == 0 {
                external_refs += 1;
                continue;
            }
            let bytes = funi
                .entry_bytes(idx)
                .ok_or_else(|| format!("missing sub-entry #{idx} in {}", entry.path))?;
            match sub.kind {
                FuniEntryKind::Fskl => {
                    let skl = FsklSkeleton::parse(bytes).map_err(|e| {
                        format!("failed to parse FSKL {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if skl.bones.is_empty() || skl.topological_order().len() != skl.bones.len() {
                        return Err(format!("invalid FSKL {} in {}", sub.name, entry.path).into());
                    }
                    total_fskl += 1;
                    has_skl = true;
                }
                FuniEntryKind::Fmdl => {
                    let mdl = FmdlModel::parse(bytes).map_err(|e| {
                        format!("failed to parse FMDL {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if mdl.vertices.is_empty() || mdl.batches.is_empty() {
                        return Err(format!("empty FMDL {} in {}", sub.name, entry.path).into());
                    }
                    for v in &mdl.vertices {
                        if !v.position[0].is_finite()
                            || !v.position[1].is_finite()
                            || !v.position[2].is_finite()
                            || !v.uv[0].is_finite()
                            || !v.uv[1].is_finite()
                        {
                            return Err(format!(
                                "non-finite vertex in FMDL {} ({})",
                                sub.name, entry.path
                            )
                            .into());
                        }
                    }
                    for b in &mdl.batches {
                        if b.triangles.len() % 3 != 0 {
                            return Err(format!(
                                "non-triangle batch in FMDL {} ({})",
                                sub.name, entry.path
                            )
                            .into());
                        }
                        for &ti in &b.triangles {
                            if (ti as usize) >= b.batch_vertices.len() {
                                return Err(format!(
                                    "OOB triangle index in FMDL {} ({})",
                                    sub.name, entry.path
                                )
                                .into());
                            }
                        }
                        total_tris += b.triangles.len() / 3;
                    }
                    total_verts += mdl.vertices.len();
                    total_fmdl += 1;
                    has_mdl = true;
                }
                FuniEntryKind::Fmot => {
                    let clip = FmotClip::parse(bytes).map_err(|e| {
                        format!("failed to parse FMOT {} in {}: {e}", sub.name, entry.path)
                    })?;
                    // Sample start/mid/end on first 8 clips per .funi to keep verification brisk yet thorough
                    if sampled_fmot_in_funi < 8 {
                        let dur = clip.duration_seconds();
                        for t in [0.0f32, dur * 0.5, dur] {
                            for sample in clip.sample_pose(t, false).values() {
                                for v in [
                                    sample.pos[0],
                                    sample.pos[1],
                                    sample.pos[2],
                                    sample.rot_deg[0],
                                    sample.rot_deg[1],
                                    sample.rot_deg[2],
                                    sample.scale[0],
                                    sample.scale[1],
                                    sample.scale[2],
                                ]
                                .into_iter()
                                .flatten()
                                {
                                    if !v.is_finite() {
                                        return Err(format!(
                                            "non-finite FMOT sample in {} ({})",
                                            sub.name, entry.path
                                        )
                                        .into());
                                    }
                                }
                            }
                        }
                        sampled_fmot_in_funi += 1;
                    }
                    total_fmot += 1;
                }
                FuniEntryKind::Gim => {
                    let img = decode_gim(bytes).map_err(|e| {
                        format!("failed to decode GIM {} in {}: {e}", sub.name, entry.path)
                    })?;
                    if img.width == 0 || img.height == 0 {
                        return Err(format!("0x0 GIM {} in {}", sub.name, entry.path).into());
                    }
                    total_gim += 1;
                }
                _ => {}
            }
        }

        // Assemble and evaluate every complete 3D rig (FSKL + FMDL) in this .funi archive
        if has_skl && has_mdl {
            if let Some((_name, mut inst, _textures, _mot)) = resolver
                .load_funi_entry_rig(vfs, entry, None)
                .map_err(|e| format!("failed to assemble .funi rig {}: {e}", entry.path))?
            {
                inst.set_viewport(40.0, -24.0, 400.0, 320.0);
                inst.set_head_pose(1.0, -1.5, 0.5, 0);
                inst.set_mouth_open(0.6);
                inst.update(0.15);
                let meshes = inst.evaluate_meshes();
                if meshes.is_empty() {
                    return Err(format!(".funi rig {} evaluated 0 meshes", entry.path).into());
                }
                validate_evaluated_render_meshes(&entry.name, &meshes)?;
                eval_meshes += meshes.len();
                rigs_evaluated += 1;
            }
        }
    }

    println!(
        "  [OK] Gen 2.0b .funi 3D Union archives: {}/{} parsed (FSKL={total_fskl}, FMDL v2={total_fmdl} [{total_verts} verts, {total_tris} tris], FMOT={total_fmot}, GIM={total_gim}, external_refs={external_refs}, 100% pass)",
        funi_entries.len(),
        funi_entries.len()
    );
    println!(
        "  [OK] Assembled & evaluated {rigs_evaluated} .funi 3D rigs ({eval_meshes} skinned meshes, 0 NaNs, 100% pass)"
    );

    // 3. Cross-verify OP 1700..1706 S.O.S. II bindings across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op1700_menus = 0usize;
    let mut op1700_targets = 0usize;
    let mut op170x_ops = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            match (insn.opcode, &insn.operands) {
                (1700, ObjOperands::Sos2TopicMenu { groups }) => {
                    for g in groups {
                        for o in &g.options {
                            if (o.target_insn as usize) >= n {
                                return Err(format!(
                                    "OOB OP 1700 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                    o.target_insn, insn.index
                                )
                                .into());
                            }
                            op1700_targets += 1;
                        }
                    }
                    op1700_menus += 1;
                }
                (1701..=1706, _) => {
                    op170x_ops += 1;
                }
                _ => {}
            }
        }
    }
    println!(
        "  [OK] Gen 2.0b S.O.S. II script bindings verified: {op1700_menus} OP 1700 topic menus ({op1700_targets} jump targets), {op170x_ops} OP 1701..1706 actor/camera ops (errors=0)"
    );
    Ok(())
}

fn validate_evaluated_render_meshes(
    context: &str,
    meshes: &[ogw_motionportrait::RenderMesh],
) -> Result<(), Box<dyn std::error::Error>> {
    for m in meshes {
        if m.positions.len() != m.depths.len() || m.positions.len() != m.uvs.len() {
            return Err(format!(
                "{context} mesh {} attribute length mismatch (pos={}, depth={}, uv={})",
                m.name,
                m.positions.len(),
                m.depths.len(),
                m.uvs.len()
            )
            .into());
        }
        if m.indices.len() % 3 != 0 {
            return Err(format!("{context} mesh {} indices not a multiple of 3", m.name).into());
        }
        if !m.opacity.is_finite()
            || m.positions
                .iter()
                .any(|p| !p[0].is_finite() || !p[1].is_finite())
            || m.depths.iter().any(|d| !d.is_finite())
            || m.uvs.iter().any(|u| !u[0].is_finite() || !u[1].is_finite())
        {
            return Err(format!("{context} mesh {} produced non-finite attributes", m.name).into());
        }
        for &idx in &m.indices {
            if (idx as usize) >= m.positions.len() {
                return Err(format!(
                    "{context} mesh {} index {idx} out of range ({})",
                    m.name,
                    m.positions.len()
                )
                .into());
            }
        }
    }
    Ok(())
}

fn verify_anohana_gmo_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let graph_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK")?;
    let graph_cpk = CpkArchive::parse(&graph_bytes)?;
    let mut gmo_ok = 0usize;
    let mut gmo_embedded_gims = 0usize;
    for entry in graph_cpk.entries() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".gmo") {
            continue;
        }
        let raw = graph_cpk.read_entry_decompressed(&graph_bytes, entry)?;
        let gmo =
            GmoFile::parse(&raw).map_err(|e| format!("GRAPH.CPK/{}: {e}", entry.file_name))?;
        for (gname, gbytes) in gmo.embedded_gim_images() {
            let img = decode_gim(gbytes)
                .map_err(|e| format!("GRAPH.CPK/{}/{gname}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 embedded GIM in {}: {gname}", entry.file_name).into());
            }
            gmo_embedded_gims += 1;
        }
        gmo_ok += 1;
    }

    let script_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
    let script_cpk = CpkArchive::parse(&script_bytes)?;
    let mut choreo_ok = 0usize;
    let mut choreo_lines = 0usize;
    for entry in script_cpk.entries() {
        let low = entry.file_name.to_ascii_lowercase();
        if low.starts_with("3d_start_") || low.starts_with("ano3d_") {
            let raw = script_cpk.read_entry_decompressed(&script_bytes, entry)?;
            let parsed = Ano3dScript::parse(&raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", entry.file_name))?;
            choreo_lines += parsed.voice_cues.len();
            choreo_ok += 1;
        }
    }

    println!(
        "  [OK] CpkAno 3D .gmo models/motions: {gmo_ok} parsed ({gmo_embedded_gims} embedded GIMs decoded), {choreo_ok} 3d_start_*/ano3d_* choreography scripts ({choreo_lines} voice cues, 100% pass)"
    );
    Ok(())
}

fn verify_toaru_lbd_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let data_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
    let data_cpk = CpkArchive::parse(&data_bytes)?;
    let mut lbd_ok = 0usize;
    let mut mtn_ok = 0usize;
    let mut gim_ok = 0usize;
    let mut total_drawables = 0usize;
    let mut total_meshes_eval = 0usize;
    let mut versions = BTreeSet::new();
    for entry in data_cpk.entries() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".lbd") {
            continue;
        }
        let raw = data_cpk.read_entry_decompressed(&data_bytes, entry)?;
        let lbd =
            LbdBundle::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
        let moc = Arc::new(
            lbd.parse_moc()
                .map_err(|e| format!("DATA.cpk/{} moc: {e}", entry.file_name))?,
        );
        versions.insert(moc.version);
        total_drawables += moc.drawables.len();
        let mut inst = Live2dModelInstance::new(Arc::clone(&moc));
        let meshes = inst.evaluate_meshes();
        if meshes.is_empty() {
            return Err(format!("LBD {} evaluated 0 visible meshes", entry.file_name).into());
        }
        total_meshes_eval += meshes.len();
        let motions = lbd
            .parse_motions()
            .map_err(|e| format!("DATA.cpk/{} motions: {e}", entry.file_name))?;
        for clip in motions {
            inst.play_motion(Arc::new(clip), false);
            inst.update(0.1);
            let _ = inst.evaluate_meshes();
            mtn_ok += 1;
        }
        for (gi, gbytes) in lbd.gim_atlases().iter().enumerate() {
            let img = decode_gim(gbytes)
                .map_err(|e| format!("DATA.cpk/{} gim#{gi}: {e}", entry.file_name))?;
            if img.width == 0 || img.height == 0 {
                return Err(format!("0x0 LBD GIM {}#{gi}", entry.file_name).into());
            }
            gim_ok += 1;
        }
        lbd_ok += 1;
    }
    println!(
        "  [OK] CpkSsb Live2D .lbd bundles: {lbd_ok} bundles ({lbd_ok} .moc [versions={versions:?}, drawables={total_drawables}, eval_meshes={total_meshes_eval}], {mtn_ok} .mtn, {gim_ok} .gim, 100% pass)"
    );
    Ok(())
}

fn verify_live2d_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().generation == EngineGeneration::CpkSsb {
        return verify_toaru_lbd_on_vfs(vfs);
    }
    let map = vfs.seekmap().ok_or("disc has no seekmap")?.clone();

    let moc_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".moc") || low.ends_with(".moc.gz")
        })
        .cloned()
        .collect();
    let mtn_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.ends_with(".mtn") || low.ends_with(".mtn.gz")
        })
        .cloned()
        .collect();
    let hit_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            low.starts_with("hit") && low.ends_with(".txt")
        })
        .cloned()
        .collect();
    let tex_entries: Vec<_> = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            p.contains("live2d_texture") && (n.ends_with(".gim") || n.ends_with(".gim.gz"))
        })
        .cloned()
        .collect();
    let global_mtn_count = map
        .leaf_entries()
        .filter(|e| {
            let p = e.path.to_ascii_lowercase();
            let n = e.name.to_ascii_lowercase();
            p.contains("live2d_motion") && (n.ends_with(".mtn") || n.ends_with(".mtn.gz"))
        })
        .count();

    if moc_entries.is_empty() && mtn_entries.is_empty() {
        return Err("no Live2D .moc or .mtn assets found on this disc".into());
    }

    // 1. Parse and evaluate 100% of .moc models (default pose + parameter sweeps)
    let mut parsed_models: Vec<Arc<MocModel>> = Vec::with_capacity(moc_entries.len());
    let mut total_deformers = 0usize;
    let mut total_drawables = 0usize;
    let mut total_meshes_eval = 0usize;
    let mut versions = BTreeSet::new();

    for entry in &moc_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let model = Arc::new(
            MocModel::parse(&raw)
                .map_err(|err| format!("failed to parse .moc {}: {err}", entry.path))?,
        );
        versions.insert(model.version);
        total_deformers += model.deformers.len();
        total_drawables += model.drawables.len();

        // Check Explorer texture inference finds enough sheets for standalone previewing
        let inferred =
            infer_live2d_textures_for_model(&entry.name, &tex_entries, model.texture_count);
        if inferred.len() < model.texture_count {
            return Err(format!(
                "inferred only {} textures for {} (needs {})",
                inferred.len(),
                entry.name,
                model.texture_count
            )
            .into());
        }

        // Evaluate default pose + extreme parameter sweeps
        let mut inst = Live2dModelInstance::new(Arc::clone(&model));
        for pass in 0..3 {
            match pass {
                0 => inst.reset_params_to_default(),
                1 => {
                    for pid in [
                        "PARAM_ANGLE_X",
                        "PARAM_ANGLE_Y",
                        "PARAM_ANGLE_Z",
                        "PARAM_EYE_L_OPEN",
                        "PARAM_EYE_R_OPEN",
                        "PARAM_MOUTH_OPEN_Y",
                    ] {
                        if let Some(pidx) = model.find_param_index(pid) {
                            inst.set_param_by_index(pidx, model.params[pidx].min);
                        }
                    }
                }
                _ => {
                    for pid in [
                        "PARAM_ANGLE_X",
                        "PARAM_ANGLE_Y",
                        "PARAM_ANGLE_Z",
                        "PARAM_EYE_L_OPEN",
                        "PARAM_EYE_R_OPEN",
                        "PARAM_MOUTH_OPEN_Y",
                    ] {
                        if let Some(pidx) = model.find_param_index(pid) {
                            inst.set_param_by_index(pidx, model.params[pidx].max);
                        }
                    }
                }
            }
            let meshes = inst.evaluate_meshes();
            if meshes.is_empty() {
                return Err(format!("model {} evaluated 0 visible meshes", entry.path).into());
            }
            let mut prev_order = i32::MIN;
            for m in &meshes {
                if m.draw_order < prev_order {
                    return Err(format!(
                        "model {} DrawMesh list not sorted by draw_order",
                        entry.path
                    )
                    .into());
                }
                prev_order = m.draw_order;
                if !m.opacity.is_finite()
                    || m.positions
                        .iter()
                        .any(|p| !p[0].is_finite() || !p[1].is_finite())
                    || m.uvs.iter().any(|u| !u[0].is_finite() || !u[1].is_finite())
                {
                    return Err(format!(
                        "model {} mesh {} produced non-finite coordinates",
                        entry.path, m.id
                    )
                    .into());
                }
            }
            total_meshes_eval += meshes.len();
        }
        parsed_models.push(model);
    }

    // 2. Parse and evaluate 100% of .mtn motions (both live2d_motion and script-local .mtn)
    let mut total_curves = 0usize;
    let mut sample_inst = parsed_models
        .first()
        .map(|m| Live2dModelInstance::new(Arc::clone(m)));
    for entry in &mtn_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let clip = Arc::new(
            MotionClip::parse(&raw)
                .map_err(|err| format!("failed to parse .mtn {}: {err}", entry.path))?,
        );
        total_curves += clip.curves.len();
        let dur = clip.duration_secs();
        for t in [0.0f32, dur * 0.5, dur] {
            for (_, val) in clip.sample_all(t, false) {
                if !val.is_finite() {
                    return Err(format!("non-finite sampled value in {}", entry.path).into());
                }
            }
        }
        if let Some(ref mut inst) = sample_inst {
            inst.play_motion(clip, false);
            inst.update(0.1);
            let _ = inst.evaluate_meshes();
        }
    }

    // 3. Parse 100% of hit*.txt interaction masks
    let mut hit_active_cells = 0usize;
    for entry in &hit_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let mask = HitMask::parse(&raw)
            .map_err(|err| format!("failed to parse hit file {}: {err}", entry.path))?;
        if mask.width == 0 || mask.height == 0 {
            return Err(format!("empty hit mask: {}", entry.path).into());
        }
        let _ = mask.hit_test_normalized(0.5, 0.5);
        hit_active_cells += mask.active_count();
    }

    // 4. Decode 100% of live2d_texture .gim atlases
    for entry in &tex_entries {
        let raw = vfs.read_seekmap_entry(entry)?;
        let dec = ogw_vfs::maybe_gunzip(&raw)?;
        let img = decode_gim(&dec)
            .map_err(|err| format!("failed to decode Live2D texture {}: {err}", entry.path))?;
        if img.width == 0 || img.height == 0 {
            return Err(format!("0x0 Live2D texture: {}", entry.path).into());
        }
    }

    // 5. Cross-verify 100% of OP 1500 / OP 1080 subcmd 2/4/16 script asset bindings across all scripts
    let mut host = VfsScriptHost::open(vfs)?;
    let n_scripts = host.resolved_scripts().len();
    let mut op1500_loads = 0usize;
    let mut op1500_motions = 0usize;
    for sid in 0..n_scripts {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host.parse_obj(sid)?;
        for insn in &obj.instructions {
            if let (
                1500 | 1080,
                ObjOperands::Live2dCommand {
                    subcmd,
                    slot,
                    args_u32,
                    ..
                },
            ) = (insn.opcode, &insn.operands)
            {
                match *subcmd {
                    2 => {
                        let mc = *slot as usize;
                        if mc == 0 || args_u32.len() <= mc {
                            return Err(format!(
                                "invalid OP 1500 subcmd 2 in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                        let mut p = mc + 1;
                        for m in 0..mc {
                            let mid = args_u32[m] as usize;
                            let model = parsed_models.get(mid).ok_or_else(|| {
                                format!(
                                    "OP 1500 subcmd 2 model_id {mid} out of range ({}) in #{sid} ({stem})[{}]",
                                    parsed_models.len(),
                                    insn.index
                                )
                            })?;
                            let tc =
                                *args_u32.get(p).ok_or("truncated subcmd 2 tex_count")? as usize;
                            p += 1;
                            if tc < model.texture_count {
                                return Err(format!(
                                    "OP 1500 subcmd 2 binds {tc} textures for model #{mid} (needs {}) in #{sid} ({stem})[{}]",
                                    model.texture_count, insn.index
                                )
                                .into());
                            }
                            for t in 0..tc {
                                let tid = *args_u32.get(p + t).ok_or("truncated subcmd 2 tex_id")?
                                    as usize;
                                if tid >= tex_entries.len() {
                                    return Err(format!(
                                        "OP 1500 subcmd 2 tex_id {tid} out of range ({}) in #{sid} ({stem})[{}]",
                                        tex_entries.len(),
                                        insn.index
                                    )
                                    .into());
                                }
                            }
                            p += tc;
                        }
                        op1500_loads += 1;
                    }
                    4 | 16 => {
                        let mid = args_u32.first().copied().unwrap_or(0) as usize;
                        if mid >= global_mtn_count {
                            return Err(format!(
                                "OP 1500 subcmd {subcmd} motion_id {mid} out of range ({global_mtn_count}) in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                        op1500_motions += 1;
                    }
                    _ => {}
                }
            }
        }
    }

    println!(
        "  [OK] Live2D .moc models: {}/{} parsed & evaluated (versions={versions:?}, deformers={total_deformers}, drawables={total_drawables}, eval_meshes={total_meshes_eval}, 100% pass)",
        moc_entries.len(),
        moc_entries.len(),
    );
    println!(
        "  [OK] Live2D .mtn motions: {}/{} parsed & evaluated (global={global_mtn_count}, script_local={}, curves={total_curves}, 100% pass)",
        mtn_entries.len(),
        mtn_entries.len(),
        mtn_entries.len().saturating_sub(global_mtn_count),
    );
    println!(
        "  [OK] Live2D textures & hit masks: {}/{} .gim atlases decoded, {}/{} hit*.txt parsed (active_cells={hit_active_cells}), OP 1500/1080 script bindings verified (loads={op1500_loads}, motions={op1500_motions}, errors=0)",
        tex_entries.len(),
        tex_entries.len(),
        hit_entries.len(),
        hit_entries.len(),
    );

    Ok(())
}

fn verify_scripts_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    if vfs.features().is_loose_filesystem {
        return verify_gen10_scripts_on_vfs(vfs);
    }
    if vfs.features().generation == EngineGeneration::CpkAno {
        return verify_cpk_ano_scripts_on_vfs(vfs);
    }
    if vfs.features().generation == EngineGeneration::CpkSsb {
        return verify_cpk_ssb_scripts_on_vfs(vfs);
    }
    let mut host = VfsScriptHost::open(vfs)?;
    let script_count = host.resolved_scripts().len();
    let tables = host.tables().clone();

    // 1. Report environment config & text tables
    if let Some(ref env) = tables.envpsp {
        println!(
            "  [OK] envpsp.dat parsed (ver={}, active_id={}, disc_flags={:?}, install_msgs={}, ui_strings={})",
            env.version,
            env.active_disc_id(),
            env.disc_flags,
            env.install_messages.len(),
            env.ui_strings.len()
        );
    } else if let Some(ref f1) = tables.flist_umd {
        println!(
            "  [OK] Gen 1.1 flist parsed (1flist={}, 3flist={}, utf8={}, utf16={}, charas={}, places={}, items={})",
            f1.paths.len(),
            tables.flist_install.as_ref().map(|f| f.paths.len()).unwrap_or(0),
            tables.utf8_table.as_ref().map(|t| t.lines.len()).unwrap_or(0),
            tables.utf16_table.as_ref().map(|t| t.lines.len()).unwrap_or(0),
            tables.chara_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.place_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.item_list.as_ref().map(|t| t.entries.len()).unwrap_or(0),
        );
    }
    println!(
        "  [OK] first.dat/text tables (scripts={}, selist={}, loadscriptimage={})",
        tables.script_list.entries.len(),
        tables
            .se_list
            .as_ref()
            .map(|s| s.entries.len())
            .unwrap_or(0),
        tables
            .load_script_image
            .as_ref()
            .map(|l| l.entries.len())
            .unwrap_or(0),
    );
    if !tables.hint_mails.is_empty()
        || !tables.pamphlet_phases.is_empty()
        || !tables.stamps.is_empty()
    {
        println!(
            "  [OK] Gen 2.0b RES.DAT CSV tables (charas={}, items={}, hint_mails={}, pamphlet_phases={}, stamps={})",
            tables.chara_names.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.item_list.as_ref().map(|t| t.entries.len()).unwrap_or(0),
            tables.hint_mails.len(),
            tables.pamphlet_phases.len(),
            tables.stamps.len(),
        );
    }
    if tables.vl_flags.is_some() || tables.map_settings.is_some() || !tables.map_csvs.is_empty() {
        println!(
            "  [OK] Gen 2.0c tables (vl_flags={}, map_settings={}, map_csvs={})",
            tables
                .vl_flags
                .as_ref()
                .map(|v| v.entries.len())
                .unwrap_or(0),
            tables
                .map_settings
                .as_ref()
                .map(|s| s.values.len())
                .unwrap_or(0),
            tables.map_csvs.len(),
        );
    }

    // 2. Parse, disassemble, lower to IR, and cross-reference 100% of .obj.gz + voicepacks
    let zz1 = host.zz1().clone();
    let zz2 = host.zz2().clone();
    let zz3 = host.zz3().clone();

    if zz1.entries.len() != script_count {
        return Err(format!(
            "zz1.tmp count ({}) != resolved script count ({script_count})",
            zz1.entries.len()
        )
        .into());
    }

    let mut total_insns = 0usize;
    let mut total_dialogues = 0usize;
    let mut total_ruby = 0usize;
    let mut total_vp_files = 0usize;
    let mut total_vp_entries = 0usize;
    let mut total_footers_ok = 0usize;
    let mut unique_opcodes = BTreeSet::new();
    let mut observed_zz2_positions: Vec<(u32, u32)> = Vec::new();
    let mut observed_zz3: Vec<(u32, u32)> = Vec::new();
    let gen = host.generation();

    for sid in 0..script_count {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let obj = host
            .parse_obj(sid)
            .map_err(|e| format!("failed to parse script #{sid} ({stem}): {e}"))?;

        if matches!(gen, EngineGeneration::Gen2_2 | EngineGeneration::Gen3_0) {
            if obj.source_lines.len() != obj.instructions.len() || obj.source_filename.is_none() {
                return Err(format!(
                    "missing or invalid {gen:?} footer in #{sid} ({stem}): lines={}, insns={}, filename={:?}",
                    obj.source_lines.len(),
                    obj.instructions.len(),
                    obj.source_filename
                )
                .into());
            }
            total_footers_ok += 1;
        }

        let expected_cnt = zz1.entries[sid] as usize;
        if obj.instructions.len() != expected_cnt {
            return Err(format!(
                "zz1 mismatch on script #{sid} ({stem}): expected {expected_cnt} insns, got {}",
                obj.instructions.len()
            )
            .into());
        }

        // Verify jump targets & cross-reference zz2/zz3
        let n = obj.instructions.len();
        for insn in &obj.instructions {
            unique_opcodes.insert(insn.opcode);
            match (insn.opcode, &insn.operands) {
                (100, ObjOperands::Dialogue { parsed, .. }) => {
                    total_dialogues += 1;
                    if parsed.has_ruby() {
                        total_ruby += 1;
                    }
                    observed_zz3.push((sid as u32, insn.index as u32));
                }
                (101, ObjOperands::ChoiceMenu { options, .. })
                    if matches!(
                        gen,
                        EngineGeneration::Gen1_1b
                            | EngineGeneration::Gen2_2
                            | EngineGeneration::Gen3_0
                    ) =>
                {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 101 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (1006, ObjOperands::TimedChoice { options, .. })
                    if gen == EngineGeneration::Gen2_2 =>
                {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for (tgt, _, _) in options {
                        if (*tgt as usize) >= n {
                            return Err(format!(
                                "OOB OP 1006 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                                insn.index
                            )
                            .into());
                        }
                    }
                }
                (1008, _) if gen == EngineGeneration::Gen2_2 => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                }
                (103, ObjOperands::ChoiceMenu { options, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 103 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (105, ObjOperands::ChoiceMenu { options, .. }) => {
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 105 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (107, ObjOperands::ChoiceMenu { options, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 107 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                (1300, ObjOperands::Sos2ItemHint { subcmd: 2, .. }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                }
                (1700, ObjOperands::Sos2TopicMenu { groups }) => {
                    for g in groups {
                        for opt in &g.options {
                            if (opt.target_insn as usize) >= n {
                                return Err(format!(
                                    "OOB OP 1700 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                    opt.target_insn, insn.index
                                )
                                .into());
                            }
                        }
                    }
                }
                (702, ObjOperands::SingleU32(tgt)) => {
                    if (*tgt as usize) >= n {
                        return Err(format!(
                            "OOB OP 702 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
                (703, ObjOperands::SingleU32(tgt_script)) => {
                    if (*tgt_script as usize) >= script_count {
                        return Err(format!(
                            "OOB OP 703 script target {tgt_script} >= {script_count} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
                (1301, ObjOperands::OisChoice { options }) => {
                    observed_zz2_positions.push((sid as u32, insn.index as u32));
                    for opt in options {
                        if (opt.target_insn as usize) >= n {
                            return Err(format!(
                                "OOB OP 1301 jump target {} >= {n} in #{sid} ({stem})[{}]",
                                opt.target_insn, insn.index
                            )
                            .into());
                        }
                    }
                }
                _ => {}
            }
        }

        // Lower to unified IR and verify 1:1 instruction count preservation
        let ir = IrScript::lower(&obj, Some(sid), Some(stem.clone()));
        if ir.instructions.len() != obj.instructions.len() {
            return Err(format!("IR lowering length mismatch in #{sid} ({stem})").into());
        }
        total_insns += obj.instructions.len();

        // Parse companion voicepack
        let vp = host
            .parse_voicepack(sid)
            .map_err(|e| format!("failed to parse voicepack for #{sid} ({stem}): {e}"))?;
        match vp {
            Some(pack) => {
                total_vp_files += 1;
                total_vp_entries += pack.len();
            }
            None => {
                return Err(format!("missing companion voicepack for #{sid} ({stem})").into());
            }
        }
    }

    let expected_zz2_positions: Vec<(u32, u32)> =
        zz2.records.iter().map(|r| (r[0], r[1])).collect();
    if observed_zz2_positions != expected_zz2_positions {
        return Err(format!(
            "zz2.tmp cross-reference mismatch: observed {} choice positions vs {} in zz2.tmp",
            observed_zz2_positions.len(),
            expected_zz2_positions.len()
        )
        .into());
    }
    if observed_zz3 != zz3.records {
        return Err(format!(
            "zz3.tmp cross-reference mismatch: observed {} dialogue lines vs {} in zz3.tmp",
            observed_zz3.len(),
            zz3.records.len()
        )
        .into());
    }

    println!(
        "  [OK] Parsed & lowered {script_count}/{script_count} .obj.gz scripts ({total_insns} insns, {} unique opcodes, {} footers, 0 unknown, 0 errors)",
        unique_opcodes.len(),
        total_footers_ok,
    );
    println!(
        "  [OK] Cross-referenced zz1 ({script_count}), zz2 ({} choices), zz3 ({total_dialogues} dialogues, {total_ruby} with ruby) — 100% exact",
        zz2.records.len()
    );
    println!(
        "  [OK] Parsed {total_vp_files}/{script_count} companion voicepacks ({total_vp_entries} .wav.vol lip-sync entries, 100% pass)"
    );

    // 3. Headless ScriptVm dry-run smoke test starting from STARTPOINT / AASTARTPOINT
    let smoke = host.run_headless_smoke_test(32)?;
    if !smoke.save_state_roundtrip_ok {
        return Err("headless ScriptVm save-state JSON round-trip check failed".into());
    }
    println!(
        "  [OK] Headless VM smoke test from {} (#{}): {} steps, scripts_visited={:?}, dialogues={}, choices={}, bgm={}, layers={}, read_tracked={}, save_roundtrip=ok, final={}",
        smoke.start_script_name,
        smoke.start_script_id,
        smoke.steps_executed,
        smoke.scripts_visited,
        smoke.dialogues_seen,
        smoke.choices_seen,
        smoke.bgm_events,
        smoke.layer_events,
        smoke.read_messages_recorded,
        smoke.final_yield
    );

    Ok(())
}

fn verify_gen10_scripts_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let smoke = {
        let mut host = VfsScriptHost::open(vfs)?;
        let script_count = host.resolved_scripts().len();
        if script_count == 0 {
            return Err("no Gen 1.0 data/script/s_*.dat scripts found".into());
        }

        let mut total_insns = 0usize;
        let mut total_dialogues = 0usize;
        let mut unique_opcodes = BTreeSet::new();
        for sid in 0..script_count {
            let stem = host.resolved_scripts()[sid].stem.clone();
            let obj = host
                .parse_obj_v1(sid)
                .map_err(|e| format!("failed to parse Gen 1.0 script #{sid} ({stem}): {e}"))?;
            let n = obj.instructions.len();
            for insn in &obj.instructions {
                unique_opcodes.insert(insn.opcode);
                if insn.opcode == 0x01 && insn.text.as_deref().is_some_and(|t| !t.trim().is_empty())
                {
                    total_dialogues += 1;
                }
                if let Some(tgt) = insn.target_index {
                    if tgt >= n {
                        return Err(format!(
                            "OOB Gen 1.0 jump target {tgt} >= {n} in #{sid} ({stem})[{}]",
                            insn.index
                        )
                        .into());
                    }
                }
            }
            let ir = obj.to_ir(Some(sid), Some(stem.clone()));
            if ir.instructions.len() != obj.instructions.len() {
                return Err(
                    format!("Gen 1.0 IR lowering length mismatch in #{sid} ({stem})").into(),
                );
            }
            total_insns += n;
        }

        println!(
            "  [OK] Parsed & lowered {script_count}/{script_count} Gen 1.0 OBJ\\0 scripts ({total_insns} insns, {total_dialogues} dialogues, {} unique opcodes, 0 unknown, 0 errors)",
            unique_opcodes.len()
        );

        host.run_headless_smoke_test(32)?
    };

    // Parse 100% of data/mp/*.btd S.O.S. topic tables and data/map/map*.bin tables
    let btd_files: Vec<String> = vfs
        .list_usrdir_files("data/mp/")
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".btd"))
        .map(|f| f.path)
        .collect();
    let mut btd_groups = 0usize;
    let mut btd_choices = 0usize;
    for p in &btd_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let tbl = BtdTopicTable::parse(&raw).map_err(|e| format!("BTD parse {p}: {e}"))?;
        btd_groups += tbl.groups.len();
        btd_choices += tbl.groups.iter().map(|g| g.choices.len()).sum::<usize>();
    }
    let map_files: Vec<String> = vfs
        .list_usrdir_files("data/map/")
        .into_iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".bin"))
        .map(|f| f.path)
        .collect();
    let mut map_events = 0usize;
    for p in &map_files {
        let raw = vfs.umd_mut().read_file(p)?;
        let tbl = YakusokuMapTable::parse(&raw);
        map_events += tbl.events.len();
    }
    println!(
        "  [OK] Parsed {}/{} S.O.S. .btd tables ({btd_groups} groups, {btd_choices} choices) and {}/{} map*.bin tables ({map_events} hotspots)",
        btd_files.len(),
        btd_files.len(),
        map_files.len(),
        map_files.len()
    );

    if !smoke.save_state_roundtrip_ok {
        return Err("Gen 1.0 headless ScriptVm save-state JSON round-trip check failed".into());
    }
    println!(
        "  [OK] Headless VM smoke test from {} (#{}): {} steps, scripts_visited={:?}, dialogues={}, choices={}, save_roundtrip=ok, final={}",
        smoke.start_script_name,
        smoke.start_script_id,
        smoke.steps_executed,
        smoke.scripts_visited,
        smoke.dialogues_seen,
        smoke.choices_seen,
        smoke.final_yield
    );

    Ok(())
}

fn verify_cpk_ano_scripts_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let script_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
    let script_cpk = CpkArchive::parse(&script_bytes)?;

    let mut cmd_entries: Vec<(String, usize)> = Vec::new();
    let mut choreo_ok = 0usize;
    let mut choreo_cmds = 0usize;
    for (idx, entry) in script_cpk.entries().iter().enumerate() {
        let up = entry.file_name.to_ascii_uppercase();
        if let Some(stem) = up.strip_suffix("_CMD.DAT") {
            cmd_entries.push((stem.to_string(), idx));
        } else if up.starts_with("3D_START_") || up.starts_with("ANO3D_") {
            let raw = script_cpk.read_entry_decompressed(&script_bytes, entry)?;
            let parsed = Ano3dScript::parse(&raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", entry.file_name))?;
            choreo_cmds += parsed.voice_cues.len();
            choreo_ok += 1;
        }
    }
    cmd_entries.sort_by(|a, b| a.0.cmp(&b.0));
    let lookup_map: std::collections::HashMap<String, usize> = cmd_entries
        .iter()
        .enumerate()
        .map(|(sid, (stem, _))| (stem.clone(), sid))
        .collect();

    let mut total_insns = 0usize;
    let mut total_messages = 0usize;
    let mut total_ir = 0usize;
    for (sid, (stem, cmd_idx)) in cmd_entries.iter().enumerate() {
        let cmd_entry = &script_cpk.entries()[*cmd_idx];
        let cmd_raw = script_cpk.read_entry_decompressed(&script_bytes, cmd_entry)?;
        let ano = AnoScript::parse(&cmd_raw)
            .map_err(|e| format!("SCRIPT.cpk/{}: {e}", cmd_entry.file_name))?;
        let mes_name = format!("{stem}_MES.DAT");
        let mes = if let Some(mes_entry) = script_cpk.find(&mes_name) {
            let mes_raw = script_cpk.read_entry_decompressed(&script_bytes, mes_entry)?;
            AnoMesTable::parse(&mes_raw)
                .map_err(|e| format!("SCRIPT.cpk/{}: {e}", mes_entry.file_name))?
        } else {
            AnoMesTable {
                messages: Vec::new(),
            }
        };
        total_insns += ano.instructions.len();
        total_messages += mes.messages.len();
        let ir = ano.to_ir(&mes, sid, stem, &|target: &str| {
            lookup_map.get(&target.to_ascii_uppercase()).copied()
        });
        total_ir += ir.instructions.len();
    }

    // Verify AnoKeyTable, AnoMapTable, AnoUvTable
    let mut key_count = 0usize;
    let mut map_pins = 0usize;
    let mut uv_entries = 0usize;
    if let (Some(k_entry), Some(kn_entry), Some(kd_entry), Some(kf_entry)) = (
        script_cpk.find("ANO00_00_00_00_KEY.DAT"),
        script_cpk.find("dat_key.dat"),
        script_cpk.find("dat_key_doc.dat"),
        script_cpk.find("dat_key_flag.dat"),
    ) {
        let k_raw = script_cpk.read_entry_decompressed(&script_bytes, k_entry)?;
        let kn_raw = script_cpk.read_entry_decompressed(&script_bytes, kn_entry)?;
        let kd_raw = script_cpk.read_entry_decompressed(&script_bytes, kd_entry)?;
        let kf_raw = script_cpk.read_entry_decompressed(&script_bytes, kf_entry)?;
        let kt = AnoKeyTable::from_parts(&k_raw, &kn_raw, &kd_raw, &kf_raw)?;
        key_count = kt.keys.len();
    }
    if let Some(m_entry) = script_cpk.find("dat_map.dat") {
        let m_raw = script_cpk.read_entry_decompressed(&script_bytes, m_entry)?;
        map_pins = AnoMapTable::parse(&m_raw)?.pins.len();
    }
    if let Some(u_entry) = script_cpk.find("dat_uv.dat") {
        let u_raw = script_cpk.read_entry_decompressed(&script_bytes, u_entry)?;
        uv_entries = AnoUvTable::parse(&u_raw)?.entries.len();
    }

    println!(
        "  [OK] CpkAno scripts: {}/{} ANO*_CMD/MES parsed & lowered ({total_insns} insns, {total_messages} msgs, {total_ir} IR ops), {choreo_ok} 3d_start_*/ano3d_* ({choreo_cmds} voice cues)",
        cmd_entries.len(),
        cmd_entries.len(),
    );
    println!(
        "  [OK] CpkAno tables: AnoKeyTable({key_count} keys), AnoMapTable({map_pins} pins), AnoUvTable({uv_entries} rects)"
    );
    Ok(())
}

fn verify_cpk_ssb_scripts_on_vfs(vfs: &mut MountedVfs) -> Result<(), Box<dyn std::error::Error>> {
    let data_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
    let data_cpk = CpkArchive::parse(&data_bytes)?;
    let mut ssb_count = 0usize;
    let mut total_insns = 0usize;
    let mut total_dialogues = 0usize;
    for (sid, entry) in data_cpk.entries().iter().enumerate() {
        if !entry.file_name.to_ascii_lowercase().ends_with(".ssb") {
            continue;
        }
        let stem = entry
            .file_name
            .strip_suffix(".ssb")
            .or_else(|| entry.file_name.strip_suffix(".SSB"))
            .unwrap_or(&entry.file_name);
        let raw = data_cpk.read_entry_decompressed(&data_bytes, entry)?;
        let ssb =
            SsbScript::parse(&raw).map_err(|e| format!("DATA.cpk/{}: {e}", entry.file_name))?;
        let ir = ssb.to_ir(sid, stem);
        total_insns += ir.instructions.len();
        total_dialogues += ir
            .instructions
            .iter()
            .filter(|ins| matches!(ins.op, ogw_script::IrOp::ShowDialogue { .. }))
            .count();
        ssb_count += 1;
    }
    println!(
        "  [OK] CpkSsb scripts: {ssb_count}/{ssb_count} .ssb parsed & lowered ({total_insns} IR ops, {total_dialogues} dialogues, 100% pass)"
    );
    Ok(())
}

fn story_script(rt: &SceneRuntime) -> Option<usize> {
    let gen = rt.host().generation();
    let entry_id = rt.host().entry_script_id();
    let story_id = rt.host().first_story_script_id();
    if story_id != entry_id {
        Some(story_id)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0b {
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.to_ascii_uppercase().starts_with("A00_"))
            .map(|(idx, _)| idx)
    } else if gen == ogw_vfs::EngineGeneration::Gen2_0c {
        // Skip `_0000Index` developer jump menu on Gen 2.0c (*Haganai Portable*).
        rt.host()
            .resolved_scripts()
            .iter()
            .enumerate()
            .find(|(idx, r)| *idx != entry_id && !r.stem.eq_ignore_ascii_case("_0000Index"))
            .map(|(idx, _)| idx)
    } else if rt.host().resolved_scripts().len() > 1 {
        Some(if entry_id == 1 { 0 } else { 1 })
    } else {
        None
    }
}

fn cmd_diagnose(
    scene: SceneArgs,
    json_out: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut rt = scene.open(json_out.as_deref())?;
    rt.diagnostics_mut().retain_all_warnings(true);
    let story = if scene.script.is_none() {
        story_script(&rt)
    } else {
        None
    };
    let mut audio = NullAudioBackend::default();
    let mut total = 0;
    // Always run the requested script (or entry point), then a distinct story
    // script if available. A faulty entry point should not suppress the latter.
    for id in std::iter::once(None).chain(story.map(Some)) {
        let steps = if id.is_none() && story.is_some() {
            scene.steps.min(16)
        } else {
            scene.steps
        };
        let result = id
            .map_or(Ok(()), |id| rt.start_script_id(id))
            .map_err(Into::into)
            .and_then(|_| step_scene(&mut rt, steps, |rt| dispatch_audio_cues(rt, &mut audio)));
        match result {
            Ok(count) => total += count,
            Err(error) => {
                // The VM reports its own execution errors. Record host-side failures too.
                let message = error.to_string();
                if !rt
                    .diagnostics()
                    .warnings_and_errors()
                    .back()
                    .is_some_and(|e| e.message == message)
                {
                    rt.diagnostics_mut().emit(
                        DiagnosticSeverity::Error,
                        DiagnosticCategory::Vm,
                        "scene_error",
                        message,
                    );
                }
            }
        }
    }
    let report = rt.diagnostic_report();
    println!(
        "{} ({}) — {total} yields, {}#{} PC {} ({})",
        report.disc_id,
        report.generation,
        report.script_stem,
        report.script_id,
        report.pc,
        report.block
    );
    println!(
        "Decoded audio — {} BGM, {} SE, {} voice",
        audio.bgm_started, audio.se_started, audio.voice_started
    );
    println!(
        "Errors: {}   Warnings: {}",
        report.counters.errors, report.counters.warnings
    );
    print!("{}", issue_summary(&report.warnings_and_errors));
    if let Some(path) = json_out {
        std::fs::write(&path, serde_json::to_vec_pretty(&report)?)?;
        println!("Diagnostic report written to {}", path.display());
    }
    check_log(&rt)
}

fn issue_summary(events: &[DiagnosticEvent]) -> String {
    use std::cmp::Reverse;
    use std::fmt::Write;
    let mut groups = BTreeMap::new();
    for event in events {
        groups
            .entry((Reverse(event.severity), format!("{:?}", event.category)))
            .or_insert_with(BTreeMap::new)
            .entry(event.code.as_str())
            .and_modify(|(count, _)| *count += 1usize)
            .or_insert((1usize, event));
    }
    let mut out = String::new();
    for ((Reverse(severity), category), issues) in groups {
        let total: usize = issues.values().map(|(count, _)| count).sum();
        writeln!(out, "[{severity:?} / {category}] {total}").unwrap();
        let mut issues: Vec<_> = issues.into_iter().collect();
        issues.sort_by_key(|(_, (count, _))| Reverse(*count));
        for (code, (count, e)) in issues {
            writeln!(
                out,
                "  {count} × {code} — {}#{} PC {} — {}",
                e.script_stem, e.script_id, e.pc, e.message
            )
            .unwrap();
        }
    }
    out
}

fn cmd_scene_smoke(scene: SceneArgs) -> Result<(), Box<dyn std::error::Error>> {
    let mut rt = scene.open(None)?;
    let SceneArgs {
        path,
        script,
        steps,
        ..
    } = scene;
    let gen = rt.host().generation();
    println!(
        "Running SceneRuntime smoke test on {:?} ({gen:?}, steps={steps})...",
        path.file_name().unwrap_or_default()
    );

    // Verify resident first.dat/image_sharing UI atlas loads cleanly when present.
    let ui_atlases = rt.host().assets().ui_atlas_names().to_vec();
    let mut ui_loaded = 0usize;
    for candidate in ["sg_megwin", "sg_select", "sg_button"] {
        if rt.host_mut().load_ui_atlas(candidate)?.is_some() {
            ui_loaded += 1;
        }
    }
    if ui_loaded == 0 {
        for name in ui_atlases
            .iter()
            .filter(|n| {
                let low = n.to_ascii_lowercase();
                low.ends_with(".gim")
                    || low.ends_with(".gim.gz")
                    || low.ends_with(".dds.phyre")
                    || low.ends_with(".tga.phyre")
            })
            .take(3)
        {
            if rt.host_mut().load_ui_atlas(name)?.is_some() {
                ui_loaded += 1;
            }
        }
    }
    println!(
        "  [OK] Resident UI atlases ({ui_loaded} sampled from {} in first.dat/image_sharing)",
        ui_atlases.len()
    );

    let mut yields_processed = 0usize;
    let mut save_roundtrip_ok = false;

    let save_dir = std::env::temp_dir().join(format!(
        "ogw_scene_smoke_saves_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let save_mgr = SaveManager::new(&save_dir);

    let run_result = (|| -> Result<(), Box<dyn std::error::Error>> {
        if let Some(ref target) = script {
            yields_processed += step_scene_headlessly(&mut rt, steps)?;
            save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
            println!(
                "  [OK] Stepped requested script {target:?} ({yields_processed} yields, final={:?})",
                rt.block()
            );
        } else {
            // 1. Step through entry script (STARTPOINT / AASTARTPOINT / _AASTARTPOINT)
            let entry_id = rt.host().entry_script_id();
            let entry_name = rt
                .host()
                .resolved_scripts()
                .get(entry_id)
                .map(|r| r.stem.clone())
                .unwrap_or_else(|| format!("#{entry_id}"));
            let entry_yields = step_scene_headlessly(&mut rt, steps.min(16))?;
            yields_processed += entry_yields;
            println!(
                "  [OK] Entry script #{entry_id} ({entry_name}): {entry_yields} yields, final={:?}",
                rt.block()
            );

            // 2. Step through first story script (when distinct from entry, or next story script)
            if let Some(s1_id) = story_script(&rt) {
                let s1_name = rt.host().resolved_scripts()[s1_id].stem.clone();
                rt.start_script_id(s1_id)?;
                let half = (steps / 2).max(1);
                let y1 = step_scene_headlessly(&mut rt, half)?;
                // Verify SaveManager JSON slot round-trip + full scene restore mid-script
                save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                let y2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += y1 + y2;
                println!(
                    "  [OK] Story script #{s1_id} ({s1_name}): {} yields, backlog={}, read_tracked={}, final={:?}",
                    y1 + y2,
                    rt.state().backlog.len(),
                    rt.vm().state().read_messages.len(),
                    rt.block()
                );
            } else {
                save_roundtrip_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
            }

            // 3. When the disc has Live2D (`OP 1500`) scripts, step through the first Live2D script
            //    to verify live model/texture/motion resolution, mesh evaluation, lip-sync, and Save/Load round-trip.
            if let Some(l2d_sid) = rt.host_mut().find_first_live2d_script() {
                let l2d_name = rt.host().resolved_scripts()[l2d_sid].stem.clone();
                rt.start_script_id(l2d_sid)?;
                let half = (steps / 2).max(1);
                let ly1 = step_scene_headlessly(&mut rt, half)?;
                let l2d_save_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                save_roundtrip_ok = save_roundtrip_ok && l2d_save_ok;
                let ly2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += ly1 + ly2;
                println!(
                    "  [OK] Live2D script #{l2d_sid} ({l2d_name}): {} yields, models={}, motions={}, textures={}, cmds={}, meshes_eval={}, final={:?}",
                    ly1 + ly2,
                    rt.state().stats.live2d_models_loaded,
                    rt.state().stats.live2d_motions_loaded,
                    rt.state().stats.live2d_textures_loaded,
                    rt.state().stats.live2d_commands_handled,
                    rt.state().stats.live2d_meshes_evaluated,
                    rt.block()
                );
            }

            // 4. When the disc has Toradora MotionPortrait (`OP 8xx`) scripts, step through the first
            //    MotionPortrait script to verify live model/texture loading, mesh evaluation, lip-sync, and Save/Load round-trip.
            if let Some(mp_sid) = rt.host_mut().find_first_motionportrait_script() {
                let mp_name = rt.host().resolved_scripts()[mp_sid].stem.clone();
                rt.start_script_id(mp_sid)?;
                let half = (steps / 2).max(1);
                let my1 = step_scene_headlessly(&mut rt, half)?;
                let mp_save_ok = verify_save_roundtrip(&mut rt, &save_mgr)?;
                save_roundtrip_ok = save_roundtrip_ok && mp_save_ok;
                let my2 = step_scene_headlessly(&mut rt, steps.saturating_sub(half))?;
                yields_processed += my1 + my2;
                println!(
                    "  [OK] MotionPortrait script #{mp_sid} ({mp_name}): {} yields, models={}, textures={}, cmds={}, meshes_eval={}, final={:?}",
                    my1 + my2,
                    rt.state().stats.mp_models_loaded,
                    rt.state().stats.mp_textures_loaded,
                    rt.state().stats.mp_commands_handled,
                    rt.state().stats.mp_meshes_evaluated,
                    rt.block()
                );
            }
        }
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&save_dir);
    run_result?;
    check_log(&rt)?;

    let stats = &rt.state().stats;
    if !save_roundtrip_ok {
        return Err("SaveManager slot round-trip verification failed".into());
    }
    if !stats.resolution_errors.is_empty() {
        return Err(format!(
            "SceneRuntime encountered {} asset resolution error(s): {:?}",
            stats.resolution_errors.len(),
            stats.resolution_errors
        )
        .into());
    }

    println!(
        "  [OK] Resolved GIMs: bg={}, cg={}, cutin={}, effect={}, portrait={}, tukkomi={}",
        stats.bg_resolved,
        stats.cg_resolved,
        stats.cutin_resolved,
        stats.effect_resolved,
        stats.portrait_resolved,
        stats.tukkomi_resolved,
    );
    if stats.live2d_commands_handled > 0 {
        println!(
            "  [OK] Live2D runtime: models={}, motions={}, textures={}, cmds={}, meshes_evaluated={}",
            stats.live2d_models_loaded,
            stats.live2d_motions_loaded,
            stats.live2d_textures_loaded,
            stats.live2d_commands_handled,
            stats.live2d_meshes_evaluated,
        );
    }
    if stats.mp_commands_handled > 0 {
        println!(
            "  [OK] MotionPortrait runtime: models={}, textures={}, cmds={}, meshes_evaluated={}",
            stats.mp_models_loaded,
            stats.mp_textures_loaded,
            stats.mp_commands_handled,
            stats.mp_meshes_evaluated,
        );
    }
    println!(
        "  [OK] Verified CRI audio headers: bgm={}, se={}, voice={}, voicepack_lipsync={}, errors=0",
        stats.bgm_headers_ok,
        stats.se_headers_ok,
        stats.voice_headers_ok,
        stats.voicepack_entries_synced,
    );
    println!(
        "  [OK] SaveManager JSON slot round-trip + scene restore passed (total_yields={yields_processed})"
    );

    // 5. Milestone 7 verification: Title assets + UI SFX + Route Flowchart + Extras / Gallery Hub indexing
    let title_bg_ok = rt.host_mut().resolve_title_backdrop_asset().is_some();
    let title_logo_ok = rt.host_mut().resolve_title_logo_asset().is_some();
    let ui_sfx_ok = rt
        .host_mut()
        .decode_ui_sfx_asset(UiSfxKind::Confirm)
        .is_some();
    let flowchart = FlowchartGraph::extract_from_host(rt.host_mut());
    let gallery = rt.host_mut().build_gallery_catalog();
    if flowchart.nodes.is_empty() {
        return Err("FlowchartGraph extracted 0 nodes".into());
    }
    println!(
        "  [OK] M7 Title/Flowchart/Gallery: title_bg={title_bg_ok}, logo={title_logo_ok}, ui_sfx={ui_sfx_ok}, flowchart={} nodes/{} edges, cg_groups={}, bgms={}, commentary={}, movies={}, td_cards={}, td_voices={}, td_clock_mp={}",
        flowchart.nodes.len(),
        flowchart.edges.len(),
        gallery.cg_groups.len(),
        gallery.bgm_tracks.len(),
        gallery.commentary_tracks.len(),
        gallery.movies.len(),
        gallery.toradora.card_textures.len(),
        gallery.toradora.album_voices.len(),
        gallery.toradora.clock_mp_bundles.len(),
    );
    Ok(())
}

fn step_scene_headlessly(
    rt: &mut SceneRuntime,
    max_yields: usize,
) -> Result<usize, Box<dyn std::error::Error>> {
    step_scene(rt, max_yields, |rt| {
        rt.drain_audio_cues();
    })
}

fn step_scene(
    rt: &mut SceneRuntime,
    max_yields: usize,
    mut handle_audio: impl FnMut(&mut SceneRuntime),
) -> Result<usize, Box<dyn std::error::Error>> {
    let mut count = 0usize;
    for _ in 0..max_yields {
        rt.update(0.05)?;
        handle_audio(rt);
        count += 1;
        match rt.block().clone() {
            RuntimeBlock::Dialogue => {
                // Tick 2 frames to verify typewriter & VoicePack lip-sync sampling
                rt.update(0.10)?;
                rt.advance()?;
                if *rt.block() == RuntimeBlock::Dialogue {
                    rt.advance()?;
                }
            }
            RuntimeBlock::Choice => {
                let idx = rt
                    .state()
                    .choice
                    .as_ref()
                    .and_then(|c| c.options.iter().position(|o| o.enabled))
                    .unwrap_or(0);
                rt.choose(idx)?;
            }
            RuntimeBlock::OisChoice => {
                rt.choose(0)?;
            }
            RuntimeBlock::MpTopicMenu => {
                rt.expand_mp_topic(0);
                let _ = rt.choose_mp_topic_option(0, 0)?;
            }
            RuntimeBlock::DocumentPopup => {
                rt.advance()?;
            }
            RuntimeBlock::MapSelect => {
                rt.select_map_place(0)?;
            }
            RuntimeBlock::AaaChoice => {
                let has_opts = rt
                    .state()
                    .aaa_choice
                    .as_ref()
                    .is_some_and(|a| !a.options.is_empty());
                if has_opts {
                    rt.resolve_aaa_choice(0)?;
                } else {
                    rt.resolve_aaa_timeout()?;
                }
            }
            RuntimeBlock::Tsukkomi => {
                rt.resolve_tsukkomi(true)?;
            }
            RuntimeBlock::Movie => {
                rt.skip_movie()?;
            }
            RuntimeBlock::Wait { .. } => {
                rt.advance()?;
            }
            RuntimeBlock::Ready => {}
            RuntimeBlock::Halted => break,
        }
    }
    handle_audio(rt);
    Ok(count)
}

fn verify_save_roundtrip(
    rt: &mut SceneRuntime,
    mgr: &SaveManager,
) -> Result<bool, Box<dyn std::error::Error>> {
    let snap = rt.save_snapshot();
    mgr.save_slot(0, &snap)?;
    mgr.quick_save(&snap)?;
    let loaded = mgr.load_slot(0)?;
    let qloaded = mgr.quick_load()?;
    let ok = loaded == snap && qloaded == snap;
    rt.restore_snapshot(loaded)?;
    Ok(ok)
}

fn cmd_multi_disc_smoke(
    disc1: PathBuf,
    disc2: PathBuf,
    steps: usize,
) -> Result<(), Box<dyn std::error::Error>> {
    println!(
        "Running Multi-Disc smoke test on {:?} + {:?} (steps={steps})...",
        disc1.file_name().unwrap_or_default(),
        disc2.file_name().unwrap_or_default()
    );

    let mount = MultiDiscMount::open_discs(&[disc1, disc2], &[], true)?;
    if !mount.is_multi_disc() || mount.disc_count() != 2 {
        return Err("expected 2 mounted discs in MultiDiscMount".into());
    }
    let slots = mount.discs().to_vec();
    println!(
        "  [OK] Logical series ID: {} | Disc 1: {} (flags={:?}) | Disc 2: {} (flags={:?})",
        mount.logical_series_id(),
        slots[0].disc_id,
        slots[0].envpsp_flags,
        slots[1].disc_id,
        slots[1].envpsp_flags,
    );

    let save_dir = std::env::temp_dir().join(format!(
        "ogw_multidisc_smoke_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    let mgr = SaveManager::new(&save_dir);

    let run_result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let mut rt = SceneRuntime::open_multi_disc(mount, None)?;
        rt.set_verify_audio_headers(true);
        let mut sys = mgr.load_or_init_system_save(rt.logical_series_id())?;
        rt.apply_system_save(&sys);

        // 1. Step Disc 1 Script #1 and set a sentinel global flag to verify cross-disc carry-over
        if rt.host().resolved_scripts().len() > 1 {
            rt.start_script_id(1)?;
        }
        let d1_yields = step_scene_headlessly(&mut rt, steps)?;
        rt.vm_mut_global_sentinel(9000, 12345);
        let d1_id = rt.host().disc_id().to_string();
        let d1_reads = rt.vm().state().read_messages.len();
        if !rt.state().stats.resolution_errors.is_empty() {
            return Err(format!(
                "Disc 1 asset errors: {:?}",
                rt.state().stats.resolution_errors
            )
            .into());
        }
        sys = rt.export_system_save(Some(&sys));
        mgr.save_system_save(&sys)?;
        println!(
            "  [OK] Disc 1 ({d1_id}): {d1_yields} yields, zz3_read={d1_reads}, cgs={}, bgms={}",
            sys.unlocked_cgs.len(),
            sys.unlocked_bgms.len(),
        );

        // 2. Hot-swap to Disc 2 and verify global flag carried over automatically
        let switched_d2 = rt.switch_next_disc(None, &mut sys)?;
        mgr.save_system_save(&sys)?;
        if switched_d2 == d1_id {
            return Err(
                format!("expected disc switch away from {d1_id}, still on {switched_d2}").into(),
            );
        }
        if rt.vm().get_var(ogw_script::VarScope::Global, 9000) != 12345 {
            return Err(
                "global flag G[9000] did not persist across Disc 1 -> Disc 2 switch".into(),
            );
        }
        if rt.host().resolved_scripts().len() > 1 {
            rt.start_script_id(1)?;
        }
        let d2_yields = step_scene_headlessly(&mut rt, steps)?;
        rt.vm_mut_global_sentinel(9001, 54321);
        let d2_reads = rt.vm().state().read_messages.len();
        if !rt.state().stats.resolution_errors.is_empty() {
            return Err(format!(
                "Disc 2 asset errors: {:?}",
                rt.state().stats.resolution_errors
            )
            .into());
        }
        sys = rt.export_system_save(Some(&sys));
        mgr.save_system_save(&sys)?;
        println!(
            "  [OK] Disc 2 ({switched_d2}): {d2_yields} yields, zz3_read={d2_reads}, carried G[9000]=12345"
        );

        // 3. Reload system.json from disk and hot-swap back to Disc 1 -> verify BOTH discs' progress survived
        let mut reloaded_sys = mgr
            .load_system_save()?
            .ok_or("system.json missing after multi-disc save")?;
        let back_d1 = rt.switch_disc(0, None, &mut reloaded_sys)?;
        if back_d1 != d1_id {
            return Err(format!("expected switch back to {d1_id}, got {back_d1}").into());
        }
        if rt.vm().get_var(ogw_script::VarScope::Global, 9000) != 12345
            || rt.vm().get_var(ogw_script::VarScope::Global, 9001) != 54321
        {
            return Err("shared global flags did not persist on Disc 2 -> Disc 1 return".into());
        }
        if rt.vm().state().read_messages.len() < d1_reads {
            return Err(format!(
                "Disc 1 read messages regressed: {} < {d1_reads}",
                rt.vm().state().read_messages.len()
            )
            .into());
        }
        if reloaded_sys.read_messages_for_disc(&switched_d2).len() < d2_reads {
            return Err("Disc 2 read messages missing from shared system.json".into());
        }
        println!(
            "  [OK] Returned to Disc 1 ({back_d1}) with shared system.json verified: G[9000]=12345, G[9001]=54321, D1_read={}, D2_read={}, total_bgms={}",
            reloaded_sys.read_messages_for_disc(&d1_id).len(),
            reloaded_sys.read_messages_for_disc(&switched_d2).len(),
            reloaded_sys.unlocked_bgms.len(),
        );
        Ok(())
    })();

    let _ = std::fs::remove_dir_all(&save_dir);
    run_result
}

fn cmd_dump_translations(
    path: PathBuf,
    out_dir: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let disc_id = ogw_vfs::format_disc_id(vfs.disc_id().unwrap_or("UNKNOWN"));
    let mut host = VfsScriptHost::open(&mut vfs)?;
    let target_dir = out_dir.join(&disc_id).join("translations");
    std::fs::create_dir_all(&target_dir)?;

    let script_count = host.resolved_scripts().len();
    let mut files_written = 0usize;
    let mut total_entries = 0usize;
    let mut total_ruby_entries = 0usize;

    for sid in 0..script_count {
        let stem = host.resolved_scripts()[sid].stem.clone();
        let ir = host.parse_ir(sid)?;
        let tpl = extract_translation_template(&disc_id, sid, &stem, &ir);
        if tpl.entries.is_empty() {
            continue;
        }
        total_entries += tpl.entries.len();
        total_ruby_entries += tpl
            .entries
            .values()
            .filter(|e| !e.ruby_tags.is_empty())
            .count();

        let out_path = target_dir.join(format!("{stem}.json"));
        std::fs::write(&out_path, serde_json::to_string_pretty(&tpl)?)?;
        files_written += 1;
    }

    let manifest = serde_json::json!({
        "schema_version": 1,
        "disc_id": disc_id,
        "scripts_total": script_count,
        "translation_files": files_written,
        "translatable_entries": total_entries,
        "ruby_tagged_entries": total_ruby_entries,
    });
    std::fs::write(
        target_dir.join("_manifest.json"),
        serde_json::to_string_pretty(&manifest)?,
    )?;

    println!(
        "Exported {files_written}/{script_count} script translation templates to {} ({total_entries} translatable entries, {total_ruby_entries} with ruby tags)",
        target_dir.display()
    );
    Ok(())
}

fn cmd_verify_translations(
    path: PathBuf,
    trans_dir: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut vfs = MountedVfs::open(&path)?;
    let disc_id = ogw_vfs::format_disc_id(vfs.disc_id().unwrap_or("UNKNOWN"));
    let resolved_dir = resolve_translation_dir(&trans_dir, &disc_id);
    if !resolved_dir.is_dir() {
        return Err(format!(
            "translation directory not found: {}",
            resolved_dir.display()
        )
        .into());
    }

    let mut host = VfsScriptHost::open(&mut vfs)?;
    let mut json_files: Vec<PathBuf> = std::fs::read_dir(&resolved_dir)?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .and_then(|s| s.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                && p.file_name()
                    .and_then(|s| s.to_str())
                    .is_some_and(|n| !n.eq_ignore_ascii_case("_manifest.json"))
        })
        .collect();
    json_files.sort();

    if json_files.is_empty() {
        return Err(format!(
            "no script translation .json files found in {}",
            resolved_dir.display()
        )
        .into());
    }

    let mut total_translatable_in_files = 0usize;
    let mut total_translated = 0usize;
    let mut total_ruby_preserved = 0usize;
    let mut all_errors: Vec<String> = Vec::new();

    for file_path in &json_files {
        let stem = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
            .to_string();
        let Some(entry) = host.find_script(&stem).cloned() else {
            all_errors.push(format!(
                "{}: unknown script stem {:?} (not in disc script list)",
                file_path.display(),
                stem
            ));
            continue;
        };
        let raw_json = std::fs::read_to_string(file_path)?;
        let ir = host.parse_ir(entry.script_id)?;
        let check = verify_script_translation(&ir, &raw_json);
        total_translatable_in_files += check.total_translatable;
        total_translated += check.translated_entries;
        total_ruby_preserved += check.ruby_entries_preserved;
        for err in check.errors {
            all_errors.push(format!("{stem}.json: {err}"));
        }
    }

    let coverage_pct = if total_translatable_in_files > 0 {
        (total_translated as f64 / total_translatable_in_files as f64) * 100.0
    } else {
        0.0
    };

    if !all_errors.is_empty() {
        for err in all_errors.iter().take(30) {
            eprintln!("  [ERR] {err}");
        }
        return Err(format!(
            "verify-translations found {} error(s) across {} file(s)",
            all_errors.len(),
            json_files.len()
        )
        .into());
    }

    println!(
        "  [OK] Verified {} translation file(s) for {disc_id} in {}: {total_translated}/{total_translatable_in_files} entries translated ({coverage_pct:.1}%), {total_ruby_preserved} ruby-tagged lines preserved, 0 errors",
        json_files.len(),
        resolved_dir.display()
    );
    Ok(())
}

#[cfg(test)]
mod diagnostic_tests {
    use super::*;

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
