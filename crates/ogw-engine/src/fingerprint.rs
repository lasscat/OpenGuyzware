use std::collections::BTreeMap;

use ogw_script::{Zz1Table, Zz2Table, Zz3Table, ZzSummary};
use ogw_vfs::{
    detect_disc_features, load_seekmap_from_first_dat, DiscFeatures, GpdaArchive, ParamSfo,
    UmdData, UmdSource, VfsError,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::profile::lookup_known_game;

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("VFS error: {0}")]
    Vfs(#[from] VfsError),

    #[error("script table error: {0}")]
    Script(#[from] ogw_script::ScriptError),

    #[error("graphics error: {0}")]
    Gfx(#[from] ogw_gfx::GfxError),

    #[error("audio error: {0}")]
    Audio(#[from] ogw_audio::AudioError),

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("JSON serialization error: {0}")]
    Json(#[from] serde_json::Error),

    #[error("scene runtime error: {0}")]
    Runtime(String),
}

pub type Result<T> = std::result::Result<T, EngineError>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstDatSummary {
    pub entry_count: usize,
    pub entries: Vec<FirstDatEntrySummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FirstDatEntrySummary {
    pub name: String,
    pub had_trailing_space: bool,
    pub size: u32,
    pub is_nested_gpda: bool,
    pub nested_count: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SeekmapSummary {
    pub root_name: String,
    pub root_size: u64,
    pub total_entries: usize,
    pub leaf_count: usize,
    pub top_level_containers: Vec<String>,
    pub extension_histogram: BTreeMap<String, usize>,
}

/// Clean, 100% copyright-free structural fingerprint for compatibility tracking on GitHub.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameFingerprint {
    pub schema_version: u32,
    pub disc_id: Option<String>,
    pub disc_version: Option<String>,
    pub disc_number: Option<u32>,
    pub disc_total: Option<u32>,
    pub known_catalog_title: Option<String>,
    pub umd_file_count: usize,
    pub features: DiscFeatures,
    pub first_dat: Option<FirstDatSummary>,
    pub seekmap: Option<SeekmapSummary>,
    pub zz_tables: Option<ZzSummary>,
    /// Number of `.cpk` archives under `PSP_GAME/USRDIR/` (used by `CpkAno` and `CpkSsb`).
    #[serde(default)]
    pub cpk_count: usize,
    /// Number of `.usm` Sofdec2 movies under `PS3_GAME/USRDIR/` (used by Gen 3.0 PS3 titles).
    #[serde(default)]
    pub usm_count: usize,
    /// SHA-256 computed strictly over structural metadata (UMD file paths + byte sizes).
    pub structure_sha256: String,
}

/// Generates a clean-room `GameFingerprint` from a mounted UMD ISO or extracted directory.
pub fn generate_fingerprint(umd: &mut UmdSource) -> Result<GameFingerprint> {
    let files = umd.list_files();
    let mut hasher = Sha256::new();
    for f in &files {
        hasher.update(f.path.as_bytes());
        hasher.update(b":");
        hasher.update(f.size.to_le_bytes());
        hasher.update(b"\n");
    }
    let structure_sha256 = format!("{:x}", hasher.finalize());

    let umd_data = umd
        .read_file("UMD_DATA.BIN")
        .ok()
        .and_then(|b| UmdData::parse(&b).ok());
    let param_sfo = ["PSP_GAME/PARAM.SFO", "PS3_GAME/PARAM.SFO"]
        .iter()
        .find_map(|p| umd.read_file(p).ok())
        .and_then(|b| ParamSfo::parse(&b).ok());

    let disc_id = umd_data
        .as_ref()
        .map(|u| u.disc_id.clone())
        .or_else(|| {
            param_sfo
                .as_ref()
                .and_then(|s| s.disc_id().map(str::to_string))
        })
        .or_else(|| {
            umd.read_file("PS3_DISC.SFB").ok().and_then(|b| {
                let text = String::from_utf8_lossy(&b);
                text.split('\0')
                    .map(str::trim)
                    .find(|s| {
                        s.len() == 10
                            && s.as_bytes()[4] == b'-'
                            && s.as_bytes()[..4].iter().all(u8::is_ascii_uppercase)
                            && s.as_bytes()[5..].iter().all(u8::is_ascii_digit)
                    })
                    .map(str::to_string)
            })
        });
    let disc_version = param_sfo
        .as_ref()
        .and_then(|s| s.disc_version().map(str::to_string))
        .or_else(|| umd_data.as_ref().map(|u| u.version.clone()));
    let disc_number = param_sfo.as_ref().and_then(ParamSfo::disc_number);
    let disc_total = param_sfo.as_ref().and_then(ParamSfo::disc_total);

    let known_catalog_title = disc_id
        .as_deref()
        .and_then(lookup_known_game)
        .map(|g| g.title.to_string());

    let features = detect_disc_features(umd)?;

    let mut first_dat_summary = None;
    let mut seekmap_summary = None;
    let mut zz_tables = None;

    let first_dat_path = [
        "PSP_GAME/USRDIR/first.dat",
        "PS3_GAME/USRDIR/FIRST.DAT",
        "PS3_GAME/USRDIR/first.dat",
    ]
    .iter()
    .copied()
    .find(|p| umd.exists(p));

    if let Some(fd_path) = first_dat_path {
        let first_bytes = umd.read_file(fd_path)?;
        if let Ok(gpda) = GpdaArchive::parse(&first_bytes) {
            let mut entries = Vec::with_capacity(gpda.entries().len());
            for (idx, e) in gpda.entries().iter().enumerate() {
                let payload = gpda.entry_bytes(idx)?;
                let is_nested = GpdaArchive::is_gpda(payload);
                let nested_count = if is_nested {
                    GpdaArchive::parse(payload).ok().map(|n| n.entries().len())
                } else {
                    None
                };
                entries.push(FirstDatEntrySummary {
                    name: e.name.clone(),
                    had_trailing_space: e.raw_name.ends_with(' '),
                    size: e.size as u32,
                    is_nested_gpda: is_nested,
                    nested_count,
                });
            }
            first_dat_summary = Some(FirstDatSummary {
                entry_count: entries.len(),
                entries,
            });

            if let Ok((map, _)) = load_seekmap_from_first_dat(&gpda) {
                seekmap_summary = Some(SeekmapSummary {
                    root_name: map.root_name.clone(),
                    root_size: map.root_size,
                    total_entries: map.entries.len(),
                    leaf_count: map.leaf_count(),
                    top_level_containers: map.top_level_containers(),
                    extension_histogram: map.extension_histogram(),
                });
            }

            if let Ok(script_gpda) = gpda.open_nested("script") {
                if let (Ok(z1), Ok(z2), Ok(z3)) = (
                    script_gpda
                        .read_decompressed("zz1.tmp")
                        .map_err(EngineError::from)
                        .and_then(|b| Ok(Zz1Table::parse(&b)?)),
                    script_gpda
                        .read_decompressed("zz2.tmp")
                        .map_err(EngineError::from)
                        .and_then(|b| Ok(Zz2Table::parse(&b)?)),
                    script_gpda
                        .read_decompressed("zz3.tmp")
                        .map_err(EngineError::from)
                        .and_then(|b| Ok(Zz3Table::parse(&b)?)),
                ) {
                    zz_tables = Some(ZzSummary {
                        zz1_script_count: z1.entries.len(),
                        zz2_record_count: z2.records.len(),
                        zz3_record_count: z3.records.len(),
                    });
                }
            }
        }
    }

    let cpk_count = files
        .iter()
        .filter(|f| {
            let low = f.path.to_ascii_lowercase();
            low.starts_with("psp_game/usrdir/") && low.ends_with(".cpk")
        })
        .count();

    let usm_count = files
        .iter()
        .filter(|f| {
            let low = f.path.to_ascii_lowercase();
            (low.starts_with("ps3_game/usrdir/") || low.starts_with("psp_game/usrdir/"))
                && low.ends_with(".usm")
        })
        .count();

    Ok(GameFingerprint {
        schema_version: 1,
        disc_id,
        disc_version,
        disc_number,
        disc_total,
        known_catalog_title,
        umd_file_count: files.len(),
        features,
        first_dat: first_dat_summary,
        seekmap: seekmap_summary,
        zz_tables,
        cpk_count,
        usm_count,
        structure_sha256,
    })
}
