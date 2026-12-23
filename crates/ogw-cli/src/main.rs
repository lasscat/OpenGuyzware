use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use ogw_engine::{generate_fingerprint, lookup_known_game};
use ogw_gfx::decode_gim;
use ogw_script::{Zz1Table, Zz2Table, Zz3Table};
use ogw_vfs::{
    detect_disc_features, is_gzip, load_seekmap_from_first_dat, GpdaArchive, ParamSfo, UmdData,
    UmdSource,
};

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
    /// Inspect a PSP UMD ISO or extracted UMD directory
    Info {
        /// Path to a .iso file or extracted UMD directory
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
    /// List entries inside a standalone GPDA archive (or first.dat inside an ISO)
    GpdaList {
        /// Path to a GPDA .dat file or a UMD .iso (when --first-dat is passed)
        path: PathBuf,
        /// Open PSP_GAME/USRDIR/first.dat inside the given UMD ISO/directory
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
    /// Run non-destructive integrity verification across UMD, first.dat, seekmap, zz1-3, and GIMs
    Verify {
        /// Path to a .iso file or extracted UMD directory
        path: PathBuf,
    },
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
        Commands::Verify { path } => cmd_verify(path),
    }
}

fn cmd_info(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let features = detect_disc_features(&mut umd)?;

    let umd_data = umd
        .read_file("UMD_DATA.BIN")
        .ok()
        .and_then(|b| UmdData::parse(&b).ok());
    let param_sfo = umd
        .read_file("PSP_GAME/PARAM.SFO")
        .ok()
        .and_then(|b| ParamSfo::parse(&b).ok());

    println!("=== OpenGuyzware UMD Info ===");
    if let Some(u) = &umd_data {
        println!(
            "Disc ID (UMD_DATA): {} (ver {}, cat {})",
            u.disc_id, u.version, u.category
        );
        if let Some(known) = lookup_known_game(&u.disc_id) {
            println!("Catalog Match:      {} ({})", known.title, known.year);
        }
    }
    if let Some(sfo) = &param_sfo {
        if let Some(title) = sfo.title() {
            println!("PARAM.SFO Title:    {title}");
        }
        if let (Some(num), Some(tot)) = (sfo.disc_number(), sfo.disc_total()) {
            println!("Disc:               {num} / {tot}");
        }
    }
    println!("Engine Generation:  {:?}", features.generation);
    println!("Audio Middleware:   {:?}", features.audio_middleware);
    println!("Portrait Backend:   {:?}", features.portrait_backend);
    if let Some(mod_name) = &features.eboot_module_name {
        println!("EBOOT Module:       {mod_name}");
    }
    if let Some(res) = &features.resource_archive_path {
        println!("Main Archive:       {res}");
    }
    println!(
        "Quirks:             trailing_spaces={}, extensionless_gpda={}, nested_seekmap={}, unsuffixed_gzip={}",
        features.gpda_trailing_spaces,
        features.gpda_extensionless_containers,
        features.seekmap_nested_in_gpda,
        features.has_unsuffixed_gzip
    );

    let files = umd.list_files();
    println!("\nUMD Files ({}):", files.len());
    for f in &files {
        println!("  {:>12}  {}", f.size, f.path);
    }
    Ok(())
}

fn cmd_seekmap(path: PathBuf, tree: bool, limit: usize) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let first_bytes = umd.read_file("PSP_GAME/USRDIR/first.dat")?;
    let first_gpda = GpdaArchive::parse(&first_bytes)?;
    let (map, nested) = load_seekmap_from_first_dat(&first_gpda)?;

    println!(
        "Seekmap root: {} ({} bytes, nested_gpda={})",
        map.root_name, map.root_size, nested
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
        umd.read_file("PSP_GAME/USRDIR/first.dat")?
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
    println!(
        "{indent}GPDA (total_size={}, entries={})",
        gpda.total_size,
        gpda.entries().len()
    );
    for (i, e) in gpda.entries().iter().enumerate() {
        let payload = gpda.entry_bytes(i)?;
        let kind = if GpdaArchive::is_gpda(payload) {
            "GPDA"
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
            "{indent}  [{i:03}] {kind} off=0x{:08x} size={:>10}  {}{}",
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

fn cmd_verify(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let features = detect_disc_features(&mut umd)?;
    println!(
        "Verifying {:?} ({:?})...",
        path.file_name().unwrap_or_default(),
        features.generation
    );

    // 1. Verify first.dat GPDA + nested GPDAs
    let first_bytes = umd.read_file("PSP_GAME/USRDIR/first.dat")?;
    let first_gpda = GpdaArchive::parse(&first_bytes)?;
    println!(
        "  [OK] first.dat GPDA ({} top entries)",
        first_gpda.entries().len()
    );

    // 2. Verify seekmap bounds against main archive file size
    let (map, nested_sm) = load_seekmap_from_first_dat(&first_gpda)?;
    if let Some(res_path) = &features.resource_archive_path {
        let res_size = umd.find(res_path).map(|e| e.size).unwrap_or(0);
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
    Ok(())
}
