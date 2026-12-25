use std::collections::{BTreeMap, BTreeSet};

use ogw_audio::{AcbCueTable, AfsReader, AwbReader};
use ogw_script::{
    decode_shift_jis, EnvExtraCgList, EnvExtraMusic, EnvExtraTheater, HaganaiAlbumList,
    HennekoAlbumList, ToaruAlbumTable,
};
use ogw_vfs::{
    format_disc_id, maybe_gunzip, CpkArchive, EngineGeneration, MountedVfs, SeekmapEntry,
};
use ogw_video::{PsmfDemuxer, UsmDemuxer};
use serde::{Deserialize, Serialize};

use crate::assets::SceneAssetResolver;

/// Single CG group in the Gallery (representing 1 album card with 1 or more differential variants
/// inside `image_event`, optional thumbnail, and optional linked Oreimo commentary / Toradora album voice).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CgGalleryGroup {
    pub index: usize,
    pub title: String,
    /// Ordered 0-based `image_event` indices belonging to this CG slot.
    pub event_image_ids: Vec<usize>,
    /// Optional linked Oreimo `comment.awb` track IDs from `AlbumList.txt`.
    #[serde(default)]
    pub commentary_ids: Vec<usize>,
    /// Optional thumbnail seekmap path (`cg_thumbNNN.gim` or `SCGNNN.gim.gz`).
    #[serde(default)]
    pub thumbnail_path: Option<String>,
    /// Optional Toradora `albumvoice.dat` seekmap path (`cgNNN.ahx`).
    #[serde(default)]
    pub album_voice_path: Option<String>,
    /// Gen 1.0 loose-file CG variant USRDIR paths (`data/bg/cgNNN_M.gim`).
    #[serde(default)]
    pub loose_gim_paths: Vec<String>,
}

/// Music or Cast Commentary track entry in the Gallery audio player.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MusicTrackEntry {
    pub index: usize,
    pub bank_path: String,
    pub bank_label: String,
    pub is_afs: bool,
    pub is_commentary: bool,
    /// True for Gen 1.0 standalone loose `.adx` files (`sound/bgm/*.adx`).
    #[serde(default)]
    pub is_loose_file: bool,
    pub track_id: usize,
    pub title: String,
}

/// Movie Theater `.pmf` cutscene entry on the mounted disc.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MovieEntry {
    pub index: usize,
    pub umd_path: String,
    pub filename: String,
    pub width: u16,
    pub height: u16,
    pub duration_secs: f64,
    pub audio_sample_rate: u32,
}

/// Toradora `card.dat` / `card.res.gz` inspectable item.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToradoraCardEntry {
    pub index: usize,
    pub name: String,
    pub seekmap_path: String,
    pub is_rig_character: bool,
}

/// Toradora `albumvoice.dat` voice clip entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToradoraVoiceEntry {
    pub index: usize,
    pub name: String,
    pub seekmap_path: String,
}

/// Toradora `clock.dat` MotionPortrait character or voice chime entry.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToradoraClockVoice {
    pub name: String,
    pub seekmap_path: String,
}

/// Toradora-specific Extras metadata (`card.dat`, `albumvoice.dat`, `clock.dat`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToradoraExtrasIndex {
    pub card_characters: Vec<String>,
    pub card_motions: Vec<String>,
    #[serde(default)]
    pub card_geo2_props: Vec<String>,
    pub card_textures: Vec<ToradoraCardEntry>,
    pub album_voices: Vec<ToradoraVoiceEntry>,
    pub clock_bg_path: Option<String>,
    pub clock_mp_bundles: Vec<String>,
    pub clock_voices: Vec<ToradoraClockVoice>,
}

impl ToradoraExtrasIndex {
    pub fn has_any(&self) -> bool {
        !self.card_characters.is_empty()
            || !self.card_textures.is_empty()
            || !self.album_voices.is_empty()
            || !self.clock_mp_bundles.is_empty()
    }
}

/// Complete Extras / Gallery Hub catalog indexed from a mounted UMD (`AlbumList.txt` /
/// `albumlist.txt.gz`, `image_event`, BGM + `comment.awb` banks, `.pmf` movies, and Toradora extras).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GalleryCatalog {
    pub disc_id: String,
    pub cg_groups: Vec<CgGalleryGroup>,
    pub bgm_tracks: Vec<MusicTrackEntry>,
    pub commentary_tracks: Vec<MusicTrackEntry>,
    pub movies: Vec<MovieEntry>,
    pub toradora: ToradoraExtrasIndex,
}

impl GalleryCatalog {
    /// Indexes all Gallery & Extras entries from `vfs` and `resolver` without decoding heavy media upfront.
    pub fn build(vfs: &mut MountedVfs, resolver: &SceneAssetResolver) -> Self {
        let disc_id = format_disc_id(vfs.disc_id().unwrap_or("UNKNOWN"));
        let cg_groups = build_cg_gallery_groups(vfs, resolver);

        // Map commentary track ID -> Oreimo CG title from AlbumList.txt when available
        let mut comment_titles: BTreeMap<usize, String> = BTreeMap::new();
        for g in &cg_groups {
            for (ci, &cid) in g.commentary_ids.iter().enumerate() {
                comment_titles
                    .entry(cid)
                    .or_insert_with(|| format!("{} (Cast #{})", g.title, ci + 1));
            }
        }

        let (bgm_tracks, commentary_tracks) =
            build_music_and_commentary_tracks(vfs, &comment_titles);
        let movies = build_movie_entries(vfs);
        let toradora = build_toradora_extras(vfs, resolver);

        Self {
            disc_id,
            cg_groups,
            bgm_tracks,
            commentary_tracks,
            movies,
            toradora,
        }
    }

    /// Returns `true` if at least one variant of `group` has been seen in `unlocked_cgs`,
    /// or if `unlock_all` is enabled.
    pub fn is_cg_unlocked(
        &self,
        group: &CgGalleryGroup,
        unlocked_cgs: &BTreeSet<String>,
        unlock_all: bool,
    ) -> bool {
        if unlock_all {
            return true;
        }
        if !group.loose_gim_paths.is_empty() {
            return group.loose_gim_paths.iter().any(|p| {
                let stem = p.rsplit('/').next().unwrap_or(p).to_ascii_lowercase();
                let stem_no_ext = stem.strip_suffix(".gim").unwrap_or(&stem);
                unlocked_cgs.contains(&format!("{}:{stem_no_ext}", self.disc_id))
                    || unlocked_cgs.contains(&format!("{}:{stem}", self.disc_id))
            });
        }
        group.event_image_ids.iter().any(|id| {
            let key = format!("{}:{id}", self.disc_id);
            unlocked_cgs.contains(&key)
        })
    }

    /// Returns `true` if `track` has been heard in `unlocked_bgms` (or is cast commentary / `unlock_all`).
    pub fn is_bgm_unlocked(
        &self,
        track: &MusicTrackEntry,
        unlocked_bgms: &BTreeSet<String>,
        unlock_all: bool,
    ) -> bool {
        if unlock_all {
            return true;
        }
        if track.is_loose_file {
            let stem = track.bank_label.to_ascii_lowercase();
            let stem_no_ext = stem.strip_suffix(".adx").unwrap_or(&stem);
            return unlocked_bgms.contains(&format!("{}:{stem_no_ext}", self.disc_id))
                || unlocked_bgms.contains(&format!("{}:{stem}", self.disc_id));
        }
        let key = format!("{}:{}", self.disc_id, track.track_id);
        unlocked_bgms.contains(&key)
    }

    pub fn unlocked_cg_count(&self, unlocked_cgs: &BTreeSet<String>, unlock_all: bool) -> usize {
        self.cg_groups
            .iter()
            .filter(|g| self.is_cg_unlocked(g, unlocked_cgs, unlock_all))
            .count()
    }
}

/// Parses Gen 2.0c (*Haganai Portable*) `omake.dat/omake_cg.dat/data.dat/AlbumList.txt`
/// (Shift-JIS `#line`-prefixed CSV with negated CG/commentary IDs) into [`CgGalleryGroup`]s.
pub fn parse_haganai_album_list(raw: &[u8]) -> Vec<CgGalleryGroup> {
    let Ok(album) = HaganaiAlbumList::parse(raw) else {
        return Vec::new();
    };
    album
        .entries
        .into_iter()
        .map(|e| CgGalleryGroup {
            index: e.index,
            title: e.title,
            event_image_ids: e.event_image_ids,
            commentary_ids: e.commentary_ids,
            thumbnail_path: None,
            album_voice_path: None,
            loose_gim_paths: Vec::new(),
        })
        .collect()
}

/// Parses Oreimo `omake/omake_cg/AlbumList.txt` (Shift-JIS C-preprocessed CSV) into [`CgGalleryGroup`]s.
///
/// Handles both Gen 2.0 (*Oreimo Portable*, 11..14 cols: cols `1..6` = `image_event` IDs, cols `6..` =
/// `comment.awb` IDs) and Gen 2.1 (*Oreimo Tsuzuku*, 10 cols: cols `1..8` = `image_event` IDs,
/// cols `8..10` = `comment.awb` IDs).
pub fn parse_oreimo_album_list(raw: &[u8]) -> Vec<CgGalleryGroup> {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut out = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with("//") {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').collect();
        if cols.len() < 2 {
            continue;
        }
        let title = cols[0].trim().trim_matches('"').trim().to_string();
        if title.is_empty() {
            continue;
        }

        // Gen 2.1 uses 10 columns (1 title + 7 CG slots + 2 commentary slots);
        // Gen 2.0 uses 11..14 columns (1 title + 5 CG slots + up to 6 commentary slots).
        let cg_end = if cols.len() == 10 { 8 } else { 6 }.min(cols.len());

        let mut event_image_ids = Vec::new();
        for c in &cols[1..cg_end] {
            if let Some(id) = parse_paren_usize(c) {
                event_image_ids.push(id);
            }
        }
        let mut commentary_ids = Vec::new();
        if cg_end < cols.len() {
            for c in &cols[cg_end..] {
                if let Some(id) = parse_paren_usize(c) {
                    commentary_ids.push(id);
                }
            }
        }
        if event_image_ids.is_empty() {
            continue;
        }
        let idx = out.len();
        out.push(CgGalleryGroup {
            index: idx,
            title,
            event_image_ids,
            commentary_ids,
            thumbnail_path: None,
            album_voice_path: None,
            loose_gim_paths: Vec::new(),
        });
    }
    out
}

/// Parses Toradora `first.dat/text/albumlist.txt.gz` (plain comma-separated 0-based `image_event`
/// indices per row, e.g. `1`, `2,3`, `4,5`) into [`CgGalleryGroup`]s.
pub fn parse_toradora_album_list(raw: &[u8]) -> Vec<CgGalleryGroup> {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut out = Vec::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let ids: Vec<usize> = trimmed
            .split(',')
            .filter_map(|part| part.trim().parse::<usize>().ok())
            .collect();
        if ids.is_empty() {
            continue;
        }
        let idx = out.len();
        out.push(CgGalleryGroup {
            index: idx,
            title: format!("Event CG #{:02}", idx + 1),
            event_image_ids: ids,
            commentary_ids: Vec::new(),
            thumbnail_path: None,
            album_voice_path: None,
            loose_gim_paths: Vec::new(),
        });
    }
    out
}

fn parse_paren_usize(s: &str) -> Option<usize> {
    let cleaned = s.trim().trim_matches(|c| c == '(' || c == ')').trim();
    if cleaned.is_empty() {
        return None;
    }
    cleaned.parse::<usize>().ok()
}

fn build_cg_gallery_groups(
    vfs: &mut MountedVfs,
    resolver: &SceneAssetResolver,
) -> Vec<CgGalleryGroup> {
    // 0. `CpkAno` (*Anohana*): CGs from `GRAPH.CPK` `EVE*.PSP` entries (131 CGs).
    if vfs.features().generation == EngineGeneration::CpkAno {
        if vfs.umd().exists("PSP_GAME/USRDIR/GRAPH.CPK") {
            if let Ok(cpk_bytes) = vfs.umd_mut().read_file("PSP_GAME/USRDIR/GRAPH.CPK") {
                if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                    let mut eves: Vec<String> = cpk
                        .entries()
                        .iter()
                        .filter_map(|e| {
                            let up = e.file_name.to_ascii_uppercase();
                            (up.starts_with("EVE") && up.ends_with(".PSP"))
                                .then(|| e.file_name.clone())
                        })
                        .collect();
                    eves.sort_by_key(|s| s.to_ascii_uppercase());
                    return eves
                        .into_iter()
                        .enumerate()
                        .map(|(index, name)| CgGalleryGroup {
                            index,
                            title: name.strip_suffix(".PSP").unwrap_or(&name).to_string(),
                            event_image_ids: vec![index],
                            commentary_ids: Vec::new(),
                            thumbnail_path: None,
                            album_voice_path: None,
                            loose_gim_paths: vec![name],
                        })
                        .collect();
                }
            }
        }
        return Vec::new();
    }

    // 0b. `CpkSsb` (*Toaru Ensemble*): CGs from `DATA.cpk/albumData.bin` (97 CGs + 2 movies).
    if vfs.features().generation == EngineGeneration::CpkSsb {
        if vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
            if let Ok(cpk_bytes) = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk") {
                if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                    if let Some(ae) = cpk.find("albumData.bin") {
                        if let Ok(raw) = cpk.read_entry_decompressed(&cpk_bytes, ae) {
                            if let Ok(table) = ToaruAlbumTable::parse(&raw) {
                                return table
                                    .entries
                                    .into_iter()
                                    .filter(|e| e.filename.to_ascii_lowercase().ends_with(".gim"))
                                    .enumerate()
                                    .map(|(index, e)| CgGalleryGroup {
                                        index,
                                        title: e.title,
                                        event_image_ids: vec![e.id as usize],
                                        commentary_ids: Vec::new(),
                                        thumbnail_path: None,
                                        album_voice_path: None,
                                        loose_gim_paths: vec![e.filename],
                                    })
                                    .collect();
                            }
                        }
                    }
                }
            }
        }
        return Vec::new();
    }

    // 0d. Gen 3.0 PS3 (*Oreimo Happy End*): `PS3_GAME/USRDIR/ENV/ENV_EXTRA_CGLIST.DAT`
    //     indexing `RESOURCE.DAT/script_event.dat` (with fallback to `script_event.dat` directly).
    if vfs.features().generation == EngineGeneration::Gen3_0 {
        let mut event_names: Vec<String> = Vec::new();
        if let Some(map) = vfs.seekmap() {
            for e in map.leaf_entries() {
                let pl = e.path.to_ascii_lowercase();
                if pl.contains("script_event.dat/") && !pl.contains("old_image_event") {
                    event_names.push(e.name.to_ascii_lowercase());
                }
            }
        }
        let cg_env_path = [
            "PS3_GAME/USRDIR/ENV/ENV_EXTRA_CGLIST.DAT",
            "PS3_GAME/USRDIR/env/env_extra_cglist.dat",
        ]
        .iter()
        .copied()
        .find(|p| vfs.umd().exists(p));
        if let Some(path) = cg_env_path {
            if let Ok(raw) = vfs.umd_mut().read_file(path) {
                if let Ok(list) = EnvExtraCgList::parse(&raw) {
                    if !list.groups.is_empty() {
                        return list
                            .groups
                            .into_iter()
                            .enumerate()
                            .map(|(index, grp)| {
                                let event_image_ids: Vec<usize> = grp
                                    .cg_names
                                    .iter()
                                    .filter_map(|want| {
                                        let wl = want.trim().to_ascii_lowercase();
                                        let ws = wl.rsplit('/').next().unwrap_or(&wl);
                                        event_names.iter().position(|n| {
                                            n == ws
                                                || n.trim_end_matches(".gz")
                                                    == ws.trim_end_matches(".gz")
                                        })
                                    })
                                    .collect();
                                CgGalleryGroup {
                                    index,
                                    title: grp.title,
                                    event_image_ids,
                                    commentary_ids: Vec::new(),
                                    thumbnail_path: None,
                                    album_voice_path: None,
                                    loose_gim_paths: grp.cg_names,
                                }
                            })
                            .collect();
                    }
                }
            }
        }
        // Fallback: enumerate `script_event.dat` directly if `ENV_EXTRA_CGLIST.DAT` is absent.
        let count = resolver.container_len("script_event");
        return (0..count)
            .map(|i| CgGalleryGroup {
                index: i,
                title: resolver
                    .gen3_container_entry_name("script_event", i)
                    .unwrap_or("CG")
                    .trim_end_matches(".phyre")
                    .trim_end_matches(".dds")
                    .to_string(),
                event_image_ids: vec![i],
                commentary_ids: Vec::new(),
                thumbnail_path: None,
                album_voice_path: None,
                loose_gim_paths: Vec::new(),
            })
            .collect();
    }

    // 0c. Gen 2.2 (*Henneko*): `first.dat/cginfo.dat/AlbumList.txt` (80 CGs).
    if vfs.features().generation == EngineGeneration::Gen2_2 {
        let raw_opt = vfs
            .first_dat()
            .ok()
            .and_then(|first| first.open_nested("cginfo").ok())
            .and_then(|cg| {
                cg.read_raw("AlbumList.txt")
                    .or_else(|_| cg.read_raw("albumlist.txt"))
                    .ok()
                    .map(|b| b.to_vec())
            });
        if let Some(raw) = raw_opt {
            if let Ok(album) = HennekoAlbumList::parse(&raw) {
                if !album.entries.is_empty() {
                    return album
                        .entries
                        .into_iter()
                        .map(|e| CgGalleryGroup {
                            index: e.index,
                            title: e.title,
                            event_image_ids: e.event_image_ids,
                            commentary_ids: e.commentary_ids,
                            thumbnail_path: None,
                            album_voice_path: None,
                            loose_gim_paths: Vec::new(),
                        })
                        .collect();
                }
            }
        }
    }

    // 0d. Gen 1.0 loose filesystem CGs (`data/bg/cgNNN_M.gim` grouped by `cgNNN` prefix)
    if vfs.features().is_loose_filesystem {
        let mut grouped: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for f in vfs.list_usrdir_files("data/bg/") {
            let rel = f
                .path
                .strip_prefix("PSP_GAME/USRDIR/")
                .unwrap_or(&f.path)
                .to_string();
            let low = rel.to_ascii_lowercase();
            let base = low.rsplit('/').next().unwrap_or(&low);
            if base.starts_with("cg") && base.ends_with(".gim") {
                let stem = base.strip_suffix(".gim").unwrap_or(base);
                let prefix = stem.split('_').next().unwrap_or(stem).to_string();
                grouped.entry(prefix).or_default().push(rel);
            }
        }
        let mut out = Vec::with_capacity(grouped.len());
        for (prefix, mut paths) in grouped {
            paths.sort_by_key(|p| p.to_ascii_lowercase());
            let idx = out.len();
            let ids: Vec<usize> = (0..paths.len()).collect();
            out.push(CgGalleryGroup {
                index: idx,
                title: format!(
                    "Event CG {} ({} var)",
                    prefix.to_ascii_uppercase(),
                    paths.len()
                ),
                event_image_ids: ids,
                commentary_ids: Vec::new(),
                thumbnail_path: None,
                album_voice_path: None,
                loose_gim_paths: paths,
            });
        }
        if !out.is_empty() {
            return out;
        }
    }

    let event_count = resolver.container_len("image_event");

    // 1. Check Oreimo `omake/omake_cg/data/AlbumList.txt` in seekmap
    let oreimo_album_entry: Option<SeekmapEntry> = vfs.seekmap().and_then(|map| {
        map.leaf_entries()
            .find(|e| e.name.eq_ignore_ascii_case("AlbumList.txt"))
            .cloned()
    });
    if let Some(entry) = oreimo_album_entry {
        if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
            let mut groups = if vfs.features().generation == EngineGeneration::Gen2_0c {
                parse_haganai_album_list(&raw)
            } else {
                parse_oreimo_album_list(&raw)
            };
            // Attach `cg_thumbNNN.gim` thumbnails when present in `omake/omake_cg/thumb/`
            if let Some(map) = vfs.seekmap() {
                let mut thumbs: Vec<String> = map
                    .leaf_entries()
                    .filter(|e| {
                        let low = e.name.to_ascii_lowercase();
                        low.starts_with("cg_thumb")
                            && (low.ends_with(".gim") || low.ends_with(".gim.gz"))
                    })
                    .map(|e| e.path.clone())
                    .collect();
                thumbs.sort_by_key(|p| p.to_ascii_lowercase());
                for (i, g) in groups.iter_mut().enumerate() {
                    if let Some(tp) = thumbs.get(i) {
                        g.thumbnail_path = Some(tp.clone());
                    }
                }
            }
            if !groups.is_empty() {
                return groups;
            }
        }
    }

    // 2. Check Toradora `first.dat/text/albumlist.txt.gz`
    let toradora_raw = vfs
        .first_dat()
        .ok()
        .and_then(|first| first.open_nested("text").ok())
        .and_then(|txt| {
            txt.read_raw("albumlist.txt.gz")
                .or_else(|_| txt.read_raw("albumlist.txt"))
                .ok()
                .map(|b| b.to_vec())
        });
    if let Some(raw) = toradora_raw {
        let mut groups = parse_toradora_album_list(&raw);
        if let Some(map) = vfs.seekmap() {
            let mut scg_by_num: BTreeMap<usize, String> = BTreeMap::new();
            let mut av_by_num: BTreeMap<usize, String> = BTreeMap::new();
            for e in map.leaf_entries() {
                let low = e.name.to_ascii_lowercase();
                if let Some(rest) = low.strip_prefix("scg") {
                    if let Some(num) = rest.split('.').next().and_then(|s| s.parse::<usize>().ok())
                    {
                        scg_by_num.insert(num, e.path.clone());
                    }
                } else if e.path.to_ascii_lowercase().contains("albumvoice") {
                    if let Some(rest) = low.strip_prefix("cg") {
                        if let Some(num) =
                            rest.split('.').next().and_then(|s| s.parse::<usize>().ok())
                        {
                            av_by_num.insert(num, e.path.clone());
                        }
                    }
                }
            }
            for g in &mut groups {
                let one_based = g.index + 1;
                if let Some(tp) = scg_by_num.get(&one_based) {
                    g.thumbnail_path = Some(tp.clone());
                }
                if let Some(vp) = av_by_num.get(&one_based) {
                    g.album_voice_path = Some(vp.clone());
                }
            }
        }
        if !groups.is_empty() {
            return groups;
        }
    }

    // 3. Fallback: expose every `image_event` entry directly
    (0..event_count)
        .map(|id| CgGalleryGroup {
            index: id,
            title: format!("CG #{:03}", id + 1),
            event_image_ids: vec![id],
            commentary_ids: Vec::new(),
            thumbnail_path: None,
            album_voice_path: None,
            loose_gim_paths: Vec::new(),
        })
        .collect()
}

fn build_music_and_commentary_tracks(
    vfs: &mut MountedVfs,
    comment_titles: &BTreeMap<usize, String>,
) -> (Vec<MusicTrackEntry>, Vec<MusicTrackEntry>) {
    let mut bgm = Vec::new();
    let mut commentary = Vec::new();

    // Gen 3.0 PS3 (*Oreimo Happy End*): `ENV_EXTRA_MUSIC.DAT` -> `MUSIC.AWB` (+ `COMMENT.AWB`).
    if vfs.features().generation == EngineGeneration::Gen3_0 {
        let music_env_path = [
            "PS3_GAME/USRDIR/ENV/ENV_EXTRA_MUSIC.DAT",
            "PS3_GAME/USRDIR/env/env_extra_music.dat",
        ]
        .iter()
        .copied()
        .find(|p| vfs.umd().exists(p));
        let music_titles: Vec<(String, i32)> = music_env_path
            .and_then(|p| vfs.umd_mut().read_file(p).ok())
            .and_then(|raw| EnvExtraMusic::parse(&raw).ok())
            .map(|m| {
                m.entries
                    .into_iter()
                    .map(|e| (e.title, e.track_id))
                    .collect()
            })
            .unwrap_or_default();

        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            let base = low.rsplit('/').next().unwrap_or(&low);
            if !matches!(base, "music.awb" | "comment.awb") {
                continue;
            }
            let Ok(reader) = vfs.open_umd_reader(&f.path) else {
                continue;
            };
            let Ok(awb) = AwbReader::open(reader) else {
                continue;
            };
            let is_comment = base == "comment.awb";
            for (i, entry) in awb.entries().iter().enumerate() {
                let cue_id = entry.cue_id as usize;
                if is_comment {
                    let title = music_titles
                        .get(i)
                        .map(|(t, _)| format!("Comment: {t}"))
                        .unwrap_or_else(|| {
                            format!("Cast Comment #{:02} (cue {:03})", i + 1, cue_id)
                        });
                    commentary.push(MusicTrackEntry {
                        index: commentary.len(),
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: false,
                        is_commentary: true,
                        is_loose_file: false,
                        track_id: i,
                        title,
                    });
                } else {
                    let title = music_titles
                        .get(i)
                        .map(|(t, _)| t.clone())
                        .unwrap_or_else(|| format!("BGM #{:02} (cue {:03})", i + 1, cue_id));
                    bgm.push(MusicTrackEntry {
                        index: bgm.len(),
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: false,
                        is_commentary: false,
                        is_loose_file: false,
                        track_id: i,
                        title,
                    });
                }
            }
        }
        return (bgm, commentary);
    }

    if vfs.features().generation == EngineGeneration::CpkAno {
        if vfs.umd().exists("PSP_GAME/USRDIR/BGM.acb") {
            if let Ok(acb_bytes) = vfs.umd_mut().read_file("PSP_GAME/USRDIR/BGM.acb") {
                if let Ok(acb) = AcbCueTable::parse(&acb_bytes) {
                    for (idx, cue) in acb.cues().iter().enumerate() {
                        bgm.push(MusicTrackEntry {
                            index: idx,
                            bank_path: "PSP_GAME/USRDIR/BGM.AWB".to_string(),
                            bank_label: cue.name.clone(),
                            is_afs: false,
                            is_commentary: false,
                            is_loose_file: true,
                            track_id: cue.awb_id as usize,
                            title: cue.name.clone(),
                        });
                    }
                }
            }
        }
        return (bgm, commentary);
    }

    if vfs.features().generation == EngineGeneration::CpkSsb {
        if vfs.umd().exists("PSP_GAME/USRDIR/STRM.cpk") {
            if let Ok(cpk_bytes) = vfs.umd_mut().read_file("PSP_GAME/USRDIR/STRM.cpk") {
                if let Ok(cpk) = CpkArchive::parse(&cpk_bytes) {
                    let mut bgms: Vec<String> = cpk
                        .entries()
                        .iter()
                        .filter_map(|e| {
                            let up = e.file_name.to_ascii_uppercase();
                            (up.starts_with("BGM") && up.ends_with(".ADX"))
                                .then(|| e.file_name.clone())
                        })
                        .collect();
                    bgms.sort_by_key(|s| s.to_ascii_uppercase());
                    for (idx, name) in bgms.into_iter().enumerate() {
                        bgm.push(MusicTrackEntry {
                            index: idx,
                            bank_path: "PSP_GAME/USRDIR/STRM.cpk".to_string(),
                            bank_label: name.clone(),
                            is_afs: false,
                            is_commentary: false,
                            is_loose_file: true,
                            track_id: idx,
                            title: name.strip_suffix(".adx").unwrap_or(&name).to_string(),
                        });
                    }
                }
            }
        }
        return (bgm, commentary);
    }

    if vfs.features().is_loose_filesystem {
        let mut loose_bgms: Vec<String> = vfs
            .list_usrdir_files("sound/bgm/")
            .into_iter()
            .filter(|f| f.path.to_ascii_lowercase().ends_with(".adx"))
            .map(|f| {
                f.path
                    .strip_prefix("PSP_GAME/USRDIR/")
                    .unwrap_or(&f.path)
                    .to_string()
            })
            .collect();
        loose_bgms.sort_by_key(|p| p.to_ascii_lowercase());
        for (i, rel) in loose_bgms.into_iter().enumerate() {
            let base = rel.rsplit('/').next().unwrap_or(&rel).to_string();
            let stem = base
                .strip_suffix(".adx")
                .or_else(|| base.strip_suffix(".ADX"))
                .unwrap_or(&base);
            bgm.push(MusicTrackEntry {
                index: i,
                bank_path: rel,
                bank_label: base.clone(),
                is_afs: false,
                is_commentary: false,
                is_loose_file: true,
                track_id: i,
                title: format!("BGM #{:02} — {}", i + 1, stem),
            });
        }
        return (bgm, commentary);
    }

    let has_bgm_awb = vfs.umd().list_files().iter().any(|f| {
        f.path
            .rsplit('/')
            .next()
            .unwrap_or(&f.path)
            .eq_ignore_ascii_case("bgm.awb")
    });
    for f in vfs.umd().list_files() {
        let base = f.path.rsplit('/').next().unwrap_or(&f.path);
        let low = base.to_ascii_lowercase();
        let is_comment = low == "comment.awb" || low == "comment.afs";
        let is_bgm_bank = match low.as_str() {
            "bgm.afs" | "bgm2.afs" | "bgm.awb" => true,
            // On Gen 2.0c (*Haganai Portable*), `music.awb` mirrors `bgm.awb` (21 tracks);
            // avoid duplicating all 21 BGM entries when `bgm.awb` is present.
            "music.awb" => !(vfs.features().generation == EngineGeneration::Gen2_0c && has_bgm_awb),
            _ => false,
        };
        if !is_bgm_bank && !is_comment {
            continue;
        }
        let is_afs = low.ends_with(".afs");
        let Ok(reader) = vfs.open_umd_reader(&f.path) else {
            continue;
        };
        if is_afs {
            let Ok(afs) = AfsReader::open(reader) else {
                continue;
            };
            for (i, entry) in afs.entries().iter().enumerate() {
                let title = entry
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("{base} #{:02}", i + 1));
                if is_comment {
                    let idx = commentary.len();
                    commentary.push(MusicTrackEntry {
                        index: idx,
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: true,
                        is_commentary: true,
                        is_loose_file: false,
                        track_id: i,
                        title,
                    });
                } else {
                    let idx = bgm.len();
                    bgm.push(MusicTrackEntry {
                        index: idx,
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: true,
                        is_commentary: false,
                        is_loose_file: false,
                        track_id: i,
                        title,
                    });
                }
            }
        } else {
            let Ok(awb) = AwbReader::open(reader) else {
                continue;
            };
            for (i, entry) in awb.entries().iter().enumerate() {
                let cue_id = entry.cue_id as usize;
                if is_comment {
                    let title = comment_titles
                        .get(&cue_id)
                        .or_else(|| comment_titles.get(&i))
                        .cloned()
                        .unwrap_or_else(|| format!("Cast Commentary #{:03}", cue_id + 1));
                    let idx = commentary.len();
                    commentary.push(MusicTrackEntry {
                        index: idx,
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: false,
                        is_commentary: true,
                        is_loose_file: false,
                        track_id: i,
                        title,
                    });
                } else {
                    let prefix = if low == "music.awb" {
                        "Vocal / Theme"
                    } else {
                        "BGM"
                    };
                    let idx = bgm.len();
                    bgm.push(MusicTrackEntry {
                        index: idx,
                        bank_path: f.path.clone(),
                        bank_label: base.to_string(),
                        is_afs: false,
                        is_commentary: false,
                        is_loose_file: false,
                        track_id: i,
                        title: format!("{prefix} #{:02} (cue {:03})", i + 1, cue_id),
                    });
                }
            }
        }
    }

    (bgm, commentary)
}

fn build_movie_entries(vfs: &MountedVfs) -> Vec<MovieEntry> {
    let mut out = Vec::new();
    // Gen 3.0 PS3 (*Oreimo Happy End*): `ENV_EXTRA_THEATER.DAT` + `PS3_GAME/USRDIR/MOVIE/*.USM`.
    if vfs.features().generation == EngineGeneration::Gen3_0 {
        let mut titles_by_file: BTreeMap<String, String> = BTreeMap::new();
        let theater_path = [
            "PS3_GAME/USRDIR/ENV/ENV_EXTRA_THEATER.DAT",
            "PS3_GAME/USRDIR/env/env_extra_theater.dat",
        ]
        .iter()
        .copied()
        .find(|p| vfs.umd().exists(p));
        if let Some(p) = theater_path {
            if let Ok(mut r) = vfs.open_umd_reader(p) {
                let mut raw = Vec::new();
                if std::io::Read::read_to_end(&mut r, &mut raw).is_ok() {
                    if let Ok(th) = EnvExtraTheater::parse(&raw) {
                        for e in th.entries {
                            titles_by_file.insert(e.filename.to_ascii_lowercase(), e.title);
                        }
                    }
                }
            }
        }
        for f in vfs.umd().list_files() {
            if !f.path.to_ascii_lowercase().ends_with(".usm") {
                continue;
            }
            let raw_name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
            let filename = titles_by_file
                .get(&raw_name.to_ascii_lowercase())
                .filter(|t| !t.trim().is_empty())
                .cloned()
                .unwrap_or(raw_name);
            let (width, height, duration_secs, audio_sample_rate) = vfs
                .open_umd_reader(&f.path)
                .ok()
                .and_then(|r| UsmDemuxer::open(r).ok())
                .map(|d| {
                    let info = d.info();
                    (
                        info.width.min(u16::MAX as u32) as u16,
                        info.height.min(u16::MAX as u32) as u16,
                        info.duration_secs,
                        info.audio_sample_rate,
                    )
                })
                .unwrap_or((1280, 720, 0.0, 48_000));
            let idx = out.len();
            out.push(MovieEntry {
                index: idx,
                umd_path: f.path.clone(),
                filename,
                width,
                height,
                duration_secs,
                audio_sample_rate,
            });
        }
        return out;
    }

    for f in vfs.umd().list_files() {
        if !f.path.to_ascii_lowercase().ends_with(".pmf") {
            continue;
        }
        let filename = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        let (width, height, duration_secs, audio_sample_rate) = vfs
            .open_umd_reader(&f.path)
            .ok()
            .and_then(|r| PsmfDemuxer::open(r).ok())
            .map(|d| {
                let h = d.header();
                (
                    h.video_width,
                    h.video_height,
                    h.duration_seconds(),
                    h.audio_sample_rate,
                )
            })
            .unwrap_or((480, 272, 0.0, 44_100));
        let idx = out.len();
        out.push(MovieEntry {
            index: idx,
            umd_path: f.path.clone(),
            filename,
            width,
            height,
            duration_secs,
            audio_sample_rate,
        });
    }
    out
}

fn build_toradora_extras(vfs: &MountedVfs, resolver: &SceneAssetResolver) -> ToradoraExtrasIndex {
    let mut extra = ToradoraExtrasIndex::default();

    if let Some(card_manifest) = resolver.card_manifest() {
        extra.card_characters = card_manifest
            .characters
            .iter()
            .map(|c| c.id.clone())
            .collect();
        extra.card_motions = card_manifest.motions.clone();
        extra.card_geo2_props = card_manifest
            .geo2_entries
            .iter()
            .map(|(_, stem)| stem.clone())
            .collect();
    }

    // Supplement card `.fmot` animations & `.fgeo2` stage props from `act.res` / `aim.res` / `amm.res`
    // and seekmap indices when `card.res.gz` delegates shared motions or stage geometry.
    if extra.card_motions.is_empty() {
        for m in [
            resolver.act_manifest(),
            resolver.amm_manifest(),
            resolver.aim_manifest(),
        ]
        .into_iter()
        .flatten()
        {
            for mot in &m.motions {
                if !extra.card_motions.contains(mot) {
                    extra.card_motions.push(mot.clone());
                }
            }
        }
        if extra.card_motions.is_empty() {
            extra.card_motions = resolver.fmot_stems().into_iter().take(24).collect();
        }
    }
    if extra.card_geo2_props.is_empty() {
        for m in [
            resolver.act_manifest(),
            resolver.aim_manifest(),
            resolver.amm_manifest(),
        ]
        .into_iter()
        .flatten()
        {
            for (_, stem) in &m.geo2_entries {
                if !extra.card_geo2_props.contains(stem) {
                    extra.card_geo2_props.push(stem.clone());
                }
            }
        }
        if extra.card_geo2_props.is_empty() {
            extra.card_geo2_props = resolver.fgeo2_stems().into_iter().take(24).collect();
        }
    }

    // Prioritize `clock.dat`'s MP bundles first, followed by other MP bundles for Clock Mode character switching
    let mut clock_first = Vec::new();
    let mut other_mp = Vec::new();
    for b in resolver.mp_bundles() {
        if b.bundle_prefix.to_ascii_lowercase().contains("clock") {
            if !clock_first.contains(&b.bundle_name) {
                clock_first.push(b.bundle_name.clone());
            }
        } else if !other_mp.contains(&b.bundle_name) {
            other_mp.push(b.bundle_name.clone());
        }
    }
    clock_first.extend(other_mp);
    extra.clock_mp_bundles = clock_first;

    if let Some(map) = vfs.seekmap() {
        for e in map.leaf_entries() {
            let path_low = e.path.to_ascii_lowercase();
            let name_low = e.name.to_ascii_lowercase();
            if path_low.contains("/card.dat/") || path_low.starts_with("resource.dat/card.dat/") {
                if name_low.ends_with(".gim") || name_low.ends_with(".gim.gz") {
                    let idx = extra.card_textures.len();
                    extra.card_textures.push(ToradoraCardEntry {
                        index: idx,
                        name: e.name.clone(),
                        seekmap_path: e.path.clone(),
                        is_rig_character: false,
                    });
                }
            } else if path_low.contains("albumvoice.dat/")
                && (name_low.ends_with(".ahx") || name_low.ends_with(".adx"))
            {
                let idx = extra.album_voices.len();
                extra.album_voices.push(ToradoraVoiceEntry {
                    index: idx,
                    name: e.name.clone(),
                    seekmap_path: e.path.clone(),
                });
            } else if path_low.contains("clock.dat/") {
                if name_low == "cl_bg.gim.gz" || name_low == "cl_bg.gim" {
                    extra.clock_bg_path = Some(e.path.clone());
                } else if name_low.ends_with(".ahx") || name_low.ends_with(".adx") {
                    extra.clock_voices.push(ToradoraClockVoice {
                        name: e.name.clone(),
                        seekmap_path: e.path.clone(),
                    });
                }
            }
        }
    }

    extra
}

#[cfg(test)]
mod tests {
    use super::*;
    use encoding_rs::SHIFT_JIS;

    #[test]
    fn parses_oreimo_gen20_and_gen21_album_lists() {
        // Gen 2.1 (10 columns: title + 7 CG cols + 2 commentary cols)
        let g21_src = "#line 1 \"temp2.txt\"\r\n\
            \"みんなでゴッドイーター\",(0),,,,,,,(0),(1)\r\n\
            \"勝負の行方\",(1),(2),,,,,,(2),(3)\r\n\
            \"スロット堕天録闇猫\",(209),(210),(211),(212),,,,(0),(1)\r\n";
        let (sjis, _, _) = SHIFT_JIS.encode(g21_src);
        let groups = parse_oreimo_album_list(&sjis);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].title, "みんなでゴッドイーター");
        assert_eq!(groups[0].event_image_ids, vec![0]);
        assert_eq!(groups[0].commentary_ids, vec![0, 1]);
        assert_eq!(groups[2].event_image_ids, vec![209, 210, 211, 212]);
        assert_eq!(groups[2].commentary_ids, vec![0, 1]);

        // Gen 2.0 (13 columns: title + 5 CG cols + 6 commentary cols)
        let g20_src = "\"勝負の行方\",(1),(2),,,,(21),(118),(22),(351),(23),(173),\r\n";
        let (sjis20, _, _) = SHIFT_JIS.encode(g20_src);
        let groups20 = parse_oreimo_album_list(&sjis20);
        assert_eq!(groups20.len(), 1);
        assert_eq!(groups20[0].event_image_ids, vec![1, 2]);
        assert_eq!(groups20[0].commentary_ids, vec![21, 118, 22, 351, 23, 173]);
    }

    #[test]
    fn parses_toradora_album_list_and_checks_unlock_state() {
        let td_src = "1\r\n2,3\r\n43,44,45,46\r\n";
        let groups = parse_toradora_album_list(td_src.as_bytes());
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[0].event_image_ids, vec![1]);
        assert_eq!(groups[1].event_image_ids, vec![2, 3]);
        assert_eq!(groups[2].event_image_ids, vec![43, 44, 45, 46]);

        let catalog = GalleryCatalog {
            disc_id: "ULJS-00186".into(),
            cg_groups: groups,
            ..Default::default()
        };
        let mut unlocked = BTreeSet::new();
        assert_eq!(catalog.unlocked_cg_count(&unlocked, false), 0);
        assert_eq!(catalog.unlocked_cg_count(&unlocked, true), 3);

        unlocked.insert("ULJS-00186:3".into());
        assert!(!catalog.is_cg_unlocked(&catalog.cg_groups[0], &unlocked, false));
        assert!(catalog.is_cg_unlocked(&catalog.cg_groups[1], &unlocked, false));
        assert_eq!(catalog.unlocked_cg_count(&unlocked, false), 1);
    }
}
