use std::collections::BTreeMap;
use std::path::PathBuf;

use ogw_audio::{
    decode_audio, decode_yakusoku_voice_dat, inspect_audio, is_yakusoku_voice_dat,
    parse_yakusoku_voice_dat, AcbCueTable, AfsReader, AwbReader, VolEnvelope,
};
use ogw_engine::{load_disc_text_tables, parse_haganai_flowmap_dat};
use ogw_gfx::{
    decode_gim, decode_phyre_mesh, decode_phyre_texture_as_gim, decode_png_rgba, decode_psp_tex,
    decode_tga_grayscale, is_phyre, is_phyre_mesh, BustUpBundle, FontGfAtlasSet, GfxError,
    PgfFontHeader, PkgSpriteSheet, SbdStrip, SupSprite, ToaruBitmapFont,
};
use ogw_live2d::LbdBundle;
use ogw_motionportrait::GmoFile;
use ogw_script::{HaganaiAlbumList, TmkMapData, ToaruAlbumTable, Zz1Table, Zz2Table, Zz3Table};
use ogw_vfs::{
    load_seekmap_from_first_dat, CpkArchive, EngineGeneration, FontGfArchive, GpdaArchive,
    MountedVfs, TarArchive, TkmArchive,
};
use ogw_video::{PsmfDemuxer, UsmDemuxer};

use crate::verify_assets_cmd::{verify_live2d_on_vfs, verify_motionportrait_on_vfs};
use crate::verify_scripts_cmd::{
    verify_cpk_ano_scripts_on_vfs, verify_cpk_ssb_scripts_on_vfs, verify_scripts_on_vfs,
};

pub(crate) fn cmd_verify(path: PathBuf, deep: bool) -> Result<(), Box<dyn std::error::Error>> {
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
