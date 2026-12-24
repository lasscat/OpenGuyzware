use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::gpda::GpdaArchive;
use crate::gzip::is_gzip;
use crate::iso::UmdSource;
use crate::seekmap::Seekmap;

/// High-level Guyzware engine generation inferred from disc layout & archive features.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EngineGeneration {
    /// 2007: Loose-file UMD + MotionPortrait v1 / S.O.S. + compact `OBJ\0` (e.g., *Suzumiya Haruhi no Yakusoku*)
    Gen1_0,
    /// 2009: Mature MotionPortrait + CRI AFS/ADX/AHX + `USRDIR/resource.dat` (e.g., *Toradora! Portable!*)
    Gen1_1,
    /// 2011: First Live2D + CRI AWB/HCA + `INSDIR/RES.DAT` + trailing spaces in GPDA (e.g., *Oreimo Portable*)
    Gen2_0,
    /// 2011: Cross-platform bridge — `INSDIR/RES.DAT` + `CPK `-AWB/HCA + `.funi` Union 3D rigs (e.g., *Suzumiya Haruhi no Tsuisou*)
    Gen2_0b,
    /// 2012: Transitional Gen 2.0 packaging + mixed `CPK `/`AFS2` audio + Live2D v9 + `font.dat`/`vl_flg` (e.g., *Haganai Portable*)
    Gen2_0c,
    /// 2012–2013: Live2D + CRI AWB/HCA + extension-less GPDA + nested `seekmap/res.map.gz` (e.g., *Oreimo Tsuzuku*)
    Gen2_1,
    /// Unrecognized / non-standard Guyzware build
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioMiddleware {
    /// Gen 1.0 loose `sound/{bgm,se,voice}/` ADX + AHX + lip-sync voice `.dat` wrappers.
    CriLooseAdxAhx,
    CriAfsAdxAhx,
    CriAwbHca,
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum PortraitBackend {
    /// Gen 1.0 MotionPortrait v1 (`ITOM` v1 `.mpb` + TGA depth maps + loose `.gim`).
    MotionPortraitV1,
    /// Gen 1.1 MotionPortrait v2 (`MP_*.dat` + `FMDL` v1 / `FSKL` / `FMOT`).
    MotionPortrait,
    /// Gen 2.0b `S.O.S. II` `.funi` ("Union") 3D skinned rigs (`FMDL` v2 + `FSKL` + `FMOT` + `GIM`).
    MotionPortraitUnion,
    Live2dV1,
    Unknown,
}

impl PortraitBackend {
    pub const fn is_motion_portrait(self) -> bool {
        matches!(
            self,
            Self::MotionPortraitV1 | Self::MotionPortrait | Self::MotionPortraitUnion
        )
    }
}

/// Detected structural feature flags for a mounted UMD disc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscFeatures {
    pub generation: EngineGeneration,
    pub audio_middleware: AudioMiddleware,
    pub portrait_backend: PortraitBackend,
    pub resource_archive_path: Option<String>,
    pub has_first_dat: bool,
    pub has_envpsp_dat: bool,
    pub has_flist_dir: bool,
    pub gpda_trailing_spaces: bool,
    pub gpda_extensionless_containers: bool,
    pub seekmap_nested_in_gpda: bool,
    pub has_unsuffixed_gzip: bool,
    /// Gen 1.0 loose-file layout (`PSP_GAME/USRDIR/data/` & `sound/`, no `first.dat`/`resource.dat`).
    #[serde(default)]
    pub is_loose_filesystem: bool,
    /// Gen 1.0 MotionPortrait v1 `.mpb` rigs present under `data/mp_*/`.
    #[serde(default)]
    pub has_mpb_v1: bool,
    /// Gen 2.0b `.funi` Union 3D rig bundles present in the seekmap.
    #[serde(default)]
    pub has_funi_union: bool,
    /// Gen 2.0b `saveicon.dat` container inside `first.dat` (instead of `save.dat`).
    #[serde(default)]
    pub has_saveicon_dat: bool,
    /// Gen 2.0c external glyph atlas (`PSP_GAME/USRDIR/font.dat` or `first.dat/font_location.dat`).
    #[serde(default)]
    pub has_font_dat: bool,
    /// Gen 2.0c script flag table (`first.dat/text.dat/vl_flg.txt.gz` or `vl_flg.txt`).
    #[serde(default)]
    pub has_vl_flg: bool,
    /// Gen 2.0c mixed AWB bank containers (both `CPK ` and `AFS2` `.awb` files in `USRDIR`).
    #[serde(default)]
    pub has_mixed_awb_containers: bool,
    pub pmf_count: usize,
    pub eboot_module_name: Option<String>,
}

/// Extracts the seekmap from `first.dat` (supporting both Gen 1.1/2.0 direct `seekmap.dat`
/// and Gen 2.1 nested `seekmap/res.map.gz`).
pub fn load_seekmap_from_first_dat(first_dat: &GpdaArchive<'_>) -> Result<(Seekmap, bool)> {
    let raw = first_dat.read_raw("seekmap")?;
    if GpdaArchive::is_gpda(raw) {
        let nested = GpdaArchive::parse(raw)?;
        let entry = nested
            .entries()
            .first()
            .ok_or_else(|| VfsError::InvalidSeekmap("nested seekmap GPDA is empty".into()))?;
        let payload = nested.entry_bytes(0)?;
        let _ = &entry.name;
        Ok((Seekmap::parse(payload)?, true))
    } else {
        Ok((Seekmap::parse(raw)?, false))
    }
}

/// Inspects a mounted UMD to detect its Guyzware engine generation and feature flags.
pub fn detect_disc_features(umd: &mut UmdSource) -> Result<DiscFeatures> {
    let files = umd.list_files();
    let has_resource_dat = umd.exists("PSP_GAME/USRDIR/resource.dat");
    let has_insdir_res = umd.exists("PSP_GAME/INSDIR/RES.DAT");
    let resource_archive_path = if has_insdir_res {
        Some("PSP_GAME/INSDIR/RES.DAT".to_string())
    } else if has_resource_dat {
        Some("PSP_GAME/USRDIR/resource.dat".to_string())
    } else {
        None
    };

    let has_first_dat = umd.exists("PSP_GAME/USRDIR/first.dat");
    let has_envpsp_dat = umd.exists("PSP_GAME/USRDIR/envpsp.dat");
    let has_flist_dir = umd.exists("PSP_GAME/USRDIR/1flist.dir");
    let mut has_font_dat = umd.exists("PSP_GAME/USRDIR/font.dat");
    let mut has_vl_flg = false;

    let has_afs = files
        .iter()
        .any(|f| f.path.to_ascii_lowercase().ends_with(".afs"));
    let has_awb = files
        .iter()
        .any(|f| f.path.to_ascii_lowercase().ends_with(".awb"));
    let mut has_cpk_awb = false;
    let mut has_afs2_awb = false;
    if has_awb {
        for f in &files {
            let p = f.path.to_ascii_lowercase();
            if p.starts_with("psp_game/usrdir/") && p.ends_with(".awb") {
                if let Ok(magic) = umd.read_range(&f.path, 0, 4) {
                    if magic.as_slice() == b"CPK " {
                        has_cpk_awb = true;
                    } else if magic.as_slice() == b"AFS2" {
                        has_afs2_awb = true;
                    }
                }
                if has_cpk_awb && has_afs2_awb {
                    break;
                }
            }
        }
    }
    let has_mixed_awb_containers = has_cpk_awb && has_afs2_awb;
    let has_loose_adx_ahx = !has_afs
        && !has_awb
        && files.iter().any(|f| {
            let p = f.path.to_ascii_lowercase();
            p.starts_with("psp_game/usrdir/sound/")
                && (p.ends_with(".adx") || p.ends_with(".ahx"))
        });
    let has_loose_scripts = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with("psp_game/usrdir/data/script/") && p.ends_with(".dat")
    });
    let has_mpb_v1 = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with("psp_game/usrdir/data/mp_") && p.ends_with(".mpb")
    });
    let is_loose_filesystem = !has_first_dat && resource_archive_path.is_none() && has_loose_scripts;

    let pmf_count = files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .count();

    let audio_middleware = if has_awb {
        AudioMiddleware::CriAwbHca
    } else if has_afs {
        AudioMiddleware::CriAfsAdxAhx
    } else if has_loose_adx_ahx {
        AudioMiddleware::CriLooseAdxAhx
    } else {
        AudioMiddleware::Unknown
    };

    // Peek ~PSP module name from EBOOT.BIN header (bytes 10..38 if ~PSP magic present)
    let eboot_module_name = umd
        .read_range("PSP_GAME/SYSDIR/EBOOT.BIN", 0, 40)
        .ok()
        .and_then(|hdr| {
            if hdr.len() >= 38 && &hdr[0..4] == b"~PSP" {
                let raw = &hdr[10..38];
                let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
                let name = String::from_utf8_lossy(&raw[..end]).trim().to_string();
                if name.is_empty() {
                    None
                } else {
                    Some(name)
                }
            } else {
                None
            }
        });

    let mut gpda_trailing_spaces = false;
    let mut gpda_extensionless_containers = false;
    let mut seekmap_nested_in_gpda = false;
    let mut has_unsuffixed_gzip = false;
    let mut has_funi_union = false;
    let mut has_saveicon_dat = false;
    let mut portrait_backend = if has_mpb_v1 {
        PortraitBackend::MotionPortraitV1
    } else {
        PortraitBackend::Unknown
    };

    if has_first_dat {
        let first_bytes = umd.read_file("PSP_GAME/USRDIR/first.dat")?;
        if let Ok(first_gpda) = GpdaArchive::parse(&first_bytes) {
            gpda_trailing_spaces = first_gpda.has_trailing_spaces();
            gpda_extensionless_containers = first_gpda.has_extensionless_entries();
            has_saveicon_dat = first_gpda.find("saveicon").is_some();
            if first_gpda.find("font_location").is_some()
                || first_gpda.find("font_location.dat").is_some()
            {
                has_font_dat = true;
            }
            if let Ok(text_sub) = first_gpda.open_nested("text") {
                if text_sub.find("vl_flg.txt.gz").is_some()
                    || text_sub.find("vl_flg.txt").is_some()
                {
                    has_vl_flg = true;
                }
            }

            // Check for un-suffixed gzipped members inside `logo`, `image_sharing`, or `text`
            for sub_name in ["logo", "image_sharing", "text"] {
                if let Ok(sub) = first_gpda.open_nested(sub_name) {
                    for (idx, e) in sub.entries().iter().enumerate() {
                        if !e.name.to_ascii_lowercase().ends_with(".gz") {
                            if let Ok(payload) = sub.entry_bytes(idx) {
                                if is_gzip(payload) {
                                    has_unsuffixed_gzip = true;
                                }
                            }
                        }
                    }
                }
            }

            if let Ok((seekmap, nested)) = load_seekmap_from_first_dat(&first_gpda) {
                seekmap_nested_in_gpda = nested;
                let hist = seekmap.extension_histogram();
                if hist.contains_key("funi") {
                    has_funi_union = true;
                    portrait_backend = PortraitBackend::MotionPortraitUnion;
                } else if hist.contains_key("moc") || hist.contains_key("mtn") {
                    portrait_backend = PortraitBackend::Live2dV1;
                } else if hist.contains_key("fmdl") || hist.contains_key("fgeo2") {
                    portrait_backend = PortraitBackend::MotionPortrait;
                }

                // Peek a few non-`.gz` `.gim` entries in the resource archive to catch
                // un-suffixed gzip payloads (e.g., all 1,900 `.gim` files in Gen 2.0c RES.DAT).
                if !has_unsuffixed_gzip {
                    if let Some(ref res_path) = resource_archive_path {
                        let mut peeked = 0usize;
                        for entry in seekmap.leaf_entries() {
                            if entry.name.to_ascii_lowercase().ends_with(".gim")
                                && entry.size >= 2
                            {
                                if let Ok(hdr) = umd.read_range(res_path, entry.offset, 2) {
                                    if is_gzip(&hdr) {
                                        has_unsuffixed_gzip = true;
                                        break;
                                    }
                                }
                                peeked += 1;
                                if peeked >= 8 {
                                    break;
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    let generation = match (
        audio_middleware,
        portrait_backend,
        gpda_extensionless_containers || seekmap_nested_in_gpda,
        has_insdir_res || has_envpsp_dat,
    ) {
        (AudioMiddleware::CriAwbHca, _, true, _) => EngineGeneration::Gen2_1,
        (AudioMiddleware::CriAwbHca, PortraitBackend::MotionPortraitUnion, false, true) => {
            EngineGeneration::Gen2_0b
        }
        (AudioMiddleware::CriAwbHca, PortraitBackend::Live2dV1, false, true)
            if has_font_dat || has_vl_flg || has_mixed_awb_containers =>
        {
            EngineGeneration::Gen2_0c
        }
        (AudioMiddleware::CriAwbHca, _, false, true) => EngineGeneration::Gen2_0,
        (AudioMiddleware::CriAfsAdxAhx, PortraitBackend::MotionPortrait, _, false) => {
            EngineGeneration::Gen1_1
        }
        (AudioMiddleware::CriLooseAdxAhx, _, _, false) if is_loose_filesystem => {
            EngineGeneration::Gen1_0
        }
        (_, PortraitBackend::MotionPortraitV1, _, false) if is_loose_filesystem => {
            EngineGeneration::Gen1_0
        }
        (AudioMiddleware::CriAfsAdxAhx, _, _, false) if has_resource_dat => {
            EngineGeneration::Gen1_0
        }
        _ => EngineGeneration::Unknown,
    };

    Ok(DiscFeatures {
        generation,
        audio_middleware,
        portrait_backend,
        resource_archive_path,
        has_first_dat,
        has_envpsp_dat,
        has_flist_dir,
        gpda_trailing_spaces,
        gpda_extensionless_containers,
        seekmap_nested_in_gpda,
        has_unsuffixed_gzip,
        is_loose_filesystem,
        has_mpb_v1,
        has_funi_union,
        has_saveicon_dat,
        has_font_dat,
        has_vl_flg,
        has_mixed_awb_containers,
        pmf_count,
        eboot_module_name,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpda::build_synthetic_gpda;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use std::io::Write;
    use std::path::PathBuf;

    fn make_temp_dir(label: &str) -> PathBuf {
        let unique = format!(
            "ogw_detect_test_{}_{}_{}",
            label,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let dir = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(bytes).unwrap();
        enc.finish().unwrap()
    }

    fn build_live2d_gen20_base(
        root: &PathBuf,
        unsuffixed_gim_gz: bool,
        with_font_dat: bool,
        with_vl_flg: bool,
        mixed_awb: bool,
    ) {
        let usrdir = root.join("PSP_GAME/USRDIR");
        let insdir = root.join("PSP_GAME/INSDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        std::fs::create_dir_all(&insdir).unwrap();

        std::fs::write(usrdir.join("envpsp.dat"), b"ENV").unwrap();
        if with_font_dat {
            std::fs::write(usrdir.join("font.dat"), b"FONT").unwrap();
        }
        if mixed_awb {
            std::fs::write(usrdir.join("bgm.awb"), b"CPK \x00\x00\x00\x00").unwrap();
            std::fs::write(usrdir.join("voice.awb"), b"AFS2\x00\x00\x00\x00").unwrap();
        } else {
            std::fs::write(usrdir.join("voice.awb"), b"AFS2\x00\x00\x00\x00").unwrap();
        }

        let gim_payload = if unsuffixed_gim_gz {
            gz(b"MIG.00.1PSP\x00dummy")
        } else {
            b"MIG.00.1PSP\x00dummy".to_vec()
        };
        let mut res = vec![0u8; 4096];
        res[2048..2048 + gim_payload.len()].copy_from_slice(&gim_payload);
        std::fs::write(insdir.join("RES.DAT"), &res).unwrap();

        let seekmap_text = format!(
            "resource.dat 0 4096 0 0 2 \r\n\
             \timage_bg.dat  2048 2048 0 0 1 \r\n\
             \t\tBG01A.gim 2048 {} 0 \r\n\
             \tlive2d.dat  2048 0 0 0 1 \r\n\
             \t\tCG001.moc 2048 0 0 \r\n",
            gim_payload.len()
        );
        let sm_gz = gz(seekmap_text.as_bytes());

        let text_sub = if with_vl_flg {
            build_synthetic_gpda(&[("vl_flg.txt.gz", &gz(b"#define ?L0 1\n"))])
        } else {
            build_synthetic_gpda(&[("scriptname.txt.gz", &gz(b"START\n"))])
        };

        let first = build_synthetic_gpda(&[("seekmap.dat ", &sm_gz), ("text.dat ", &text_sub)]);
        std::fs::write(usrdir.join("first.dat"), &first).unwrap();
    }

    #[test]
    fn detects_gen20c_via_structural_flags_and_peeks_unsuffixed_gim_gzip() {
        let dir = make_temp_dir("gen20c");
        build_live2d_gen20_base(&dir, true, true, true, true);
        let mut umd = UmdSource::open(&dir).unwrap();
        let f = detect_disc_features(&mut umd).unwrap();
        assert_eq!(f.generation, EngineGeneration::Gen2_0c);
        assert_eq!(f.audio_middleware, AudioMiddleware::CriAwbHca);
        assert_eq!(f.portrait_backend, PortraitBackend::Live2dV1);
        assert!(f.has_font_dat);
        assert!(f.has_vl_flg);
        assert!(f.has_mixed_awb_containers);
        assert!(f.has_unsuffixed_gzip);
        assert!(f.gpda_trailing_spaces);
        assert!(!f.gpda_extensionless_containers);
        assert!(!f.seekmap_nested_in_gpda);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preserves_gen20_classification_without_gen20c_markers() {
        let dir = make_temp_dir("gen20");
        build_live2d_gen20_base(&dir, false, false, false, false);
        let mut umd = UmdSource::open(&dir).unwrap();
        let f = detect_disc_features(&mut umd).unwrap();
        assert_eq!(f.generation, EngineGeneration::Gen2_0);
        assert!(!f.has_font_dat);
        assert!(!f.has_vl_flg);
        assert!(!f.has_mixed_awb_containers);
        assert!(!f.has_unsuffixed_gzip);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_gen20c_with_single_structural_marker() {
        let dir_font = make_temp_dir("gen20c_font");
        build_live2d_gen20_base(&dir_font, false, true, false, false);
        let mut umd = UmdSource::open(&dir_font).unwrap();
        assert_eq!(
            detect_disc_features(&mut umd).unwrap().generation,
            EngineGeneration::Gen2_0c
        );
        let _ = std::fs::remove_dir_all(&dir_font);

        let dir_vl = make_temp_dir("gen20c_vl");
        build_live2d_gen20_base(&dir_vl, false, false, true, false);
        let mut umd = UmdSource::open(&dir_vl).unwrap();
        assert_eq!(
            detect_disc_features(&mut umd).unwrap().generation,
            EngineGeneration::Gen2_0c
        );
        let _ = std::fs::remove_dir_all(&dir_vl);

        let dir_mix = make_temp_dir("gen20c_mix");
        build_live2d_gen20_base(&dir_mix, false, false, false, true);
        let mut umd = UmdSource::open(&dir_mix).unwrap();
        assert_eq!(
            detect_disc_features(&mut umd).unwrap().generation,
            EngineGeneration::Gen2_0c
        );
        let _ = std::fs::remove_dir_all(&dir_mix);
    }
}
