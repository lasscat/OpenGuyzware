use serde::{Deserialize, Serialize};

use crate::error::{Result, VfsError};
use crate::gpda::GpdaArchive;
use crate::gzip::{is_gzip, maybe_gunzip};
use crate::iso::UmdSource;
use crate::seekmap::Seekmap;

/// High-level Guyzware engine generation inferred from disc layout & archive features.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EngineGeneration {
    /// 2007: Loose-file UMD + MotionPortrait v1 / S.O.S. + compact `OBJ\0` (e.g., *Suzumiya Haruhi no Yakusoku*)
    Gen1_0,
    /// 2009: Mature MotionPortrait + CRI AFS/ADX/AHX + `USRDIR/resource.dat` (e.g., *Toradora! Portable!*)
    Gen1_1,
    /// Aug 2009: `first.dat` + `resource.dat` + CRI AFS + 2D layered GPDA sprites (e.g., *Ookami Kakushi*)
    Gen1_1b,
    /// 2011: First Live2D + CRI AWB/HCA + `INSDIR/RES.DAT` + trailing spaces in GPDA (e.g., *Oreimo Portable*)
    Gen2_0,
    /// 2011: Cross-platform bridge — `INSDIR/RES.DAT` + `CPK `-AWB/HCA + `.funi` Union 3D rigs (e.g., *Suzumiya Haruhi no Tsuisou*)
    Gen2_0b,
    /// 2012: Transitional Gen 2.0 packaging + mixed `CPK `/`AFS2` audio + Live2D v9 + `font.dat`/`vl_flg` (e.g., *Haganai Portable*)
    Gen2_0c,
    /// 2012–2013: Live2D + CRI AWB/HCA + extension-less GPDA + nested `seekmap/res.map.gz` (e.g., *Oreimo Tsuzuku*)
    Gen2_1,
    /// Oct 2013: `INSDIR/RES.DAT` + `first.dat` + `USRDIR/Font.gf` + `AFS2` HCA `0x0200` + Live2D + 22-slot sprites (e.g., *Henneko*)
    Gen2_2,
    /// 2013+ PS3: PhyreEngine + `GPDA64BY` + `.phyre` + `ENV/` + `.USM` (e.g., *Oreimo Happy End*)
    Gen3_0,
    /// Aug 2012: Non-GPDA 5pb. `SCRIPT.cpk` + `GRAPH.CPK` + `SE.CPK` + `BGM/VOICE.AWB` + `.PSP`/`.GMO` (e.g., *Anohana*)
    CpkAno,
    /// Feb 2013: Non-GPDA `DATA.cpk` + `STRM.cpk` + `.ssb` stack VM + `.lbd` + `.sup` (e.g., *Toaru Ensemble*)
    CpkSsb,
    /// Unrecognized / non-standard Guyzware build
    Unknown,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum AudioMiddleware {
    /// Gen 1.0 loose `sound/{bgm,se,voice}/` ADX + AHX + lip-sync voice `.dat` wrappers.
    CriLooseAdxAhx,
    CriAfsAdxAhx,
    CriAwbHca,
    /// `CPK`-packed HCA+ADX audio with embedded `systemSE.awb` and no loose `USRDIR/*.awb` (*Toaru Ensemble*).
    CriCpkHcaAdx,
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
    /// Gen 1.1b 2D layered GPDA bust-up sprite bundles (*Ookami Kakushi*).
    LayeredSprite2d,
    /// Gen 2.2 hybrid Live2D 1.x + 22-slot 2D layered GPDA bust-up sprites (*Henneko*).
    Live2dAndLayeredSprite2d,
    /// 5pb. 2D `.PSP` sprites + Sony `.GMO` 3D character models (*Anohana*).
    Sprite2dAndGmo3d,
    /// Live2D `.lbd` bundles + `.sup` TLV stand-up sprites (*Toaru Ensemble*).
    Live2dAndSup2d,
    /// PS3 PhyreEngine 3D `.dae.phyre` + 2D sprites (*Oreimo Happy End*).
    Phyre3dAndSprite2d,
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
    /// Gen 2.2 font container (`PSP_GAME/USRDIR/Font.gf` with `b"FONT"` magic).
    #[serde(default)]
    pub has_font_gf: bool,
    /// Data `.cpk` archives present under `PSP_GAME/USRDIR/`.
    #[serde(default)]
    pub has_cpk_archives: bool,
    /// Anonymous GPDA sprite bundles under `image_charactor` or `script_charactor`.
    #[serde(default)]
    pub has_layered_sprite_gpda: bool,
    /// Actpedia encyclopedia assets (`actpedia.dat`) present in seekmap.
    #[serde(default)]
    pub has_actpedia: bool,
    /// Sony `FONT00.PGF` font present under `PSP_GAME/USRDIR/`.
    #[serde(default)]
    pub has_pgf_font: bool,
    /// PS3 disc layout detected (`PS3_GAME/` or `PS3_DISC.SFB`).
    #[serde(default)]
    pub is_ps3: bool,
    /// 64-bit `GPDA64BY` container format detected in `first.dat`.
    #[serde(default)]
    pub has_gpda64: bool,
    /// PhyreEngine `.phyre` assets present in the seekmap.
    #[serde(default)]
    pub has_phyre_assets: bool,
    /// Count of CRI `.usm` video files on disc.
    #[serde(default)]
    pub usm_count: usize,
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

/// Inspects a mounted PSP UMD or PS3 disc to detect its Guyzware engine generation and feature flags.
pub fn detect_disc_features(umd: &mut UmdSource) -> Result<DiscFeatures> {
    let files = umd.list_files();
    let is_ps3 = umd.exists("PS3_GAME/PARAM.SFO")
        || umd.exists("PS3_DISC.SFB")
        || umd.exists("PS3_GAME/USRDIR/FIRST.DAT");
    let game_root = if is_ps3 { "PS3_GAME" } else { "PSP_GAME" };
    let usrdir_prefix = if is_ps3 {
        "ps3_game/usrdir/"
    } else {
        "psp_game/usrdir/"
    };

    let resource_dat_path = format!("{game_root}/USRDIR/resource.dat");
    let insdir_res_path = format!("{game_root}/INSDIR/RES.DAT");
    let first_dat_path = format!("{game_root}/USRDIR/first.dat");
    let envpsp_dat_path = format!("{game_root}/USRDIR/envpsp.dat");
    let flist_dir_path = format!("{game_root}/USRDIR/1flist.dir");
    let font_dat_path = format!("{game_root}/USRDIR/font.dat");
    let font_gf_path = format!("{game_root}/USRDIR/Font.gf");
    let pgf_font_path = format!("{game_root}/USRDIR/FONT00.PGF");

    let has_resource_dat = umd.exists(&resource_dat_path);
    let has_insdir_res = umd.exists(&insdir_res_path);
    let resource_archive_path = if has_insdir_res {
        Some(if is_ps3 {
            umd.find(&insdir_res_path)
                .map(|e| e.path.clone())
                .unwrap_or(insdir_res_path)
        } else {
            insdir_res_path
        })
    } else if has_resource_dat {
        Some(if is_ps3 {
            umd.find(&resource_dat_path)
                .map(|e| e.path.clone())
                .unwrap_or(resource_dat_path)
        } else {
            resource_dat_path
        })
    } else {
        None
    };

    let has_first_dat = umd.exists(&first_dat_path);
    let has_envpsp_dat = umd.exists(&envpsp_dat_path);
    let has_flist_dir = umd.exists(&flist_dir_path);
    let mut has_font_dat = umd.exists(&font_dat_path);
    let mut has_vl_flg = false;

    let has_font_gf = umd
        .read_range(&font_gf_path, 0, 4)
        .map(|m| m.as_slice() == b"FONT")
        .unwrap_or(false);
    let has_pgf_font = umd.exists(&pgf_font_path);

    let has_script_cpk = umd.exists(&format!("{game_root}/USRDIR/SCRIPT.cpk"));
    let has_graph_cpk = umd.exists(&format!("{game_root}/USRDIR/GRAPH.CPK"));
    let has_se_cpk = umd.exists(&format!("{game_root}/USRDIR/SE.CPK"));
    let has_data_cpk = umd.exists(&format!("{game_root}/USRDIR/DATA.cpk"));
    let has_strm_cpk = umd.exists(&format!("{game_root}/USRDIR/STRM.cpk"));
    let has_cpk_archives = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with(usrdir_prefix) && p.ends_with(".cpk")
    });

    let has_env_dir = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with(&format!("{usrdir_prefix}env/"))
    });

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
            if p.starts_with(usrdir_prefix) && p.ends_with(".awb") {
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
            p.starts_with(&format!("{usrdir_prefix}sound/"))
                && (p.ends_with(".adx") || p.ends_with(".ahx"))
        });
    let has_loose_scripts = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with(&format!("{usrdir_prefix}data/script/")) && p.ends_with(".dat")
    });
    let has_mpb_v1 = files.iter().any(|f| {
        let p = f.path.to_ascii_lowercase();
        p.starts_with(&format!("{usrdir_prefix}data/mp_")) && p.ends_with(".mpb")
    });
    let is_loose_filesystem =
        !has_first_dat && resource_archive_path.is_none() && !has_cpk_archives && has_loose_scripts;

    let pmf_count = files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".pmf"))
        .count();
    let usm_count = files
        .iter()
        .filter(|f| f.path.to_ascii_lowercase().ends_with(".usm"))
        .count();

    let is_cpk_ano = !has_first_dat
        && resource_archive_path.is_none()
        && has_script_cpk
        && has_graph_cpk
        && has_se_cpk;
    let is_cpk_ssb =
        !has_first_dat && resource_archive_path.is_none() && has_data_cpk && has_strm_cpk;

    let mut audio_middleware = if is_cpk_ssb {
        AudioMiddleware::CriCpkHcaAdx
    } else if has_awb {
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
    let mut has_layered_sprite_gpda = false;
    let mut has_actpedia = false;
    let mut has_script_charactor = false;
    let mut has_gpda64 = false;
    let mut has_phyre_assets = false;
    let mut portrait_backend = if is_cpk_ano {
        PortraitBackend::Sprite2dAndGmo3d
    } else if is_cpk_ssb {
        PortraitBackend::Live2dAndSup2d
    } else if has_mpb_v1 {
        PortraitBackend::MotionPortraitV1
    } else {
        PortraitBackend::Unknown
    };

    if has_first_dat {
        let first_bytes = umd.read_file(&first_dat_path)?;
        if let Ok(first_gpda) = GpdaArchive::parse(&first_bytes) {
            has_gpda64 = first_gpda.is_64bit;
            gpda_trailing_spaces = first_gpda.has_trailing_spaces();
            gpda_extensionless_containers = first_gpda.has_extensionless_entries();
            has_saveicon_dat = first_gpda.find("saveicon").is_some();
            if first_gpda.find("font_location").is_some()
                || first_gpda.find("font_location.dat").is_some()
            {
                has_font_dat = true;
            }
            if let Ok(text_sub) = first_gpda.open_nested("text") {
                if text_sub.has_trailing_spaces() {
                    gpda_trailing_spaces = true;
                }
                if text_sub.find("vl_flg.txt.gz").is_some() || text_sub.find("vl_flg.txt").is_some()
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
                let has_moc_or_mtn = hist.contains_key("moc") || hist.contains_key("mtn");
                let has_fmdl_or_fgeo2 = hist.contains_key("fmdl") || hist.contains_key("fgeo2");
                let has_funi = hist.contains_key("funi");
                has_phyre_assets = hist.contains_key("phyre")
                    || seekmap
                        .entries
                        .iter()
                        .any(|e| e.name.to_ascii_lowercase().ends_with(".phyre"));

                has_actpedia = seekmap.entries.iter().any(|e| {
                    let p = e.name.to_ascii_lowercase();
                    p == "actpedia.dat" || p == "actpedia"
                });
                has_script_charactor = seekmap.entries.iter().any(|e| {
                    let p = e.name.to_ascii_lowercase();
                    p == "script_charactor.dat" || p == "script_charactor"
                });

                if let Some(ref res_path) = resource_archive_path {
                    for entry in seekmap.leaf_entries() {
                        let pl = entry.path.to_ascii_lowercase();
                        let is_chara_gim = (pl.contains("/image_charactor")
                            || pl.contains("/script_charactor"))
                            && entry.name.to_ascii_lowercase().ends_with(".gim")
                            && entry.size >= 16;
                        if is_chara_gim {
                            if let Ok(raw) =
                                umd.read_range(res_path, entry.offset, entry.size as usize)
                            {
                                if let Ok(dec) = maybe_gunzip(&raw) {
                                    if GpdaArchive::is_gpda(&dec) {
                                        has_layered_sprite_gpda = true;
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }

                if has_funi {
                    has_funi_union = true;
                    portrait_backend = PortraitBackend::MotionPortraitUnion;
                } else if has_moc_or_mtn {
                    portrait_backend = PortraitBackend::Live2dV1;
                } else if has_fmdl_or_fgeo2 {
                    portrait_backend = PortraitBackend::MotionPortrait;
                } else if has_layered_sprite_gpda {
                    portrait_backend = PortraitBackend::LayeredSprite2d;
                }

                // Peek a few non-`.gz` `.gim` entries in the resource archive to catch
                // un-suffixed gzip payloads (e.g., all 1,900 `.gim` files in Gen 2.0c RES.DAT).
                if !has_unsuffixed_gzip {
                    if let Some(ref res_path) = resource_archive_path {
                        let mut peeked = 0usize;
                        for entry in seekmap.leaf_entries() {
                            if entry.name.to_ascii_lowercase().ends_with(".gim") && entry.size >= 2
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

    let is_gen3_0 = is_ps3 && (has_gpda64 || has_phyre_assets || has_env_dir || usm_count > 0);
    let is_gen2_2 = !is_ps3 && has_insdir_res && has_first_dat && has_envpsp_dat && has_font_gf;
    if is_gen3_0 {
        audio_middleware = AudioMiddleware::CriAwbHca;
        portrait_backend = PortraitBackend::Phyre3dAndSprite2d;
    } else if is_cpk_ano {
        audio_middleware = AudioMiddleware::CriAwbHca;
        portrait_backend = PortraitBackend::Sprite2dAndGmo3d;
    } else if is_cpk_ssb {
        audio_middleware = AudioMiddleware::CriCpkHcaAdx;
        portrait_backend = PortraitBackend::Live2dAndSup2d;
    } else if is_gen2_2 {
        audio_middleware = AudioMiddleware::CriAwbHca;
        portrait_backend = if has_script_charactor || has_layered_sprite_gpda {
            PortraitBackend::Live2dAndLayeredSprite2d
        } else {
            PortraitBackend::Live2dV1
        };
    }

    let generation = if is_gen3_0 {
        EngineGeneration::Gen3_0
    } else if is_cpk_ano {
        EngineGeneration::CpkAno
    } else if is_cpk_ssb {
        EngineGeneration::CpkSsb
    } else if is_gen2_2 {
        EngineGeneration::Gen2_2
    } else {
        match (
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
            (AudioMiddleware::CriAfsAdxAhx, PortraitBackend::LayeredSprite2d, _, false)
                if has_first_dat && has_resource_dat =>
            {
                EngineGeneration::Gen1_1b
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
        }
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
        has_font_gf,
        has_cpk_archives,
        has_layered_sprite_gpda,
        has_actpedia,
        has_pgf_font,
        is_ps3,
        has_gpda64,
        has_phyre_assets,
        usm_count,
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
    use std::path::{Path, PathBuf};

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
        root: &Path,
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

    #[test]
    fn detects_gen11b_with_layered_sprite_gpda_and_inner_trailing_spaces() {
        let dir = make_temp_dir("gen11b");
        let usrdir = dir.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        std::fs::write(usrdir.join("bgm.afs"), b"AFS\0").unwrap();
        std::fs::write(usrdir.join("1flist.dir"), b"bgm.afs\r\n").unwrap();

        let sprite_gpda = build_synthetic_gpda(&[("", b"0,0,280,512,\r\n")]);
        let sprite_gz = gz(&sprite_gpda);
        let mut res = vec![0u8; 4096];
        res[2048..2048 + sprite_gz.len()].copy_from_slice(&sprite_gz);
        std::fs::write(usrdir.join("resource.dat"), &res).unwrap();

        let sm_text = format!(
            "resource.dat 0 4096 0 0 2 \r\n\
             \tactpedia.dat 2048 0 0 0 0 \r\n\
             \timage_charactor.dat 2048 2048 0 0 1 \r\n\
             \t\tAN_A1.gim 2048 {} 0 \r\n",
            sprite_gz.len()
        );
        let text_sub = build_synthetic_gpda(&[("utf8.txt.gz ", &gz(b"ULJM05413"))]);
        let first = build_synthetic_gpda(&[
            ("seekmap.dat", &gz(sm_text.as_bytes())),
            ("text.dat", &text_sub),
        ]);
        std::fs::write(usrdir.join("first.dat"), &first).unwrap();

        let mut umd = UmdSource::open(&dir).unwrap();
        let f = detect_disc_features(&mut umd).unwrap();
        assert_eq!(f.generation, EngineGeneration::Gen1_1b);
        assert_eq!(f.audio_middleware, AudioMiddleware::CriAfsAdxAhx);
        assert_eq!(f.portrait_backend, PortraitBackend::LayeredSprite2d);
        assert!(f.gpda_trailing_spaces);
        assert!(f.has_layered_sprite_gpda);
        assert!(f.has_actpedia);
        assert!(f.has_unsuffixed_gzip);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_gen22_with_font_gf_and_script_charactor() {
        let dir = make_temp_dir("gen22");
        let usrdir = dir.join("PSP_GAME/USRDIR");
        let insdir = dir.join("PSP_GAME/INSDIR");
        std::fs::create_dir_all(&usrdir).unwrap();
        std::fs::create_dir_all(&insdir).unwrap();
        std::fs::write(usrdir.join("envpsp.dat"), b"ENV").unwrap();
        std::fs::write(
            usrdir.join("Font.gf"),
            b"FONT\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
        )
        .unwrap();
        std::fs::write(usrdir.join("voice.awb"), b"AFS2\x00\x00\x00\x00").unwrap();

        let sprite_gz = gz(&build_synthetic_gpda(&[("", b"0,0,256,512,")]));
        let mut res = vec![0u8; 4096];
        res[2048..2048 + sprite_gz.len()].copy_from_slice(&sprite_gz);
        std::fs::write(insdir.join("RES.DAT"), &res).unwrap();

        let sm_text = format!(
            "resource.dat 0 4096 0 0 2 \r\n\
             \tlive2d.dat  2048 0 0 0 1 \r\n\
             \t\tAZ.moc 2048 0 0 \r\n\
             \tscript_charactor.dat  2048 2048 0 0 1 \r\n\
             \t\tAZ_A.gim 2048 {} 0 \r\n",
            sprite_gz.len()
        );
        let first = build_synthetic_gpda(&[("seekmap.dat ", &gz(sm_text.as_bytes()))]);
        std::fs::write(usrdir.join("first.dat"), &first).unwrap();

        let mut umd = UmdSource::open(&dir).unwrap();
        let f = detect_disc_features(&mut umd).unwrap();
        assert_eq!(f.generation, EngineGeneration::Gen2_2);
        assert_eq!(f.audio_middleware, AudioMiddleware::CriAwbHca);
        assert_eq!(
            f.portrait_backend,
            PortraitBackend::Live2dAndLayeredSprite2d
        );
        assert!(f.has_font_gf);
        assert!(f.has_layered_sprite_gpda);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_cpk_ano_and_cpk_ssb() {
        let dir_ano = make_temp_dir("cpk_ano");
        let usr_ano = dir_ano.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(&usr_ano).unwrap();
        std::fs::write(usr_ano.join("SCRIPT.cpk"), b"CPK ").unwrap();
        std::fs::write(usr_ano.join("GRAPH.CPK"), b"CPK ").unwrap();
        std::fs::write(usr_ano.join("SE.CPK"), b"CPK ").unwrap();
        std::fs::write(usr_ano.join("BGM.AWB"), b"AFS2").unwrap();
        std::fs::write(usr_ano.join("FONT00.PGF"), b"PGF0").unwrap();
        let mut umd_ano = UmdSource::open(&dir_ano).unwrap();
        let fa = detect_disc_features(&mut umd_ano).unwrap();
        assert_eq!(fa.generation, EngineGeneration::CpkAno);
        assert_eq!(fa.audio_middleware, AudioMiddleware::CriAwbHca);
        assert_eq!(fa.portrait_backend, PortraitBackend::Sprite2dAndGmo3d);
        assert!(fa.has_cpk_archives);
        assert!(fa.has_pgf_font);
        let _ = std::fs::remove_dir_all(&dir_ano);

        let dir_ssb = make_temp_dir("cpk_ssb");
        let usr_ssb = dir_ssb.join("PSP_GAME/USRDIR");
        std::fs::create_dir_all(&usr_ssb).unwrap();
        std::fs::write(usr_ssb.join("DATA.cpk"), b"CPK ").unwrap();
        std::fs::write(usr_ssb.join("STRM.cpk"), b"CPK ").unwrap();
        let mut umd_ssb = UmdSource::open(&dir_ssb).unwrap();
        let fs = detect_disc_features(&mut umd_ssb).unwrap();
        assert_eq!(fs.generation, EngineGeneration::CpkSsb);
        assert_eq!(fs.audio_middleware, AudioMiddleware::CriCpkHcaAdx);
        assert_eq!(fs.portrait_backend, PortraitBackend::Live2dAndSup2d);
        assert!(fs.has_cpk_archives);
        assert!(!fs.has_pgf_font);
        let _ = std::fs::remove_dir_all(&dir_ssb);
    }

    #[test]
    fn detects_gen30_ps3_gpda64_phyre_env_and_usm() {
        use crate::gpda::build_synthetic_gpda64;

        let dir = make_temp_dir("gen30_ps3");
        let usrdir = dir.join("PS3_GAME/USRDIR");
        std::fs::create_dir_all(usrdir.join("MOVIE")).unwrap();
        std::fs::create_dir_all(usrdir.join("ENV")).unwrap();
        std::fs::write(dir.join("PS3_DISC.SFB"), b".SFB").unwrap();
        std::fs::write(usrdir.join("FONT.GF"), b"FONT\x00\x00\x00\x00").unwrap();
        std::fs::write(usrdir.join("VOICE.AWB"), b"AFS2\x00\x00\x00\x00").unwrap();
        std::fs::write(usrdir.join("MOVIE/OP.USM"), b"CRID").unwrap();
        std::fs::write(usrdir.join("ENV/STAGE.ENV"), b"ENV").unwrap();
        std::fs::write(usrdir.join("RESOURCE.DAT"), vec![0u8; 4096]).unwrap();

        let sm_text = "\
resource.dat 0 4096 0 0 1 \r\n\
\tmodel.dat 2048 2048 0 0 1 \r\n\
\t\tCHARA01.dae.phyre 2048 16 0 \r\n";
        let first = build_synthetic_gpda64(&[("seekmap.dat", &gz(sm_text.as_bytes()), 0)]);
        std::fs::write(usrdir.join("FIRST.DAT"), &first).unwrap();

        let mut umd = UmdSource::open(&dir).unwrap();
        let f = detect_disc_features(&mut umd).unwrap();
        assert_eq!(f.generation, EngineGeneration::Gen3_0);
        assert_eq!(f.audio_middleware, AudioMiddleware::CriAwbHca);
        assert_eq!(f.portrait_backend, PortraitBackend::Phyre3dAndSprite2d);
        assert!(f.is_ps3);
        assert!(f.has_gpda64);
        assert!(f.has_phyre_assets);
        assert!(f.has_font_gf);
        assert_eq!(f.usm_count, 1);
        assert_eq!(
            f.resource_archive_path.as_deref(),
            Some("PS3_GAME/USRDIR/RESOURCE.DAT")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
