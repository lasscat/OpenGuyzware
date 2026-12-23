use std::collections::BTreeMap;
use std::path::PathBuf;

use ogw_audio::{decode_audio, AfsReader, AwbReader, DecodedAudio};
use ogw_engine::lookup_known_game;
use ogw_gfx::{decode_gim, DecodedGim, GIM_MAGIC};
use ogw_vfs::{
    maybe_gunzip, AssetLocation, GpdaArchive, MountedVfs, ParamSfo, SeekmapEntry, UmdData,
};
use ogw_video::{PsmfDemuxer, PsmfHeader};

/// A decoded GIM image layer (standalone GIM or one sub-layer inside a GPDA sprite bundle).
#[derive(Debug, Clone)]
pub struct DecodedLayer {
    pub label: String,
    pub image: DecodedGim,
}

/// Top-level container grouping in the seekmap tree UI.
#[derive(Debug, Clone)]
pub struct SeekmapGroup {
    pub container: String,
    pub entries: Vec<SeekmapEntry>,
}

/// Audio bank summary exposed in the explorer sidebar.
#[derive(Debug, Clone)]
pub struct AudioBankInfo {
    pub umd_path: String,
    pub display_name: String,
    pub is_afs: bool,
    pub track_count: usize,
    /// Optional track names (available for CRI AFS banks with filename tables).
    pub track_names: Vec<String>,
}

/// Resident `first.dat` asset entry (GIM or CRI audio).
#[derive(Debug, Clone)]
pub struct ResidentAsset {
    pub container: String,
    pub name: String,
    pub size: u32,
    pub is_gim: bool,
    pub is_audio: bool,
}

/// Summary of a `.pmf` cutscene on the disc.
#[derive(Debug, Clone)]
pub struct PmfEntryInfo {
    pub umd_path: String,
    pub display_name: String,
    pub size: u64,
    pub header: Option<PsmfHeader>,
}

/// Complete mounted disc catalog powering `ogw-desktop`.
pub struct AssetCatalog {
    pub vfs: MountedVfs,
    pub disc_title: String,
    pub disc_id: String,
    pub seekmap_groups: Vec<SeekmapGroup>,
    pub resident_assets: Vec<ResidentAsset>,
    pub audio_banks: Vec<AudioBankInfo>,
    pub pmf_entries: Vec<PmfEntryInfo>,
}

impl AssetCatalog {
    pub fn open(
        umd_path: PathBuf,
        override_dirs: &[PathBuf],
        verify_crc: bool,
    ) -> Result<Self, Box<dyn std::error::Error>> {
        let mut vfs = MountedVfs::open(&umd_path)?;
        vfs.set_verify_crc(verify_crc);
        for dir in override_dirs {
            vfs.push_override_dir(dir);
        }

        let umd_data = vfs
            .umd_mut()
            .read_file("UMD_DATA.BIN")
            .ok()
            .and_then(|b| UmdData::parse(&b).ok());
        let param_sfo = vfs
            .umd_mut()
            .read_file("PSP_GAME/PARAM.SFO")
            .ok()
            .and_then(|b| ParamSfo::parse(&b).ok());

        let disc_id = umd_data
            .as_ref()
            .map(|u| u.disc_id.clone())
            .or_else(|| {
                param_sfo
                    .as_ref()
                    .and_then(|s| s.disc_id().map(str::to_string))
            })
            .unwrap_or_else(|| "UNKNOWN".to_string());

        let disc_title = lookup_known_game(&disc_id)
            .map(|g| g.title.to_string())
            .or_else(|| {
                param_sfo
                    .as_ref()
                    .and_then(|s| s.title().map(str::to_string))
            })
            .unwrap_or_else(|| {
                umd_path
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "OpenGuyzware UMD".to_string())
            });

        // Group seekmap leaf entries by top-level container
        let mut group_map: BTreeMap<String, Vec<SeekmapEntry>> = BTreeMap::new();
        if let Some(map) = vfs.seekmap() {
            for entry in map.leaf_entries() {
                let rel = map.relative_path(entry);
                let top = rel.split('/').next().unwrap_or(&map.root_name).to_string();
                group_map.entry(top).or_default().push(entry.clone());
            }
        }
        let seekmap_groups = group_map
            .into_iter()
            .map(|(container, entries)| SeekmapGroup { container, entries })
            .collect();

        // Index resident first.dat GIM and audio assets
        let mut resident_assets = Vec::new();
        if let Ok(first) = vfs.first_dat() {
            for (idx, top) in first.entries().iter().enumerate() {
                if let Ok(raw) = first.entry_bytes(idx) {
                    if let Ok(sub) = GpdaArchive::parse(raw) {
                        for e in sub.entries() {
                            let low = e.name.to_ascii_lowercase();
                            let is_gim = low.ends_with(".gim") || low.ends_with(".gim.gz");
                            let is_audio = low.ends_with(".adx")
                                || low.ends_with(".ahx")
                                || low.ends_with(".hca");
                            if is_gim || is_audio {
                                resident_assets.push(ResidentAsset {
                                    container: top.name.clone(),
                                    name: e.name.clone(),
                                    size: e.size,
                                    is_gim,
                                    is_audio,
                                });
                            }
                        }
                    }
                }
            }
        }

        // Index UMD .afs / .awb streaming audio banks and .pmf cutscenes
        let mut audio_banks = Vec::new();
        let mut pmf_entries = Vec::new();
        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            let display_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
            if low.ends_with(".afs") {
                if let Ok(reader) = vfs.open_umd_reader(&f.path) {
                    if let Ok(afs) = AfsReader::open(reader) {
                        let track_names = afs
                            .entries()
                            .iter()
                            .enumerate()
                            .map(|(i, e)| e.name.clone().unwrap_or_else(|| format!("track_{i:05}")))
                            .collect();
                        audio_banks.push(AudioBankInfo {
                            umd_path: f.path.clone(),
                            display_name,
                            is_afs: true,
                            track_count: afs.len(),
                            track_names,
                        });
                    }
                }
            } else if low.ends_with(".awb") {
                if let Ok(reader) = vfs.open_umd_reader(&f.path) {
                    if let Ok(awb) = AwbReader::open(reader) {
                        let track_names = awb
                            .entries()
                            .iter()
                            .map(|e| format!("cue_{:05}", e.cue_id))
                            .collect();
                        audio_banks.push(AudioBankInfo {
                            umd_path: f.path.clone(),
                            display_name,
                            is_afs: false,
                            track_count: awb.len(),
                            track_names,
                        });
                    }
                }
            } else if low.ends_with(".pmf") {
                let header = vfs
                    .open_umd_reader(&f.path)
                    .ok()
                    .and_then(|r| PsmfDemuxer::open(r).ok())
                    .map(|d| d.header().clone());
                pmf_entries.push(PmfEntryInfo {
                    umd_path: f.path.clone(),
                    display_name,
                    size: f.size,
                    header,
                });
            }
        }

        Ok(Self {
            vfs,
            disc_title,
            disc_id,
            seekmap_groups,
            resident_assets,
            audio_banks,
            pmf_entries,
        })
    }

    /// Loads and decodes a seekmap entry as one or more GIM layers
    /// (unpacking GPDA-wrapped character sprite bundles automatically).
    pub fn load_seekmap_gim(
        &mut self,
        entry: &SeekmapEntry,
    ) -> Result<(Vec<DecodedLayer>, bool), String> {
        let from_override = matches!(
            self.vfs.locate(&entry.path),
            Some(AssetLocation::Override(_))
        );
        let raw = self
            .vfs
            .read_seekmap_entry(entry)
            .map_err(|e| e.to_string())?;
        let layers = decode_gim_or_bundle(&entry.name, &raw)?;
        Ok((layers, from_override))
    }

    /// Loads and decodes a resident `first.dat` GIM entry.
    pub fn load_resident_gim(
        &mut self,
        asset: &ResidentAsset,
    ) -> Result<Vec<DecodedLayer>, String> {
        let vpath = format!("first.dat/{}/{}", asset.container, asset.name);
        let raw = self.vfs.read_virtual(&vpath).map_err(|e| e.to_string())?;
        decode_gim_or_bundle(&asset.name, &raw)
    }

    /// Loads and decodes a resident `first.dat` CRI audio entry.
    pub fn load_resident_audio(&mut self, asset: &ResidentAsset) -> Result<DecodedAudio, String> {
        let vpath = format!("first.dat/{}/{}", asset.container, asset.name);
        let raw = self.vfs.read_virtual(&vpath).map_err(|e| e.to_string())?;
        decode_audio(&raw).map_err(|e| e.to_string())
    }

    /// Streams and decodes a single track from a UMD `.afs` or `.awb` bank.
    pub fn load_bank_track(
        &mut self,
        bank: &AudioBankInfo,
        track_index: usize,
    ) -> Result<DecodedAudio, String> {
        let reader = self
            .vfs
            .open_umd_reader(&bank.umd_path)
            .map_err(|e| e.to_string())?;
        let raw = if bank.is_afs {
            let mut afs = AfsReader::open(reader).map_err(|e| e.to_string())?;
            afs.read_entry(track_index).map_err(|e| e.to_string())?
        } else {
            let mut awb = AwbReader::open(reader).map_err(|e| e.to_string())?;
            awb.read_entry(track_index).map_err(|e| e.to_string())?
        };
        decode_audio(&raw).map_err(|e| e.to_string())
    }
}

/// Decodes either a standalone GIM (raw or gzipped) or a GPDA-wrapped multi-layer GIM sprite bundle.
pub fn decode_gim_or_bundle(label: &str, raw: &[u8]) -> Result<Vec<DecodedLayer>, String> {
    let dec = maybe_gunzip(raw).map_err(|e| e.to_string())?;
    if GpdaArchive::is_gpda(&dec) {
        let bundle = GpdaArchive::parse(&dec).map_err(|e| e.to_string())?;
        let mut layers = Vec::new();
        for (idx, e) in bundle.entries().iter().enumerate() {
            let sub_raw = bundle.entry_bytes(idx).map_err(|err| err.to_string())?;
            let sub_dec = maybe_gunzip(sub_raw).map_err(|err| err.to_string())?;
            if sub_dec.len() >= 11 && &sub_dec[0..11] == GIM_MAGIC {
                let img = decode_gim(&sub_dec).map_err(|err| err.to_string())?;
                layers.push(DecodedLayer {
                    label: format!("Layer {} ({})", idx, e.name),
                    image: img,
                });
            }
        }
        if layers.is_empty() {
            Err(format!("GPDA bundle {label} contains no GIM layers"))
        } else {
            Ok(layers)
        }
    } else {
        let img = decode_gim(&dec).map_err(|e| e.to_string())?;
        Ok(vec![DecodedLayer {
            label: label.to_string(),
            image: img,
        }])
    }
}

/// Filters a list of seekmap entries by case-insensitive substring and optional GIM-only toggle.
pub fn filter_seekmap_entries<'a>(
    entries: &'a [SeekmapEntry],
    query: &str,
    gim_only: bool,
) -> Vec<&'a SeekmapEntry> {
    let q = query.trim().to_ascii_lowercase();
    entries
        .iter()
        .filter(|e| {
            let low = e.name.to_ascii_lowercase();
            if gim_only && !(low.ends_with(".gim") || low.ends_with(".gim.gz")) {
                return false;
            }
            q.is_empty() || e.path.to_ascii_lowercase().contains(&q)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_seekmap_entries_by_query_and_gim_flag() {
        let entries = vec![
            SeekmapEntry {
                path: "res.dat/image_bg/BG00A.gim".into(),
                name: "BG00A.gim".into(),
                depth: 2,
                offset: 0,
                size: 100,
                crc32: 0,
                child_count: None,
            },
            SeekmapEntry {
                path: "res.dat/script/SCENE01.obj.gz".into(),
                name: "SCENE01.obj.gz".into(),
                depth: 2,
                offset: 100,
                size: 200,
                crc32: 0,
                child_count: None,
            },
        ];

        assert_eq!(filter_seekmap_entries(&entries, "", true).len(), 1);
        assert_eq!(filter_seekmap_entries(&entries, "scene", false).len(), 1);
        assert_eq!(filter_seekmap_entries(&entries, "bg00", true).len(), 1);
    }
}
