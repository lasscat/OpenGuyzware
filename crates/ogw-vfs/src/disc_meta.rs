use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::detect::{detect_disc_features, AudioMiddleware, EngineGeneration, PortraitBackend};
use crate::error::Result;
use crate::iso::UmdSource;
use crate::multidisc::{format_disc_id, EnvPspDiscHeader};
use crate::sfo::{ParamSfo, UmdData};

/// Standard PSP cover art paths inside a UMD image or extracted directory.
pub const UMD_ICON0_PATH: &str = "PSP_GAME/ICON0.PNG";
pub const UMD_PIC1_PATH: &str = "PSP_GAME/PIC1.PNG";
pub const UMD_PARAM_SFO_PATH: &str = "PSP_GAME/PARAM.SFO";
pub const UMD_DATA_BIN_PATH: &str = "UMD_DATA.BIN";
pub const UMD_ENVPSP_PATH: &str = "PSP_GAME/USRDIR/envpsp.dat";

/// Standard PS3 disc metadata and cover art paths.
pub const PS3_ICON0_PATH: &str = "PS3_GAME/ICON0.PNG";
pub const PS3_PIC1_PATH: &str = "PS3_GAME/PIC1.PNG";
pub const PS3_PARAM_SFO_PATH: &str = "PS3_GAME/PARAM.SFO";
pub const PS3_DISC_SFB_PATH: &str = "PS3_DISC.SFB";

/// Parses the title ID stored at offset `0x220..0x230` in a PS3 `PS3_DISC.SFB` file.
pub fn parse_ps3_disc_sfb_title_id(data: &[u8]) -> Option<String> {
    if data.len() < 0x230 {
        return None;
    }
    let slice = &data[0x220..0x230];
    let text = String::from_utf8_lossy(slice)
        .trim_matches(|c: char| c == '\0' || c.is_ascii_whitespace())
        .to_string();
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_graphic() || b == b'-') {
        return None;
    }
    Some(text)
}

/// Raw PNG cover art bytes extracted directly from a PSP UMD disc (`ICON0.PNG` and `PIC1.PNG`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiscCoverArt {
    /// Small game icon (`PSP_GAME/ICON0.PNG`, typically 144×80 PNG).
    pub icon0_png: Option<Vec<u8>>,
    /// Full-screen background artwork (`PSP_GAME/PIC1.PNG`, typically 480×272 PNG).
    pub pic1_png: Option<Vec<u8>>,
}

/// Complete disc metadata and optional cover art inspected from an `.iso` file or extracted UMD directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscMetadata {
    /// Canonical hyphenated PSP disc ID (e.g. `"NPJH-50568"`, `"ULJS-00186"`).
    pub disc_id: String,
    /// Shared logical series ID derived from `envpsp.dat` multi-disc header (`disc1_id`) or `disc_id`.
    pub logical_series_id: String,
    /// Game title from `PSP_GAME/PARAM.SFO` (`TITLE`), falling back to `envpsp.dat`.
    pub title: Option<String>,
    /// 1-based disc index (`1`, `2`, ...).
    pub disc_number: u8,
    /// Total discs in this release (from `PARAM.SFO` `DISC_TOTAL` or `envpsp.dat` partners).
    pub disc_total: u8,
    /// All partner disc IDs declared in `envpsp.dat` (e.g. `["NPJH-50568", "NPJH-50569"]`).
    pub partner_disc_ids: Vec<String>,
    pub generation: EngineGeneration,
    pub audio_middleware: AudioMiddleware,
    pub portrait_backend: PortraitBackend,
    pub has_icon0: bool,
    pub has_pic1: bool,
    #[serde(skip)]
    pub cover_art: DiscCoverArt,
}

/// Reads `ICON0.PNG` and `PIC1.PNG` directly from an open [`UmdSource`] (PSP or PS3 layout).
pub fn extract_umd_cover_art(umd: &mut UmdSource) -> DiscCoverArt {
    let icon0_png = umd
        .read_file(UMD_ICON0_PATH)
        .or_else(|_| umd.read_file(PS3_ICON0_PATH))
        .ok()
        .filter(|b| is_png_signature(b));
    let pic1_png = umd
        .read_file(UMD_PIC1_PATH)
        .or_else(|_| umd.read_file(PS3_PIC1_PATH))
        .ok()
        .filter(|b| is_png_signature(b));
    DiscCoverArt {
        icon0_png,
        pic1_png,
    }
}

/// Inspects a PSP `.iso` image, PS3 `.iso` image, or extracted disc directory for its `PARAM.SFO`
/// title, disc ID, multi-disc pairing metadata (`envpsp.dat` / `DISC_NUMBER`), engine generation,
/// and optionally extracts raw `ICON0.PNG` and `PIC1.PNG` cover art.
pub fn inspect_disc_metadata(path: impl AsRef<Path>, read_cover_art: bool) -> Result<DiscMetadata> {
    let mut umd = UmdSource::open(path)?;
    let features = detect_disc_features(&mut umd)?;

    let umd_data = umd
        .read_file(UMD_DATA_BIN_PATH)
        .ok()
        .and_then(|b| UmdData::parse(&b).ok());
    let sfo = umd
        .read_file(UMD_PARAM_SFO_PATH)
        .or_else(|_| umd.read_file(PS3_PARAM_SFO_PATH))
        .ok()
        .and_then(|b| ParamSfo::parse(&b).ok());
    let ps3_sfb_id = umd
        .read_file(PS3_DISC_SFB_PATH)
        .ok()
        .and_then(|b| parse_ps3_disc_sfb_title_id(&b));
    let envpsp = umd
        .read_file(UMD_ENVPSP_PATH)
        .ok()
        .and_then(|b| EnvPspDiscHeader::parse(&b));

    let disc_id = umd_data
        .as_ref()
        .map(|u| format_disc_id(&u.disc_id))
        .or_else(|| sfo.as_ref().and_then(|s| s.disc_id()).map(format_disc_id))
        .or_else(|| ps3_sfb_id.as_deref().map(format_disc_id))
        .or_else(|| {
            envpsp
                .as_ref()
                .and_then(|e| e.active_disc_id.as_deref())
                .map(format_disc_id)
        })
        .unwrap_or_else(|| "UNKNOWN".to_string());

    let title = sfo
        .as_ref()
        .and_then(|s| s.title())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| {
            envpsp
                .as_ref()
                .and_then(|e| e.title.as_deref())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        });

    let mut partner_disc_ids = Vec::new();
    if let Some(ref e) = envpsp {
        if let Some(ref d1) = e.disc1_id {
            let f = format_disc_id(d1);
            if !f.is_empty() {
                partner_disc_ids.push(f);
            }
        }
        if let Some(ref d2) = e.disc2_id {
            let f = format_disc_id(d2);
            if !f.is_empty() && !partner_disc_ids.contains(&f) {
                partner_disc_ids.push(f);
            }
        }
    }

    let disc_number = envpsp
        .as_ref()
        .and_then(EnvPspDiscHeader::disc_number)
        .or_else(|| {
            sfo.as_ref()
                .and_then(|s| s.disc_number())
                .map(|n| n.clamp(1, 16) as u8)
        })
        .unwrap_or(1);

    let disc_total = sfo
        .as_ref()
        .and_then(|s| s.disc_total())
        .map(|n| n.clamp(1, 16) as u8)
        .unwrap_or(1)
        .max(partner_disc_ids.len().min(16) as u8)
        .max(disc_number);

    let logical_series_id = partner_disc_ids
        .first()
        .cloned()
        .unwrap_or_else(|| disc_id.clone());

    let has_icon0 = umd.exists(UMD_ICON0_PATH) || umd.exists(PS3_ICON0_PATH);
    let has_pic1 = umd.exists(UMD_PIC1_PATH) || umd.exists(PS3_PIC1_PATH);
    let cover_art = if read_cover_art {
        extract_umd_cover_art(&mut umd)
    } else {
        DiscCoverArt::default()
    };

    Ok(DiscMetadata {
        disc_id,
        logical_series_id,
        title,
        disc_number,
        disc_total,
        partner_disc_ids,
        generation: features.generation,
        audio_middleware: features.audio_middleware,
        portrait_backend: features.portrait_backend,
        has_icon0,
        has_pic1,
        cover_art,
    })
}

/// Checks whether a directory looks like an extracted PSP UMD or PS3 disc root.
pub fn is_extracted_umd_dir(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    dir.join("UMD_DATA.BIN").is_file()
        || dir.join("PSP_GAME/PARAM.SFO").is_file()
        || dir.join("PSP_GAME/USRDIR/first.dat").is_file()
        || dir.join("PS3_GAME/PARAM.SFO").is_file()
        || dir.join("PS3_DISC.SFB").is_file()
        || dir.join("PS3_GAME/USRDIR/FIRST.DAT").is_file()
}

fn is_png_signature(data: &[u8]) -> bool {
    data.len() >= 8 && &data[0..8] == b"\x89PNG\r\n\x1a\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_param_sfo(
        disc_id: &str,
        title: &str,
        disc_num: u32,
        disc_total: u32,
    ) -> Vec<u8> {
        let mut keys = Vec::new();
        let mut data = Vec::new();
        let mut index_entries: Vec<(u16, u16, u32, u32, u32)> = Vec::new();

        fn push_str(
            keys: &mut Vec<u8>,
            data: &mut Vec<u8>,
            index: &mut Vec<(u16, u16, u32, u32, u32)>,
            k: &str,
            v: &str,
        ) {
            let k_off = keys.len() as u16;
            keys.extend_from_slice(k.as_bytes());
            keys.push(0);
            let d_off = data.len() as u32;
            let raw = v.as_bytes();
            let d_len = (raw.len() + 1) as u32;
            let d_max = d_len.div_ceil(4) * 4;
            data.extend_from_slice(raw);
            data.resize(data.len() + (d_max as usize - raw.len()), 0);
            index.push((k_off, 0x0204, d_len, d_max, d_off));
        }

        fn push_u32(
            keys: &mut Vec<u8>,
            data: &mut Vec<u8>,
            index: &mut Vec<(u16, u16, u32, u32, u32)>,
            k: &str,
            v: u32,
        ) {
            let k_off = keys.len() as u16;
            keys.extend_from_slice(k.as_bytes());
            keys.push(0);
            let d_off = data.len() as u32;
            data.extend_from_slice(&v.to_le_bytes());
            index.push((k_off, 0x0404, 4, 4, d_off));
        }

        push_str(&mut keys, &mut data, &mut index_entries, "DISC_ID", disc_id);
        push_u32(
            &mut keys,
            &mut data,
            &mut index_entries,
            "DISC_NUMBER",
            disc_num,
        );
        push_u32(
            &mut keys,
            &mut data,
            &mut index_entries,
            "DISC_TOTAL",
            disc_total,
        );
        push_str(&mut keys, &mut data, &mut index_entries, "TITLE", title);

        while keys.len() % 4 != 0 {
            keys.push(0);
        }

        let key_start = 20u32 + (index_entries.len() as u32) * 16;
        let data_start = key_start + keys.len() as u32;

        let mut out = Vec::new();
        out.extend_from_slice(b"\x00PSF");
        out.extend_from_slice(&0x0000_0101u32.to_le_bytes());
        out.extend_from_slice(&key_start.to_le_bytes());
        out.extend_from_slice(&data_start.to_le_bytes());
        out.extend_from_slice(&(index_entries.len() as u32).to_le_bytes());
        for (ko, fmt, dlen, dmax, doff) in index_entries {
            out.extend_from_slice(&ko.to_le_bytes());
            out.extend_from_slice(&fmt.to_le_bytes());
            out.extend_from_slice(&dlen.to_le_bytes());
            out.extend_from_slice(&dmax.to_le_bytes());
            out.extend_from_slice(&doff.to_le_bytes());
        }
        out.extend_from_slice(&keys);
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn extracts_param_sfo_title_and_icon0_pic1_png_from_umd_dir() {
        let dir = std::env::temp_dir().join(format!(
            "ogw_disc_meta_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::write(
            dir.join("UMD_DATA.BIN"),
            b"ULJS-00186|0000000000000000|0001|G             |",
        )
        .unwrap();
        std::fs::write(
            dir.join("PSP_GAME/PARAM.SFO"),
            build_synthetic_param_sfo("ULJS00186", "Toradora! Portable!", 1, 1),
        )
        .unwrap();
        let fake_png_icon = b"\x89PNG\r\n\x1a\nICON0_DATA";
        let fake_png_pic1 = b"\x89PNG\r\n\x1a\nPIC1_DATA";
        std::fs::write(dir.join("PSP_GAME/ICON0.PNG"), fake_png_icon).unwrap();
        std::fs::write(dir.join("PSP_GAME/PIC1.PNG"), fake_png_pic1).unwrap();

        assert!(is_extracted_umd_dir(&dir));
        let meta = inspect_disc_metadata(&dir, true).unwrap();
        assert_eq!(meta.disc_id, "ULJS-00186");
        assert_eq!(meta.logical_series_id, "ULJS-00186");
        assert_eq!(meta.title.as_deref(), Some("Toradora! Portable!"));
        assert_eq!(meta.disc_number, 1);
        assert_eq!(meta.disc_total, 1);
        assert!(meta.has_icon0);
        assert!(meta.has_pic1);
        assert_eq!(
            meta.cover_art.icon0_png.as_deref(),
            Some(&fake_png_icon[..])
        );
        assert_eq!(meta.cover_art.pic1_png.as_deref(), Some(&fake_png_pic1[..]));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn inspects_ps3_disc_metadata_and_sfb_fallback() {
        let dir = std::env::temp_dir().join(format!(
            "ogw_ps3_meta_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(dir.join("PS3_GAME/USRDIR")).unwrap();

        let mut sfb = vec![0u8; 0x300];
        sfb[0..4].copy_from_slice(b".SFB");
        sfb[0x220..0x22A].copy_from_slice(b"BLJS-10238");
        std::fs::write(dir.join("PS3_DISC.SFB"), &sfb).unwrap();

        let fake_png_icon = b"\x89PNG\r\n\x1a\nPS3_ICON0";
        let fake_png_pic1 = b"\x89PNG\r\n\x1a\nPS3_PIC1";
        std::fs::write(dir.join("PS3_GAME/ICON0.PNG"), fake_png_icon).unwrap();
        std::fs::write(dir.join("PS3_GAME/PIC1.PNG"), fake_png_pic1).unwrap();

        assert!(is_extracted_umd_dir(&dir));
        let meta = inspect_disc_metadata(&dir, true).unwrap();
        assert_eq!(meta.disc_id, "BLJS-10238");
        assert!(meta.has_icon0);
        assert!(meta.has_pic1);
        assert_eq!(
            meta.cover_art.icon0_png.as_deref(),
            Some(&fake_png_icon[..])
        );
        assert_eq!(meta.cover_art.pic1_png.as_deref(), Some(&fake_png_pic1[..]));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
