use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::sync::{Arc, Mutex};

use ogw_audio::{
    decode_audio, decode_yakusoku_voice_dat, inspect_audio, is_yakusoku_voice_dat,
    parse_yakusoku_voice_dat, AcbCueTable, AfsReader, AwbEntry, AwbReader, DecodedAudio,
    VolEnvelope,
};
use ogw_script::{BtdTopicTable, SeList, YakusokuMapTable};
use ogw_vfs::{maybe_gunzip, EngineGeneration, GpdaArchive, MountedVfs};

use crate::fingerprint::Result;

use super::{
    AudioBankRef, CachedBankIndex, CachedBankKind, ResolvedAudioHeader, ResolvedAudioTrack,
    SceneAssetResolver, UiSfxKind,
};

impl SceneAssetResolver {
    /// Resolves a loose Gen 1.0 `.adx` BGM track path (`sound/bgm/<name>.adx`).
    fn find_loose_bgm_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let stem = q
            .rsplit('/')
            .next()
            .unwrap_or(&q)
            .strip_suffix(".adx")
            .unwrap_or(q.rsplit('/').next().unwrap_or(&q));
        self.loose_bgm_by_stem
            .get(&q)
            .or_else(|| self.loose_bgm_by_stem.get(stem))
            .or_else(|| {
                // Yakusoku scripts sometimes reference `bgm1001` vs `bgm_1001`
                if let Some(rest) = stem.strip_prefix("bgm") {
                    let alt = if let Some(s) = rest.strip_prefix('_') {
                        format!("bgm{s}")
                    } else {
                        format!("bgm_{rest}")
                    };
                    self.loose_bgm_by_stem.get(&alt)
                } else {
                    None
                }
            })
            .cloned()
    }

    /// Inspects header metadata for a loose Gen 1.0 BGM `.adx` track.
    pub fn inspect_loose_bgm_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(path) = self.find_loose_bgm_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let info = inspect_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioHeader {
            bank_path: path,
            track_label: label,
            info,
        }))
    }

    /// Decodes a loose Gen 1.0 BGM `.adx` track to PCM16.
    pub fn decode_loose_bgm(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(path) = self.find_loose_bgm_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let decoded = decode_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioTrack {
            bank_path: path,
            track_label: label,
            decoded,
        }))
    }

    fn find_loose_se_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let stem = q
            .rsplit('/')
            .next()
            .unwrap_or(&q)
            .strip_suffix(".adx")
            .unwrap_or(q.rsplit('/').next().unwrap_or(&q));
        self.loose_se_by_stem
            .get(&q)
            .or_else(|| self.loose_se_by_stem.get(stem))
            .cloned()
    }

    /// Inspects header metadata for a loose Gen 1.0 SE `.adx` track.
    pub fn inspect_loose_se_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(path) = self.find_loose_se_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let info = inspect_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioHeader {
            bank_path: path,
            track_label: label,
            info,
        }))
    }

    /// Decodes a loose Gen 1.0 SE `.adx` track to PCM16.
    pub fn decode_loose_se(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(path) = self.find_loose_se_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let decoded = decode_audio(&raw)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        Ok(Some(ResolvedAudioTrack {
            bank_path: path,
            track_label: label,
            decoded,
        }))
    }

    fn find_loose_voice_path(&self, query: &str) -> Option<String> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf
            .strip_suffix(".dat")
            .or_else(|| leaf.strip_suffix(".ahx"))
            .unwrap_or(leaf);
        self.loose_voice_by_stem
            .get(&q)
            .or_else(|| self.loose_voice_by_stem.get(leaf))
            .or_else(|| self.loose_voice_by_stem.get(stem))
            .cloned()
    }

    /// Inspects a loose Gen 1.0 voice `.dat` (60 Hz lip-sync envelope + embedded AHX) or `.ahx`.
    pub fn inspect_loose_voice_header(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<(ResolvedAudioHeader, Option<VolEnvelope>)>> {
        let Some(path) = self.find_loose_voice_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        if is_yakusoku_voice_dat(&raw) {
            let parsed = parse_yakusoku_voice_dat(&raw)?;
            let info = parsed.ahx_header.to_audio_info();
            let env = parsed.to_vol_envelope();
            return Ok(Some((
                ResolvedAudioHeader {
                    bank_path: path,
                    track_label: label,
                    info,
                },
                Some(env),
            )));
        }
        let info = inspect_audio(&raw)?;
        Ok(Some((
            ResolvedAudioHeader {
                bank_path: path,
                track_label: label,
                info,
            },
            None,
        )))
    }

    /// Decodes a loose Gen 1.0 voice `.dat` (returning both PCM16 and its 60 Hz `VolEnvelope`) or `.ahx`.
    pub fn decode_loose_voice(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<(ResolvedAudioTrack, Option<VolEnvelope>)>> {
        let Some(path) = self.find_loose_voice_path(query) else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        let label = path.rsplit('/').next().unwrap_or(&path).to_string();
        if is_yakusoku_voice_dat(&raw) {
            let (decoded, env) = decode_yakusoku_voice_dat(&raw)?;
            return Ok(Some((
                ResolvedAudioTrack {
                    bank_path: path,
                    track_label: label,
                    decoded,
                },
                Some(env),
            )));
        }
        let decoded = decode_audio(&raw)?;
        Ok(Some((
            ResolvedAudioTrack {
                bank_path: path,
                track_label: label,
                decoded,
            },
            None,
        )))
    }

    /// Loads a Gen 1.0 `BTD\0` S.O.S. conversation topic table (`data/mp/<name>.btd`).
    pub fn load_btd_table(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<BtdTopicTable>> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf.strip_suffix(".btd").unwrap_or(leaf);
        let found = self
            .loose_btd_by_stem
            .get(&q)
            .or_else(|| self.loose_btd_by_stem.get(leaf))
            .or_else(|| self.loose_btd_by_stem.get(stem))
            .cloned();
        let Some(path) = found else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        Ok(Some(BtdTopicTable::parse(&raw)?))
    }

    /// Loads a Gen 1.0 School Festival map event table (`data/map/map*.bin`).
    pub fn load_yakusoku_map(
        &self,
        vfs: &mut MountedVfs,
        query: &str,
    ) -> Result<Option<YakusokuMapTable>> {
        let q = query.trim().replace('\\', "/").to_ascii_lowercase();
        let leaf = q.rsplit('/').next().unwrap_or(&q);
        let stem = leaf.strip_suffix(".bin").unwrap_or(leaf);
        let found = self
            .loose_map_by_stem
            .get(&q)
            .or_else(|| self.loose_map_by_stem.get(leaf))
            .or_else(|| self.loose_map_by_stem.get(stem))
            .cloned();
        let Some(path) = found else {
            return Ok(None);
        };
        let raw = vfs.read_virtual(&path)?;
        Ok(Some(YakusokuMapTable::parse(&raw)))
    }

    /// Reads and caches the per-script SE bank (`RESOURCE.DAT/script.dat/<STEM>.dat/<STEM>.dat`)
    /// containing `.hca` entries for Gen 3.0 `OP 604`.
    fn read_gen3_script_se(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: &str,
        se_id: u32,
        selist_name: Option<&str>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        let stem_low = script_stem.trim().to_ascii_lowercase();
        if stem_low.is_empty() {
            return Ok(None);
        }
        if !self.gen3_se_bank_cache.contains_key(&stem_low) {
            let mut extracted: Vec<(String, Vec<u8>)> = Vec::new();
            if let Some(bundle_entry) = self.gen3_script_dat_by_stem.get(&stem_low).cloned() {
                if let Ok(raw) = vfs.read_seekmap_entry(&bundle_entry) {
                    if let Ok(outer) = GpdaArchive::parse(&raw) {
                        let inner_se_name = format!("{stem_low}.dat");
                        if let Some((idx, _)) = outer.entries().iter().enumerate().find(|(_, e)| {
                            let low = e.name.to_ascii_lowercase();
                            low == inner_se_name || (low.ends_with(".dat") && !low.ends_with(".gz"))
                        }) {
                            if let Ok(inner_bytes) = outer.entry_bytes(idx) {
                                if let Ok(se_gpda) = GpdaArchive::parse(inner_bytes) {
                                    for (sidx, se) in se_gpda.entries().iter().enumerate() {
                                        if let Ok(sb) = se_gpda.entry_bytes(sidx) {
                                            if !sb.is_empty() {
                                                extracted.push((se.name.clone(), sb.to_vec()));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
            self.gen3_se_bank_cache.insert(stem_low.clone(), extracted);
        }
        let Some(entries) = self.gen3_se_bank_cache.get(&stem_low) else {
            return Ok(None);
        };
        if entries.is_empty() {
            return Ok(None);
        }
        let target_low = selist_name.map(|s| s.trim().to_ascii_lowercase());
        let fallback_stem = format!("se{se_id:03}");
        let found = entries.iter().find(|(name, _)| {
            let low = name.to_ascii_lowercase();
            if let Some(ref t) = target_low {
                let t_stem = t.split('.').next().unwrap_or(t);
                let l_stem = low.split('.').next().unwrap_or(&low);
                if low == *t || l_stem == t_stem {
                    return true;
                }
            }
            let stem = low.split('.').next().unwrap_or(&low);
            stem == fallback_stem
        });
        Ok(found.cloned())
    }

    /// Inspects a Gen 3.0 sound effect following exact resolution order:
    /// per-script `<STEM>.dat` -> `FIRST.DAT/systemse.dat` -> `SE.AWB`.
    pub fn inspect_gen3_se_header(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: Option<&str>,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();
        if let Some(stem) = script_stem {
            if let Some((name, bytes)) =
                self.read_gen3_script_se(vfs, stem, se_id, label.as_deref())?
            {
                let info = inspect_audio(&bytes)?;
                return Ok(Some(ResolvedAudioHeader {
                    bank_path: format!("RESOURCE.DAT/script.dat/{stem}.dat"),
                    track_label: name,
                    info,
                }));
            }
        }
        if let Some((name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let info = inspect_audio(&bytes)?;
            return Ok(Some(ResolvedAudioHeader {
                bank_path: "FIRST.DAT/systemse.dat".to_string(),
                track_label: name,
                info,
            }));
        }
        if let Some(ref bank) = self.se_bank {
            return inspect_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
                &self.verified_audio_headers,
            );
        }
        Ok(None)
    }

    /// Decodes a Gen 3.0 sound effect following exact resolution order:
    /// per-script `<STEM>.dat` -> `FIRST.DAT/systemse.dat` -> `SE.AWB`.
    pub fn decode_gen3_se(
        &mut self,
        vfs: &mut MountedVfs,
        script_stem: Option<&str>,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();
        if let Some(stem) = script_stem {
            if let Some((name, bytes)) =
                self.read_gen3_script_se(vfs, stem, se_id, label.as_deref())?
            {
                let decoded = decode_audio(&bytes)?;
                return Ok(Some(ResolvedAudioTrack {
                    bank_path: format!("RESOURCE.DAT/script.dat/{stem}.dat"),
                    track_label: name,
                    decoded,
                }));
            }
        }
        if let Some((name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let decoded = decode_audio(&bytes)?;
            return Ok(Some(ResolvedAudioTrack {
                bank_path: "FIRST.DAT/systemse.dat".to_string(),
                track_label: name,
                decoded,
            }));
        }
        if let Some(ref bank) = self.se_bank {
            return decode_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
            );
        }
        Ok(None)
    }

    /// Decodes a Gen 3.0 cast commentary track from `PS3_GAME/USRDIR/COMMENT.AWB`.
    pub fn decode_gen3_comment_track(
        &self,
        vfs: &MountedVfs,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(ref bank) = self.gen3_comment_bank else {
            return Ok(None);
        };
        decode_bank_entry_cached(vfs, bank, track_id as usize, None, &self.bank_index_cache)
    }

    /// Decodes an *Anohana* BGM track by cue name via `BGM.acb` + `BGM.AWB`.
    pub fn decode_ano_bgm(
        &mut self,
        vfs: &mut MountedVfs,
        cue_name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        decode_acb_awb_cue(
            vfs,
            "PSP_GAME/USRDIR/BGM.acb",
            "PSP_GAME/USRDIR/BGM.AWB",
            cue_name,
            &self.acb_cue_cache,
            &self.bank_index_cache,
        )
    }

    /// Decodes an *Anohana* voice clip by cue name via `VOICE.acb` + `VOICE.AWB`.
    pub fn decode_ano_voice(
        &mut self,
        vfs: &mut MountedVfs,
        cue_name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        decode_acb_awb_cue(
            vfs,
            "PSP_GAME/USRDIR/VOICE.acb",
            "PSP_GAME/USRDIR/VOICE.AWB",
            cue_name,
            &self.acb_cue_cache,
            &self.bank_index_cache,
        )
    }

    /// Inspects the audio header for an *Anohana* SE track by CPK entry ID (`0..=222`) in `SE.CPK`.
    pub fn inspect_ano_se_header(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/SE.CPK")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find_by_id(se_id).cloned() else {
            return Ok(None);
        };
        let raw = self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/SE.CPK", &entry)?;
        let info = inspect_audio(&raw)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: "PSP_GAME/USRDIR/SE.CPK".to_string(),
            track_label: entry.file_name,
            info,
        }))
    }

    /// Decodes an *Anohana* SE track by CPK entry ID (`0..=222`) from `SE.CPK`.
    pub fn decode_ano_se(
        &mut self,
        vfs: &mut MountedVfs,
        se_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/SE.CPK")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find_by_id(se_id).cloned() else {
            return Ok(None);
        };
        let raw = self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/SE.CPK", &entry)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "PSP_GAME/USRDIR/SE.CPK".to_string(),
            track_label: entry.file_name,
            decoded,
        }))
    }

    /// Decodes a BGM/SE `.adx` or voice `.hca` stream by filename from *Toaru* `STRM.cpk`.
    pub fn decode_toaru_stream_audio(
        &mut self,
        vfs: &mut MountedVfs,
        name: &str,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/STRM.cpk")? else {
            return Ok(None);
        };
        let clean = name.trim();
        let entry = cpk
            .find(clean)
            .or_else(|| cpk.find(&format!("{clean}.adx")))
            .or_else(|| cpk.find(&format!("{clean}.hca")))
            .cloned();
        let Some(entry) = entry else {
            return Ok(None);
        };
        let raw =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/STRM.cpk", &entry)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "PSP_GAME/USRDIR/STRM.cpk".to_string(),
            track_label: entry.file_name,
            decoded,
        }))
    }

    /// Decodes a UI/system sound effect from *Toaru* `DATA.cpk/systemSE.awb` (`AFS2` v1).
    pub fn decode_toaru_system_se(
        &mut self,
        vfs: &mut MountedVfs,
        id: usize,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(cpk) = self.open_cached_cpk(vfs, "PSP_GAME/USRDIR/DATA.cpk")? else {
            return Ok(None);
        };
        let Some(entry) = cpk.find("systemSE.awb").cloned() else {
            return Ok(None);
        };
        let awb_bytes =
            self.read_cpk_entry_decompressed(vfs, &cpk, "PSP_GAME/USRDIR/DATA.cpk", &entry)?;
        let mut awb = AwbReader::open(std::io::Cursor::new(&awb_bytes))?;
        let Some(idx) = resolve_awb_index(&awb, id) else {
            return Ok(None);
        };
        let raw = awb.read_entry(idx)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: "DATA.cpk/systemSE.awb".to_string(),
            track_label: format!("systemSE_{:02}", awb.entries()[idx].cue_id),
            decoded,
        }))
    }

    /// Decodes a UI sound effect (`Cursor` / `Confirm` / `Cancel`) directly from `first.dat/systemse`
    /// or Gen 1.0 loose `sound/se/` ADX files.
    pub fn decode_ui_sfx(
        &self,
        vfs: &mut MountedVfs,
        kind: UiSfxKind,
    ) -> Result<Option<DecodedAudio>> {
        if self.first_dat_systemse_names.is_empty() {
            if vfs.features().is_loose_filesystem && !self.loose_se_by_stem.is_empty() {
                let candidates: &[&str] = match kind {
                    UiSfxKind::Cursor => &["se0001", "se1001", "se001"],
                    UiSfxKind::Confirm => &["se0002", "se1002", "se002"],
                    UiSfxKind::Cancel => &["se0003", "se1003", "se003"],
                };
                for c in candidates {
                    if let Some(track) = self.decode_loose_se(vfs, c)? {
                        return Ok(Some(track.decoded));
                    }
                }
            }
            return Ok(None);
        }
        let candidates: &[&str] = match kind {
            UiSfxKind::Cursor => &["se200.hca", "se500.adx", "se000.adx"],
            UiSfxKind::Confirm => &["se201.hca", "se501.adx", "se001.adx"],
            UiSfxKind::Cancel => &["se202.hca", "se502.adx", "se002.adx"],
        };
        let fallback_idx = match kind {
            UiSfxKind::Cursor => 0,
            UiSfxKind::Confirm => 1,
            UiSfxKind::Cancel => 2,
        };
        let chosen = candidates
            .iter()
            .find_map(|want| {
                self.first_dat_systemse_names
                    .iter()
                    .find(|n| n.eq_ignore_ascii_case(want))
            })
            .or_else(|| self.first_dat_systemse_names.get(fallback_idx))
            .or_else(|| self.first_dat_systemse_names.first())
            .cloned();

        let Some(entry_name) = chosen else {
            return Ok(None);
        };
        let vpath = format!("first.dat/systemse/{entry_name}");
        let raw = vfs.read_virtual(&vpath)?;
        Ok(Some(decode_audio(&raw)?))
    }

    /// Decodes any audio track from a named UMD `.afs` or `.awb` bank (used by Music & Cast Commentary Gallery).
    pub fn decode_bank_track(
        &self,
        vfs: &MountedVfs,
        bank_path: &str,
        is_afs: bool,
        index: usize,
        label: Option<&str>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let bank = AudioBankRef {
            umd_path: bank_path.to_string(),
            is_afs,
        };
        decode_bank_entry_cached(vfs, &bank, index, label, &self.bank_index_cache)
    }

    /// Decodes a standalone CRI `.ahx` / `.adx` / `.hca` entry inside the seekmap (e.g. `albumvoice.dat`, `clock.dat`).
    pub fn decode_seekmap_audio_path(
        &self,
        vfs: &mut MountedVfs,
        seekmap_path: &str,
    ) -> Result<Option<DecodedAudio>> {
        let Some(entry) = vfs
            .seekmap()
            .and_then(|m| m.find_flexible(seekmap_path))
            .cloned()
        else {
            return Ok(None);
        };
        let raw = vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        Ok(Some(decode_audio(&dec)?))
    }

    /// Inspects the CRI audio header for a BGM track (`channel 0` -> `bgm`, `channel 1` -> `bgm2`/`music`).
    pub fn inspect_bgm_header(
        &self,
        vfs: &MountedVfs,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let bank = self.pick_bgm_bank(channel);
        let Some(bank) = bank else {
            return Ok(None);
        };
        inspect_bank_entry_cached(
            vfs,
            bank,
            track_id as usize,
            None,
            &self.bank_index_cache,
            &self.verified_audio_headers,
        )
    }

    /// Decodes a BGM track to interleaved PCM16 with sample-accurate loop points.
    pub fn decode_bgm(
        &self,
        vfs: &MountedVfs,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let bank = self.pick_bgm_bank(channel);
        let Some(bank) = bank else {
            return Ok(None);
        };
        decode_bank_entry_cached(vfs, bank, track_id as usize, None, &self.bank_index_cache)
    }

    /// Inspects the CRI audio header for a sound effect (`OP 604`) via `selist.txt` + `se.afs`/`se.awb`/`first.dat/systemse` (or `SE.CPK` for `CpkAno`).
    pub fn inspect_se_header(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioHeader>> {
        if self.generation == EngineGeneration::CpkAno {
            return self.inspect_ano_se_header(vfs, se_id);
        }
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(hdr) = inspect_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
                &self.verified_audio_headers,
            )? {
                return Ok(Some(hdr));
            }
        }
        if let Some((entry_name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let info = inspect_audio(&bytes)?;
            return Ok(Some(ResolvedAudioHeader {
                bank_path: "first.dat/systemse".to_string(),
                track_label: entry_name,
                info,
            }));
        }
        Ok(None)
    }

    /// Decodes a sound effect (`OP 604`) to PCM16 (or `SE.CPK` for `CpkAno`).
    pub fn decode_se(
        &mut self,
        vfs: &mut MountedVfs,
        se_id: u32,
        se_list: Option<&SeList>,
    ) -> Result<Option<ResolvedAudioTrack>> {
        if self.generation == EngineGeneration::CpkAno {
            return self.decode_ano_se(vfs, se_id);
        }
        let label = se_list
            .and_then(|list| list.entries.get(se_id as usize))
            .cloned();

        if let Some(ref bank) = self.se_bank {
            if let Some(track) = decode_bank_entry_cached(
                vfs,
                bank,
                se_id as usize,
                label.as_deref(),
                &self.bank_index_cache,
            )? {
                return Ok(Some(track));
            }
        }
        if let Some((entry_name, bytes)) = self.read_system_se(vfs, se_id, label.as_deref())? {
            let decoded = decode_audio(&bytes)?;
            return Ok(Some(ResolvedAudioTrack {
                bank_path: "first.dat/systemse".to_string(),
                track_label: entry_name,
                decoded,
            }));
        }
        Ok(None)
    }

    /// Inspects the CRI audio header for a voiced dialogue clip (`voice_id` -> `voice.afs`/`voice.awb`).
    pub fn inspect_voice_header(
        &self,
        vfs: &MountedVfs,
        voice_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        let Some(ref bank) = self.voice_bank else {
            return Ok(None);
        };
        inspect_bank_entry_cached(
            vfs,
            bank,
            voice_id as usize,
            None,
            &self.bank_index_cache,
            &self.verified_audio_headers,
        )
    }

    /// Decodes a voiced dialogue clip (`voice_id` -> `voice.afs`/`voice.awb`) to PCM16.
    pub fn decode_voice(
        &self,
        vfs: &MountedVfs,
        voice_id: u32,
    ) -> Result<Option<ResolvedAudioTrack>> {
        let Some(ref bank) = self.voice_bank else {
            return Ok(None);
        };
        decode_bank_entry_cached(vfs, bank, voice_id as usize, None, &self.bank_index_cache)
    }

    fn pick_bgm_bank(&self, channel: u8) -> Option<&AudioBankRef> {
        if channel == 1 {
            // Verified empirically on Gen 1.1b (*Ookami Kakushi*, ULJM-05413),
            // Gen 2.0b (*Haruhi no Tsuisou*, ULJS-00371), Gen 2.0c (*Haganai Portable*,
            // ULJS-00459), and Gen 2.2 (*Henneko*, ULJM-06305): OP 602 carries track IDs
            // matching `se.afs`/`se.awb` ambient/looping SE.
            if matches!(
                self.generation,
                EngineGeneration::Gen1_1b
                    | EngineGeneration::Gen2_0b
                    | EngineGeneration::Gen2_0c
                    | EngineGeneration::Gen2_2
            ) {
                return self.se_bank.as_ref().or(self.bgm_bank_secondary.as_ref());
            }
            self.bgm_bank_secondary
                .as_ref()
                .or(self.bgm_bank_primary.as_ref())
        } else {
            self.bgm_bank_primary.as_ref()
        }
    }

    #[cfg(test)]
    pub(crate) fn bgm_bank_path(&self, channel: u8) -> Option<&str> {
        self.pick_bgm_bank(channel).map(|b| b.umd_path.as_str())
    }

    fn read_system_se(
        &self,
        vfs: &mut MountedVfs,
        se_id: u32,
        selist_name: Option<&str>,
    ) -> Result<Option<(String, Vec<u8>)>> {
        if self.first_dat_systemse_names.is_empty() {
            return Ok(None);
        }
        let target_low = selist_name.map(str::to_ascii_lowercase);
        let fallback_stem = format!("se{se_id:03}");

        let matched = self
            .first_dat_systemse_names
            .iter()
            .find(|name| {
                let low = name.to_ascii_lowercase();
                if let Some(ref t) = target_low {
                    if low == *t {
                        return true;
                    }
                }
                let stem = low.split('.').next().unwrap_or(&low);
                stem == fallback_stem
            })
            .cloned();

        let Some(entry_name) = matched else {
            return Ok(None);
        };
        let vpath = format!("first.dat/systemse/{entry_name}");
        let raw = vfs.read_virtual(&vpath)?;
        Ok(Some((entry_name, raw)))
    }
}

fn decode_acb_awb_cue(
    vfs: &mut MountedVfs,
    acb_path: &str,
    awb_path: &str,
    cue_name: &str,
    acb_cache: &Mutex<HashMap<String, Arc<AcbCueTable>>>,
    bank_index_cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
) -> Result<Option<ResolvedAudioTrack>> {
    if !vfs.umd().exists(awb_path) {
        return Ok(None);
    }
    let acb_key = acb_path.replace('\\', "/").to_ascii_lowercase();
    let cached_acb = acb_cache.lock().ok().and_then(|g| g.get(&acb_key).cloned());
    let acb = if let Some(acb) = cached_acb {
        acb
    } else {
        if !vfs.umd().exists(acb_path) {
            return Ok(None);
        }
        let acb_bytes = vfs.umd_mut().read_file(acb_path)?;
        let parsed = Arc::new(AcbCueTable::parse(&acb_bytes)?);
        if let Ok(mut guard) = acb_cache.lock() {
            guard.insert(acb_key, Arc::clone(&parsed));
        }
        parsed
    };
    let label = cue_name.trim();
    let Some(awb_id) = acb.awb_id_for_name(label) else {
        return Ok(None);
    };
    let bank = AudioBankRef {
        umd_path: awb_path.to_string(),
        is_afs: false,
    };
    decode_bank_entry_cached(vfs, &bank, awb_id as usize, Some(label), bank_index_cache)
}

fn load_cached_bank_index(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
) -> Result<Arc<CachedBankIndex>> {
    if let Ok(guard) = cache.lock() {
        if let Some(idx) = guard.get(&bank.umd_path) {
            return Ok(Arc::clone(idx));
        }
    }
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    let kind = if bank.is_afs {
        let afs = AfsReader::open(reader)?;
        CachedBankKind::Afs(afs.entries().to_vec())
    } else {
        let awb = AwbReader::open(reader)?;
        let entries = awb.entries().to_vec();
        let mut cue_to_idx = HashMap::with_capacity(entries.len());
        for (i, e) in entries.iter().enumerate() {
            cue_to_idx.entry(e.cue_id).or_insert(i);
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        }
    };
    let index = Arc::new(CachedBankIndex { kind });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(bank.umd_path.clone(), Arc::clone(&index));
    }
    Ok(index)
}

fn read_reader_range<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    len: usize,
) -> std::io::Result<Vec<u8>> {
    reader.seek(SeekFrom::Start(offset))?;
    let mut buf = vec![0u8; len];
    reader.read_exact(&mut buf)?;
    Ok(buf)
}

pub(super) fn resolve_cached_awb_index(
    entries: &[AwbEntry],
    cue_to_idx: &HashMap<u32, usize>,
    id: usize,
) -> Option<usize> {
    if id < entries.len() && entries[id].cue_id as usize == id {
        return Some(id);
    }
    if let Ok(cue) = u32::try_from(id) {
        if let Some(&idx) = cue_to_idx.get(&cue) {
            return Some(idx);
        }
    }
    if id < entries.len() {
        Some(id)
    } else {
        None
    }
}

fn inspect_bank_entry_cached(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
    index_cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
    header_cache: &Mutex<HashMap<(String, u32), ResolvedAudioHeader>>,
) -> Result<Option<ResolvedAudioHeader>> {
    if let Ok(cue_u32) = u32::try_from(id) {
        if let Ok(guard) = header_cache.lock() {
            if let Some(cached) = guard.get(&(bank.umd_path.clone(), cue_u32)) {
                return Ok(Some(cached.clone()));
            }
        }
    }
    let idx = load_cached_bank_index(vfs, bank, index_cache)?;
    let (offset, read_len, label) = match &idx.kind {
        CachedBankKind::Afs(entries) => {
            let Some(e) = entries.get(id) else {
                return Ok(None);
            };
            let label = override_label
                .map(str::to_string)
                .or_else(|| e.name.clone())
                .unwrap_or_else(|| format!("track_{id:05}"));
            (e.offset as u64, (e.size as usize).min(2048), label)
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        } => {
            let Some(entry_idx) = resolve_cached_awb_index(entries, cue_to_idx, id) else {
                return Ok(None);
            };
            let e = &entries[entry_idx];
            let label = override_label
                .map(str::to_string)
                .unwrap_or_else(|| format!("cue_{:05}", e.cue_id));
            (e.offset, (e.size as usize).min(2048), label)
        }
    };
    let mut reader = vfs.open_umd_reader(&bank.umd_path)?;
    let prefix = read_reader_range(&mut reader, offset, read_len)?;
    let info = inspect_audio(&prefix)?;
    let resolved = ResolvedAudioHeader {
        bank_path: bank.umd_path.clone(),
        track_label: label,
        info,
    };
    if let Ok(cue_u32) = u32::try_from(id) {
        if let Ok(mut guard) = header_cache.lock() {
            guard.insert((bank.umd_path.clone(), cue_u32), resolved.clone());
        }
    }
    Ok(Some(resolved))
}

fn decode_bank_entry_cached(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
    index_cache: &Mutex<HashMap<String, Arc<CachedBankIndex>>>,
) -> Result<Option<ResolvedAudioTrack>> {
    let idx = load_cached_bank_index(vfs, bank, index_cache)?;
    let (offset, read_len, label) = match &idx.kind {
        CachedBankKind::Afs(entries) => {
            let Some(e) = entries.get(id) else {
                return Ok(None);
            };
            let label = override_label
                .map(str::to_string)
                .or_else(|| e.name.clone())
                .unwrap_or_else(|| format!("track_{id:05}"));
            (e.offset as u64, e.size as usize, label)
        }
        CachedBankKind::Awb {
            entries,
            cue_to_idx,
        } => {
            let Some(entry_idx) = resolve_cached_awb_index(entries, cue_to_idx, id) else {
                return Ok(None);
            };
            let e = &entries[entry_idx];
            let label = override_label
                .map(str::to_string)
                .unwrap_or_else(|| format!("cue_{:05}", e.cue_id));
            (e.offset, e.size as usize, label)
        }
    };
    let mut reader = vfs.open_umd_reader(&bank.umd_path)?;
    let raw = read_reader_range(&mut reader, offset, read_len)?;
    let decoded = decode_audio(&raw)?;
    Ok(Some(ResolvedAudioTrack {
        bank_path: bank.umd_path.clone(),
        track_label: label,
        decoded,
    }))
}

#[allow(dead_code)]
fn inspect_bank_entry(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
) -> Result<Option<ResolvedAudioHeader>> {
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    if bank.is_afs {
        let mut afs = AfsReader::open(reader)?;
        if id >= afs.len() {
            return Ok(None);
        }
        let label = override_label
            .map(str::to_string)
            .or_else(|| afs.entries()[id].name.clone())
            .unwrap_or_else(|| format!("track_{id:05}"));
        let prefix = afs.read_entry_prefix(id, 2048)?;
        let info = inspect_audio(&prefix)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            info,
        }))
    } else {
        let mut awb = AwbReader::open(reader)?;
        let entry_idx = resolve_awb_index(&awb, id);
        let Some(entry_idx) = entry_idx else {
            return Ok(None);
        };
        let cue_id = awb.entries()[entry_idx].cue_id;
        let label = override_label
            .map(str::to_string)
            .unwrap_or_else(|| format!("cue_{cue_id:05}"));
        let prefix = awb.read_entry_prefix(entry_idx, 2048)?;
        let info = inspect_audio(&prefix)?;
        Ok(Some(ResolvedAudioHeader {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            info,
        }))
    }
}

#[allow(dead_code)]
fn decode_bank_entry(
    vfs: &MountedVfs,
    bank: &AudioBankRef,
    id: usize,
    override_label: Option<&str>,
) -> Result<Option<ResolvedAudioTrack>> {
    let reader = vfs.open_umd_reader(&bank.umd_path)?;
    if bank.is_afs {
        let mut afs = AfsReader::open(reader)?;
        if id >= afs.len() {
            return Ok(None);
        }
        let label = override_label
            .map(str::to_string)
            .or_else(|| afs.entries()[id].name.clone())
            .unwrap_or_else(|| format!("track_{id:05}"));
        let raw = afs.read_entry(id)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            decoded,
        }))
    } else {
        let mut awb = AwbReader::open(reader)?;
        let entry_idx = resolve_awb_index(&awb, id);
        let Some(entry_idx) = entry_idx else {
            return Ok(None);
        };
        let cue_id = awb.entries()[entry_idx].cue_id;
        let label = override_label
            .map(str::to_string)
            .unwrap_or_else(|| format!("cue_{cue_id:05}"));
        let raw = awb.read_entry(entry_idx)?;
        let decoded = decode_audio(&raw)?;
        Ok(Some(ResolvedAudioTrack {
            bank_path: bank.umd_path.clone(),
            track_label: label,
            decoded,
        }))
    }
}

fn resolve_awb_index<R: std::io::Read + std::io::Seek>(
    awb: &AwbReader<R>,
    id: usize,
) -> Option<usize> {
    if id < awb.len() && awb.entries()[id].cue_id as usize == id {
        return Some(id);
    }
    if let Some(found) = awb.entries().iter().position(|e| e.cue_id as usize == id) {
        return Some(found);
    }
    if id < awb.len() {
        Some(id)
    } else {
        None
    }
}
