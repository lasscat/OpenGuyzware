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

    let has_afs = files
        .iter()
        .any(|f| f.path.to_ascii_lowercase().ends_with(".afs"));
    let has_awb = files
        .iter()
        .any(|f| f.path.to_ascii_lowercase().ends_with(".awb"));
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

            // Check for un-suffixed gzipped members inside `logo` or `image_sharing`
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
        pmf_count,
        eboot_module_name,
    })
}
