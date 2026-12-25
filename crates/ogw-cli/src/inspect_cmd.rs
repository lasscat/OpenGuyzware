use std::path::PathBuf;

use ogw_audio::{decode_audio, AfsReader, AwbReader};
use ogw_engine::{generate_fingerprint, lookup_known_game, VfsScriptHost};
use ogw_gfx::decode_gim;
use ogw_vfs::{
    is_gzip, load_seekmap_from_first_dat, EngineGeneration, GpdaArchive, MountedVfs, UmdData,
    UmdSource,
};
use ogw_video::{is_usm, PsmfDemuxer, UsmDemuxer, USM_CHUNK_HEADER_SIZE};

pub(crate) fn read_first_dat_bytes(
    umd: &mut UmdSource,
) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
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

pub(crate) fn cmd_info(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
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

pub(crate) fn cmd_seekmap(
    path: PathBuf,
    tree: bool,
    limit: usize,
) -> Result<(), Box<dyn std::error::Error>> {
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

pub(crate) fn cmd_gpda_list(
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

pub(crate) fn cmd_fingerprint(path: PathBuf) -> Result<(), Box<dyn std::error::Error>> {
    let mut umd = UmdSource::open(&path)?;
    let fp = generate_fingerprint(&mut umd)?;
    println!("{}", serde_json::to_string_pretty(&fp)?);
    Ok(())
}

pub(crate) fn cmd_gim_to_png(
    input: PathBuf,
    output: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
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

pub(crate) fn cmd_audio_to_wav(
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

pub(crate) fn cmd_pmf_info(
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

pub(crate) fn inspect_movie_reader<R: std::io::Read + std::io::Seek>(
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

pub(crate) fn cmd_disasm(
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
