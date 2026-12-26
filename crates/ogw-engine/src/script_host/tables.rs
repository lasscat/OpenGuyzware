use std::collections::BTreeMap;

use ogw_script::{
    decode_shift_jis, yakusoku_speaker_name, AnoKeyTable, AnoMapTable, AnoUvTable, CharaNameEntry,
    CharaNameTable, EnvPspConfig, EventListCsv, FlistDir, HaganaiMapCsv, HaganaiMapSettings,
    HennekoAlbumList, HennekoCharaFaceTable, HennekoCharaLinq, HennekoFlowchartCsv,
    HennekoManpuMap, HennekoMapSelectCsv, HennekoNameTable, HennekoNekogamiCsv, ItemListEntry,
    ItemListTable, LoadScriptImageTable, ModelCsv, MotionChangeListCsv, MotionComplementCsv,
    MotionListCsv, OokamiActpedia, OokamiActpediaLayout, OokamiActpediaLinks, OokamiActpediaMap,
    OokamiAlbumList, PlaceNameTable, SceneListCsv, ScriptError, ScriptList, ScriptListEntry,
    SeList, TmkMapData, ToaruAlbumTable, Utf16Table, Utf8Table, VlFlagTable,
};
use ogw_vfs::{maybe_gunzip, CpkArchive, EngineGeneration, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

/// Parsed Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) Mikuru Hint Mail entry (`hintmail.csv`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsuisouHintMail {
    pub index: usize,
    pub sender: String,
    pub recipient: String,
    pub location: String,
    pub day: String,
    pub time: String,
    pub subject: String,
    pub body: String,
}

/// Single time-slot row in a Gen 2.0b `pamphlet.dat/<PHASE>.csv` schedule (`A1..F1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsuisouPhaseSlot {
    pub time_code: String,
    pub cells: Vec<String>,
}

/// Parsed Gen 2.0b `pamphlet.dat/<PHASE>.csv` timeline phase table (`A1`, `A2`, ..., `F1`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsuisouPhaseTable {
    pub phase_id: String,
    pub slots: Vec<TsuisouPhaseSlot>,
}

/// Parsed Gen 2.0b `stamp.dat/stamp.csv` collectible timeline stamp record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsuisouStampEntry {
    pub page: u32,
    pub phase_num: u32,
    pub x: i32,
    pub y: i32,
    pub size: u32,
    pub stamp_id: u32,
}

/// Parsed disc-level environment config and text/config metadata tables across Gen 1.0–2.2, `CpkAno`, and `CpkSsb`.
#[derive(Debug, Clone)]
pub struct DiscTextTables {
    pub envpsp: Option<EnvPspConfig>,
    pub flist_umd: Option<FlistDir>,
    pub flist_install: Option<FlistDir>,
    pub utf8_table: Option<Utf8Table>,
    pub utf16_table: Option<Utf16Table>,
    pub script_list: ScriptList,
    pub chara_names: Option<CharaNameTable>,
    pub place_names: Option<PlaceNameTable>,
    pub se_list: Option<SeList>,
    pub load_script_image: Option<LoadScriptImageTable>,
    pub item_list: Option<ItemListTable>,
    /// Gen 2.0b `hintmail.dat/hintmail.csv` entries.
    pub hint_mails: Vec<TsuisouHintMail>,
    /// Gen 2.0b `pamphlet.dat/{A1..F1}.csv` timeline phase tables.
    pub pamphlet_phases: Vec<TsuisouPhaseTable>,
    /// Gen 2.0b `stamp.dat/stamp.csv` collectible stamps.
    pub stamps: Vec<TsuisouStampEntry>,
    /// Gen 2.0c `first.dat/text.dat/vl_flg.txt.gz` local/global flag definitions (keyword names, etc.).
    pub vl_flags: Option<VlFlagTable>,
    /// Gen 2.0c `image_map.dat/csv.dat/settings.txt` map UI configuration.
    pub map_settings: Option<HaganaiMapSettings>,
    /// Gen 2.0c `image_map.dat/csv.dat/map*.csv` interactive destination maps keyed by map ID (`"0".."21"`).
    pub map_csvs: BTreeMap<String, HaganaiMapCsv>,
    /// Gen 1.1b (*Ookami Kakushi*) `ap.dat.gz` (79 Actpedia entries).
    pub ookami_actpedia: Option<OokamiActpedia>,
    /// Gen 1.1b (*Ookami Kakushi*) `actpedia.txt.gz` box-drawing layout.
    pub ookami_actpedia_layout: Option<OokamiActpediaLayout>,
    /// Gen 1.1b (*Ookami Kakushi*) `actpedialinklist.txt.gz` cross-references.
    pub ookami_actpedia_links: Option<OokamiActpediaLinks>,
    /// Gen 1.1b (*Ookami Kakushi*) `apmap.dat.gz` (11 progressive flowchart snapshots).
    pub ookami_actpedia_map: Option<OokamiActpediaMap>,
    /// Gen 1.1b (*Ookami Kakushi*) `albumlist.txt.gz` (81 CG gallery slots).
    pub ookami_album_list: Option<OokamiAlbumList>,
    /// Gen 2.2 (*Henneko*) `Name.csv` (89 speaker names).
    pub henneko_names: Option<HennekoNameTable>,
    /// Gen 2.2 (*Henneko*) `chara_face.txt` (181 body-to-face mappings).
    pub henneko_chara_faces: Option<HennekoCharaFaceTable>,
    /// Gen 2.2 (*Henneko*) `CharaLinqData.txt` accessory overlay coordinates.
    pub henneko_chara_linq: Option<HennekoCharaLinq>,
    /// Gen 2.2 (*Henneko*) `ManpMap.csv` emoticon anchors.
    pub henneko_manpu_map: Option<HennekoManpuMap>,
    /// Gen 2.2 (*Henneko*) `flowchart_data_c00..c06.csv` (254 `ON` rows).
    pub henneko_flowcharts: Vec<HennekoFlowchartCsv>,
    /// Gen 2.2 (*Henneko*) `cginfo.dat/AlbumList.txt` (80 CG entries).
    pub henneko_album_list: Option<HennekoAlbumList>,
    /// Gen 2.2 (*Henneko*) `map_select.dat/.../sharing_data.csv` (58 places).
    pub henneko_map_select: Option<HennekoMapSelectCsv>,
    /// Gen 2.2 (*Henneko*) `omake.dat/.../nekogami_data.csv` (34 Stony Cat wishes).
    pub henneko_nekogami: Option<HennekoNekogamiCsv>,
    /// `CpkAno` (*Anohana*) keyword table (`ANO00_00_00_00_KEY.DAT` + `dat_key*`).
    pub ano_key_table: Option<AnoKeyTable>,
    /// `CpkAno` (*Anohana*) Chichibu map pin table (`dat_map.dat`).
    pub ano_map_table: Option<AnoMapTable>,
    /// `CpkAno` (*Anohana*) character sprite UV rect table (`dat_uv.dat`).
    pub ano_uv_table: Option<AnoUvTable>,
    /// `CpkSsb` (*Toaru Ensemble*) `MapData.dat` (`TMK\0`, 148 timeline nodes).
    pub toaru_map_data: Option<TmkMapData>,
    /// `CpkSsb` (*Toaru Ensemble*) `albumData.bin` (99 gallery entries).
    pub toaru_album_table: Option<ToaruAlbumTable>,
    /// Gen 3.0 (*Oreimo Happy End*) `bgm.txt` track labels indexed by `OP 600` track ID.
    pub gen3_bgm_list: Vec<String>,
    /// Gen 3.0 `voice.txt` voice clip labels indexed by voice ID.
    pub gen3_voice_list: Vec<String>,
    /// Gen 3.0 `scene_list.csv` (192 route/scene flowchart entries).
    pub gen3_scene_list: Option<SceneListCsv>,
    /// Gen 3.0 `model.csv` (costume -> 3D `.phyre` bundle mappings).
    pub gen3_model_csv: Option<ModelCsv>,
    /// Gen 3.0 `EventList_01..05.csv` calendar event tables.
    pub gen3_event_lists: Vec<EventListCsv>,
    /// Gen 3.0 `first.dat/text.dat/motion_change_list.csv` (costume -> `ADV_*` motion bundle).
    pub gen3_motion_change_list: Option<MotionChangeListCsv>,
    /// Gen 3.0 `first.dat/motion_list.dat/*.csv` keyed by lowercase bundle stem (e.g. `adv_c_kiri_uni_a`).
    pub gen3_motion_lists: BTreeMap<String, MotionListCsv>,
    /// Gen 3.0 `first.dat/motion_complement.dat/*.csv` keyed by lowercase filename stem.
    pub gen3_motion_complements: BTreeMap<String, MotionComplementCsv>,
}

/// Parses all environment configs and text/config metadata tables present on the mounted UMD
/// (supporting Gen 1.0 loose UMDs, Gen 1.1/2.0/2.1 `first.dat/text`, and Gen 2.0b `RES.DAT` CSVs).
pub fn load_disc_text_tables(vfs: &mut MountedVfs) -> Result<DiscTextTables> {
    if vfs.features().is_loose_filesystem {
        let mut script_files: Vec<String> = vfs
            .list_usrdir_files("data/script/")
            .into_iter()
            .filter(|f| {
                let low = f.path.to_ascii_lowercase();
                let base = low.rsplit('/').next().unwrap_or(&low);
                base.ends_with(".dat") && !base.starts_with('.')
            })
            .map(|f| {
                f.path
                    .strip_prefix("PSP_GAME/USRDIR/")
                    .unwrap_or(&f.path)
                    .to_string()
            })
            .collect();
        script_files.sort_by_key(|a| a.to_ascii_lowercase());

        let entries: Vec<ScriptListEntry> = script_files
            .iter()
            .enumerate()
            .map(|(idx, rel_path)| {
                let raw_name = rel_path.rsplit('/').next().unwrap_or(rel_path).to_string();
                let stem = raw_name
                    .strip_suffix(".dat")
                    .or_else(|| raw_name.strip_suffix(".DAT"))
                    .unwrap_or(&raw_name)
                    .to_string();
                ScriptListEntry {
                    script_id: idx,
                    raw_name,
                    stem,
                }
            })
            .collect();

        let chara_entries: Vec<CharaNameEntry> = (0..16u16)
            .filter_map(|id| {
                let name = yakusoku_speaker_name(id)?;
                Some(CharaNameEntry {
                    index: usize::from(id),
                    name: name.to_string(),
                    atlas_rect: [0; 4],
                })
            })
            .collect();

        return Ok(DiscTextTables {
            envpsp: None,
            flist_umd: None,
            flist_install: None,
            utf8_table: None,
            utf16_table: None,
            script_list: ScriptList { entries },
            chara_names: Some(CharaNameTable {
                entries: chara_entries,
            }),
            place_names: None,
            se_list: None,
            load_script_image: None,
            item_list: None,
            hint_mails: Vec::new(),
            pamphlet_phases: Vec::new(),
            stamps: Vec::new(),
            vl_flags: None,
            map_settings: None,
            map_csvs: BTreeMap::new(),
            ookami_actpedia: None,
            ookami_actpedia_layout: None,
            ookami_actpedia_links: None,
            ookami_actpedia_map: None,
            ookami_album_list: None,
            henneko_names: None,
            henneko_chara_faces: None,
            henneko_chara_linq: None,
            henneko_manpu_map: None,
            henneko_flowcharts: Vec::new(),
            henneko_album_list: None,
            henneko_map_select: None,
            henneko_nekogami: None,
            ano_key_table: None,
            ano_map_table: None,
            ano_uv_table: None,
            toaru_map_data: None,
            toaru_album_table: None,
            gen3_bgm_list: Vec::new(),
            gen3_voice_list: Vec::new(),
            gen3_scene_list: None,
            gen3_model_csv: None,
            gen3_event_lists: Vec::new(),
            gen3_motion_change_list: None,
            gen3_motion_lists: BTreeMap::new(),
            gen3_motion_complements: BTreeMap::new(),
        });
    }

    // `CpkAno` (*Anohana*, ULJM-06115): non-GPDA `SCRIPT.cpk` with ANO*_CMD.DAT / ANO*_MES.DAT + tables.
    if vfs.features().generation == EngineGeneration::CpkAno {
        let mut entries: Vec<ScriptListEntry> = Vec::new();
        let mut ano_key_table: Option<AnoKeyTable> = None;
        let mut ano_map_table: Option<AnoMapTable> = None;
        let mut ano_uv_table: Option<AnoUvTable> = None;

        if vfs.umd().exists("PSP_GAME/USRDIR/SCRIPT.cpk") {
            let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
            let cpk = CpkArchive::parse(&cpk_bytes)?;
            let mut stems: Vec<String> = cpk
                .entries()
                .iter()
                .filter_map(|e| {
                    let up = e.file_name.to_ascii_uppercase();
                    if up.starts_with("ANO") && up.ends_with("_CMD.DAT") {
                        let stem = e
                            .file_name
                            .get(..e.file_name.len().saturating_sub("_CMD.DAT".len()))?;
                        Some(stem.to_string())
                    } else {
                        None
                    }
                })
                .collect();
            stems.sort_by_key(|s| s.to_ascii_uppercase());
            stems.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
            entries = stems
                .into_iter()
                .enumerate()
                .map(|(script_id, stem)| ScriptListEntry {
                    script_id,
                    raw_name: format!("{stem}_CMD.DAT"),
                    stem,
                })
                .collect();

            let read_cpk = |name: &str| -> Option<Vec<u8>> {
                let entry = cpk.find(name)?;
                cpk.read_entry_decompressed(&cpk_bytes, entry).ok()
            };
            if let (Some(k0), Some(k1), Some(k2), Some(k3)) = (
                read_cpk("ANO00_00_00_00_KEY.DAT"),
                read_cpk("dat_key.dat"),
                read_cpk("dat_key_doc.dat"),
                read_cpk("dat_key_flag.dat"),
            ) {
                ano_key_table = AnoKeyTable::from_parts(&k0, &k1, &k2, &k3).ok();
            }
            if let Some(m) = read_cpk("dat_map.dat") {
                ano_map_table = AnoMapTable::parse(&m).ok();
            }
            if let Some(u) = read_cpk("dat_uv.dat") {
                ano_uv_table = AnoUvTable::parse(&u).ok();
            }
        }

        return Ok(DiscTextTables {
            envpsp: None,
            flist_umd: None,
            flist_install: None,
            utf8_table: None,
            utf16_table: None,
            script_list: ScriptList { entries },
            chara_names: None,
            place_names: None,
            se_list: None,
            load_script_image: None,
            item_list: None,
            hint_mails: Vec::new(),
            pamphlet_phases: Vec::new(),
            stamps: Vec::new(),
            vl_flags: None,
            map_settings: None,
            map_csvs: BTreeMap::new(),
            ookami_actpedia: None,
            ookami_actpedia_layout: None,
            ookami_actpedia_links: None,
            ookami_actpedia_map: None,
            ookami_album_list: None,
            henneko_names: None,
            henneko_chara_faces: None,
            henneko_chara_linq: None,
            henneko_manpu_map: None,
            henneko_flowcharts: Vec::new(),
            henneko_album_list: None,
            henneko_map_select: None,
            henneko_nekogami: None,
            ano_key_table,
            ano_map_table,
            ano_uv_table,
            toaru_map_data: None,
            toaru_album_table: None,
            gen3_bgm_list: Vec::new(),
            gen3_voice_list: Vec::new(),
            gen3_scene_list: None,
            gen3_model_csv: None,
            gen3_event_lists: Vec::new(),
            gen3_motion_change_list: None,
            gen3_motion_lists: BTreeMap::new(),
            gen3_motion_complements: BTreeMap::new(),
        });
    }

    // `CpkSsb` (*Toaru Ensemble*, NPJH-50700): non-GPDA `DATA.cpk` with `.ssb`, `MapData.dat`, `albumData.bin`.
    if vfs.features().generation == EngineGeneration::CpkSsb {
        let mut entries: Vec<ScriptListEntry> = Vec::new();
        let mut toaru_map_data: Option<TmkMapData> = None;
        let mut toaru_album_table: Option<ToaruAlbumTable> = None;

        if vfs.umd().exists("PSP_GAME/USRDIR/DATA.cpk") {
            let cpk_bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
            let cpk = CpkArchive::parse(&cpk_bytes)?;

            if let Some(me) = cpk.find("MapData.dat") {
                if let Ok(raw) = cpk.read_entry_decompressed(&cpk_bytes, me) {
                    toaru_map_data = TmkMapData::parse(&raw).ok();
                }
            }
            if let Some(ae) = cpk.find("albumData.bin") {
                if let Ok(raw) = cpk.read_entry_decompressed(&cpk_bytes, ae) {
                    toaru_album_table = ToaruAlbumTable::parse(&raw).ok();
                }
            }

            // Collect all `.ssb` filenames available in `DATA.cpk`.
            let mut all_ssb: Vec<String> = cpk
                .entries()
                .iter()
                .filter_map(|e| {
                    if e.file_name.to_ascii_lowercase().ends_with(".ssb") {
                        Some(e.file_name.clone())
                    } else {
                        None
                    }
                })
                .collect();
            all_ssb.sort_by_key(|s| s.to_ascii_uppercase());

            let mut ordered: Vec<String> = Vec::new();
            let mut seen: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
            // Order story timeline entries from MapData.dat first (excluding debug D1_0700_PAN.ssb).
            if let Some(ref map) = toaru_map_data {
                for m in &map.entries {
                    let fname = if m.ssb_name.to_ascii_lowercase().ends_with(".ssb") {
                        m.ssb_name.clone()
                    } else {
                        format!("{}.ssb", m.ssb_name)
                    };
                    if fname.eq_ignore_ascii_case("D1_0700_PAN.ssb") {
                        continue;
                    }
                    let key = fname.to_ascii_uppercase();
                    if all_ssb.iter().any(|s| s.to_ascii_uppercase() == key) && seen.insert(key) {
                        ordered.push(fname);
                    }
                }
            }
            // Append remaining `.ssb` scripts alphabetically (with debug script last).
            let mut debug_tail = Vec::new();
            for fname in all_ssb {
                let key = fname.to_ascii_uppercase();
                if seen.contains(&key) {
                    continue;
                }
                if fname.eq_ignore_ascii_case("D1_0700_PAN.ssb") {
                    debug_tail.push(fname);
                } else {
                    seen.insert(key);
                    ordered.push(fname);
                }
            }
            ordered.extend(debug_tail);

            entries = ordered
                .into_iter()
                .enumerate()
                .map(|(script_id, raw_name)| {
                    let stem = raw_name
                        .strip_suffix(".ssb")
                        .or_else(|| raw_name.strip_suffix(".SSB"))
                        .unwrap_or(&raw_name)
                        .to_string();
                    ScriptListEntry {
                        script_id,
                        raw_name,
                        stem,
                    }
                })
                .collect();
        }

        return Ok(DiscTextTables {
            envpsp: None,
            flist_umd: None,
            flist_install: None,
            utf8_table: None,
            utf16_table: None,
            script_list: ScriptList { entries },
            chara_names: None,
            place_names: None,
            se_list: None,
            load_script_image: None,
            item_list: None,
            hint_mails: Vec::new(),
            pamphlet_phases: Vec::new(),
            stamps: Vec::new(),
            vl_flags: None,
            map_settings: None,
            map_csvs: BTreeMap::new(),
            ookami_actpedia: None,
            ookami_actpedia_layout: None,
            ookami_actpedia_links: None,
            ookami_actpedia_map: None,
            ookami_album_list: None,
            henneko_names: None,
            henneko_chara_faces: None,
            henneko_chara_linq: None,
            henneko_manpu_map: None,
            henneko_flowcharts: Vec::new(),
            henneko_album_list: None,
            henneko_map_select: None,
            henneko_nekogami: None,
            ano_key_table: None,
            ano_map_table: None,
            ano_uv_table: None,
            toaru_map_data,
            toaru_album_table,
            gen3_bgm_list: Vec::new(),
            gen3_voice_list: Vec::new(),
            gen3_scene_list: None,
            gen3_model_csv: None,
            gen3_event_lists: Vec::new(),
            gen3_motion_change_list: None,
            gen3_motion_lists: BTreeMap::new(),
            gen3_motion_complements: BTreeMap::new(),
        });
    }

    let envpsp = if vfs.umd().exists("PSP_GAME/USRDIR/envpsp.dat") {
        let bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/envpsp.dat")?;
        Some(EnvPspConfig::parse(&bytes)?)
    } else {
        None
    };

    let flist_umd = if vfs.umd().exists("PSP_GAME/USRDIR/1flist.dir") {
        let bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/1flist.dir")?;
        Some(FlistDir::parse(&bytes)?)
    } else {
        None
    };

    let flist_install = if vfs.umd().exists("PSP_GAME/USRDIR/3flist.dir") {
        let bytes = vfs.umd_mut().read_file("PSP_GAME/USRDIR/3flist.dir")?;
        Some(FlistDir::parse(&bytes)?)
    } else {
        None
    };

    let generation = vfs.features().generation;
    let (
        utf8_table,
        utf16_table,
        script_list,
        mut chara_names,
        place_names,
        se_list,
        load_script_image,
        mut item_list,
        vl_flags,
        ookami_actpedia,
        ookami_actpedia_layout,
        ookami_actpedia_links,
        ookami_actpedia_map,
        ookami_album_list,
        henneko_names,
        henneko_chara_faces,
        henneko_chara_linq,
        henneko_manpu_map,
        henneko_flowcharts,
        mut henneko_album_list,
        gen3_bgm_list,
        gen3_voice_list,
        gen3_scene_list,
        gen3_model_csv,
        gen3_event_lists,
        gen3_motion_change_list,
        gen3_motion_lists,
        gen3_motion_complements,
    ) = {
        let first = vfs.first_dat()?;
        let text_gpda = first.open_nested("text")?;

        let read_opt = |names: &[&str]| -> Option<Vec<u8>> {
            for name in names {
                if let Ok(dec) = text_gpda.read_decompressed(name) {
                    return Some(dec);
                }
            }
            None
        };

        let utf8_table = read_opt(&["utf8.txt.gz", "utf8.txt"])
            .map(|b| Utf8Table::parse(&b))
            .transpose()?;
        let utf16_table = read_opt(&["utf16.txt.gz", "utf16.txt"])
            .map(|b| Utf16Table::parse(&b))
            .transpose()?;

        let script_list_raw = read_opt(&[
            "scriptname.txt.gz",
            "scriptname.txt",
            "scriptlist.txt.gz",
            "scriptlist.txt",
        ])
        .ok_or_else(|| {
            EngineError::Script(ScriptError::InvalidTable {
                table: "scriptname.txt",
                reason: "neither scriptname.txt nor scriptlist.txt found in first.dat/text".into(),
            })
        })?;
        let script_list = ScriptList::parse(&script_list_raw)?;

        let chara_names = read_opt(&["charaname.txt.gz", "charaname.txt"])
            .map(|b| CharaNameTable::parse(&b))
            .transpose()?;
        let place_names = read_opt(&["placename.txt.gz", "placename.txt"])
            .map(|b| PlaceNameTable::parse(&b))
            .transpose()?;
        let se_list = read_opt(&["selist.txt.gz", "selist.txt"])
            .map(|b| SeList::parse(&b))
            .transpose()?;
        // On Gen 2.0c (*Haganai Portable*), `first.dat/text.dat/loadscriptimage.csv.gz` is an
        // uncleaned Oreimo 1 leftover (300 lines vs 674 Haganai scripts) — ignore it.
        let load_script_image = if generation == EngineGeneration::Gen2_0c {
            None
        } else {
            read_opt(&["loadscriptimage.csv.gz", "loadscriptimage.csv"])
                .map(|b| LoadScriptImageTable::parse(&b))
                .transpose()?
        };
        let item_list = read_opt(&["ItemList.csv.gz", "ItemList.csv"])
            .map(|b| ItemListTable::parse(&b))
            .transpose()?;
        let vl_flags = read_opt(&["vl_flg.txt.gz", "vl_flg.txt", "vl_flg.h"])
            .map(|b| VlFlagTable::parse(&b))
            .transpose()?;
        // Gen 1.1b (*Ookami Kakushi*) Actpedia & album tables
        let ookami_actpedia =
            read_opt(&["ap.dat.gz", "ap.dat"]).and_then(|b| OokamiActpedia::parse(&b).ok());
        let ookami_actpedia_layout = read_opt(&["actpedia.txt.gz", "actpedia.txt"])
            .and_then(|b| OokamiActpediaLayout::parse(&b).ok());
        let ookami_actpedia_links = read_opt(&["actpedialinklist.txt.gz", "actpedialinklist.txt"])
            .and_then(|b| OokamiActpediaLinks::parse(&b).ok());
        let ookami_actpedia_map = read_opt(&["apmap.dat.gz", "apmap.dat"])
            .and_then(|b| OokamiActpediaMap::parse(&b).ok());
        let ookami_album_list = if generation == EngineGeneration::Gen1_1b {
            read_opt(&["albumlist.txt.gz", "albumlist.txt"])
                .and_then(|b| OokamiAlbumList::parse(&b).ok())
        } else {
            None
        };
        // Gen 2.2 (*Henneko*) text/CSV tables (absent on earlier generations)
        let henneko_names =
            read_opt(&["Name.csv", "name.csv"]).and_then(|b| HennekoNameTable::parse(&b).ok());
        let henneko_chara_faces =
            read_opt(&["chara_face.txt"]).and_then(|b| HennekoCharaFaceTable::parse(&b).ok());
        let henneko_chara_linq = read_opt(&["CharaLinqData.txt", "charalinqdata.txt"])
            .and_then(|b| HennekoCharaLinq::parse(&b).ok());
        let henneko_manpu_map =
            read_opt(&["ManpMap.csv", "manpmap.csv"]).and_then(|b| HennekoManpuMap::parse(&b).ok());
        let mut henneko_flowcharts = Vec::new();
        for i in 0..=6 {
            let name = format!("flowchart_data_c{i:02}.csv");
            if let Some(raw) = read_opt(&[&name]) {
                if let Ok(parsed) = HennekoFlowchartCsv::parse(&raw) {
                    henneko_flowcharts.push(parsed);
                }
            }
        }
        let henneko_album_list = if generation == EngineGeneration::Gen2_2 {
            first
                .open_nested("cginfo")
                .ok()
                .and_then(|cg| {
                    cg.read_raw("AlbumList.txt")
                        .or_else(|_| cg.read_raw("albumlist.txt"))
                        .ok()
                })
                .and_then(|b| HennekoAlbumList::parse(b).ok())
        } else {
            None
        };
        // Gen 3.0 (*Oreimo Happy End*) text/CSV metadata tables
        let gen3_bgm_list = read_opt(&["bgm.txt"])
            .map(|b| {
                decode_shift_jis(&b)
                    .lines()
                    .map(|l| l.trim_end_matches('\r').trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let gen3_voice_list = read_opt(&["voice.txt"])
            .map(|b| {
                decode_shift_jis(&b)
                    .lines()
                    .map(|l| l.trim_end_matches('\r').trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let gen3_scene_list =
            read_opt(&["scene_list.csv"]).and_then(|b| SceneListCsv::parse(&b).ok());
        let gen3_model_csv = read_opt(&["model.csv"]).and_then(|b| ModelCsv::parse(&b).ok());
        let mut gen3_event_lists = Vec::new();
        const GEN3_EVENT_LIST_FILES: &[(&str, &str)] = &[
            ("EventList_01_KIR.csv", "EventList_01.csv"),
            ("EventList_02_KUR.csv", "EventList_02.csv"),
            ("EventList_03_AYA.csv", "EventList_03.csv"),
            ("EventList_04_KAN.csv", "EventList_04.csv"),
            ("EventList_05_MAN.csv", "EventList_05.csv"),
        ];
        for &(primary, fallback) in GEN3_EVENT_LIST_FILES {
            if let Some(raw) = read_opt(&[primary, fallback]) {
                if let Ok(parsed) = EventListCsv::parse(&raw) {
                    gen3_event_lists.push(parsed);
                }
            }
        }
        let gen3_motion_change_list = if generation == EngineGeneration::Gen3_0 {
            read_opt(&["motion_change_list.csv"]).and_then(|b| MotionChangeListCsv::parse(&b).ok())
        } else {
            None
        };
        let mut gen3_motion_lists = BTreeMap::new();
        let mut gen3_motion_complements = BTreeMap::new();
        if generation == EngineGeneration::Gen3_0 {
            if let Ok(ml_gpda) = first.open_nested("motion_list") {
                for (idx, entry) in ml_gpda.entries().iter().enumerate() {
                    if let Ok(raw) = ml_gpda.entry_bytes(idx) {
                        if let Ok(parsed) = MotionListCsv::parse(raw) {
                            let stem = entry
                                .name
                                .trim()
                                .to_ascii_lowercase()
                                .trim_end_matches(".gz")
                                .trim_end_matches(".csv")
                                .to_string();
                            if !stem.is_empty() {
                                gen3_motion_lists.insert(stem, parsed);
                            }
                        }
                    }
                }
            }
            if let Ok(mc_gpda) = first.open_nested("motion_complement") {
                for (idx, entry) in mc_gpda.entries().iter().enumerate() {
                    if let Ok(raw) = mc_gpda.entry_bytes(idx) {
                        if let Ok(parsed) = MotionComplementCsv::parse(raw) {
                            let stem = entry
                                .name
                                .trim()
                                .to_ascii_lowercase()
                                .trim_end_matches(".gz")
                                .trim_end_matches(".csv")
                                .to_string();
                            if !stem.is_empty() {
                                gen3_motion_complements.insert(stem, parsed);
                            }
                        }
                    }
                }
            }
        }
        (
            utf8_table,
            utf16_table,
            script_list,
            chara_names,
            place_names,
            se_list,
            load_script_image,
            item_list,
            vl_flags,
            ookami_actpedia,
            ookami_actpedia_layout,
            ookami_actpedia_links,
            ookami_actpedia_map,
            ookami_album_list,
            henneko_names,
            henneko_chara_faces,
            henneko_chara_linq,
            henneko_manpu_map,
            henneko_flowcharts,
            henneko_album_list,
            gen3_bgm_list,
            gen3_voice_list,
            gen3_scene_list,
            gen3_model_csv,
            gen3_event_lists,
            gen3_motion_change_list,
            gen3_motion_lists,
            gen3_motion_complements,
        )
    };

    // Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) stores speaker names, items, hint mails,
    // pamphlet phase schedules, and collectible stamps inside `RES.DAT/main_resource.dat/...`.
    let mut hint_mails = Vec::new();
    let mut pamphlet_phases = Vec::new();
    let mut stamps = Vec::new();
    let mut map_settings: Option<HaganaiMapSettings> = None;
    let mut map_csvs: BTreeMap<String, HaganaiMapCsv> = BTreeMap::new();
    let mut henneko_map_select: Option<HennekoMapSelectCsv> = None;
    let mut henneko_nekogami: Option<HennekoNekogamiCsv> = None;

    if let Some(map) = vfs.seekmap().cloned() {
        let mut chara_csv_entry = None;
        let mut item_csv_entry = None;
        let mut hint_csv_entry = None;
        let mut stamp_csv_entry = None;
        let mut pamphlet_entries: Vec<(String, SeekmapEntry)> = Vec::new();
        let mut map_settings_entry = None;
        let mut map_csv_entries: Vec<(String, SeekmapEntry)> = Vec::new();
        let mut henneko_sharing_entry = None;
        let mut henneko_nekogami_entry = None;
        let mut henneko_album_entry = None;

        for entry in map.leaf_entries() {
            let low = entry.name.to_ascii_lowercase();
            let path_low = entry.path.to_ascii_lowercase();
            if low == "charactersname.csv" {
                chara_csv_entry = Some(entry.clone());
            } else if low == "sharing_data.csv" && path_low.contains("map_select") {
                henneko_sharing_entry = Some(entry.clone());
            } else if low == "nekogami_data.csv" && path_low.contains("omake") {
                henneko_nekogami_entry = Some(entry.clone());
            } else if generation == EngineGeneration::Gen2_2
                && low == "albumlist.txt"
                && path_low.contains("omake")
            {
                henneko_album_entry = Some(entry.clone());
            } else if low == "itemlist.csv" && path_low.contains("itemlist.dat") {
                item_csv_entry = Some(entry.clone());
            } else if low == "hintmail.csv" {
                hint_csv_entry = Some(entry.clone());
            } else if low == "stamp.csv" && path_low.contains("stamp.dat") {
                stamp_csv_entry = Some(entry.clone());
            } else if path_low.contains("pamphlet.dat/") && low.ends_with(".csv") {
                let phase_id = entry
                    .name
                    .strip_suffix(".csv")
                    .or_else(|| entry.name.strip_suffix(".CSV"))
                    .unwrap_or(&entry.name)
                    .to_ascii_uppercase();
                pamphlet_entries.push((phase_id, entry.clone()));
            } else if path_low.contains("image_map.dat/") && low == "settings.txt" {
                map_settings_entry = Some(entry.clone());
            } else if path_low.contains("image_map.dat/")
                && low.starts_with("map")
                && low.ends_with(".csv")
            {
                if let Some(num_str) = low.strip_prefix("map").and_then(|s| s.strip_suffix(".csv"))
                {
                    if let Ok(num) = num_str.parse::<u32>() {
                        map_csv_entries.push((num.to_string(), entry.clone()));
                    }
                }
            }
        }

        if let Some(entry) = map_settings_entry {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                map_settings = HaganaiMapSettings::parse(&raw).ok();
            }
        }
        for (map_id, entry) in map_csv_entries {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                if let Ok(parsed) = HaganaiMapCsv::parse(&raw) {
                    map_csvs.insert(map_id, parsed);
                }
            }
        }

        if chara_names.is_none() {
            if let Some(entry) = chara_csv_entry {
                if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                    chara_names = Some(parse_tsuisou_charaname_csv(&raw));
                }
            }
        }
        if item_list.is_none() {
            if let Some(entry) = item_csv_entry {
                if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                    item_list = Some(parse_tsuisou_itemlist_csv(&raw));
                }
            }
        }
        if let Some(entry) = hint_csv_entry {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                hint_mails = parse_tsuisou_hintmail_csv(&raw);
            }
        }
        if let Some(entry) = stamp_csv_entry {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                stamps = parse_tsuisou_stamp_csv(&raw);
            }
        }
        pamphlet_entries.sort_by(|a, b| a.0.cmp(&b.0));
        for (phase_id, entry) in pamphlet_entries {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                pamphlet_phases.push(parse_tsuisou_pamphlet_csv(&phase_id, &raw));
            }
        }
        if let Some(entry) = henneko_sharing_entry {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                henneko_map_select = HennekoMapSelectCsv::parse(&raw).ok();
            }
        }
        if let Some(entry) = henneko_nekogami_entry {
            if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                henneko_nekogami = HennekoNekogamiCsv::parse(&raw).ok();
            }
        }
        if henneko_album_list.is_none() {
            if let Some(entry) = henneko_album_entry {
                if let Ok(raw) = vfs.read_seekmap_entry(&entry) {
                    henneko_album_list = HennekoAlbumList::parse(&raw).ok();
                }
            }
        }
    }

    Ok(DiscTextTables {
        envpsp,
        flist_umd,
        flist_install,
        utf8_table,
        utf16_table,
        script_list,
        chara_names,
        place_names,
        se_list,
        load_script_image,
        item_list,
        hint_mails,
        pamphlet_phases,
        stamps,
        vl_flags,
        map_settings,
        map_csvs,
        ookami_actpedia,
        ookami_actpedia_layout,
        ookami_actpedia_links,
        ookami_actpedia_map,
        ookami_album_list,
        henneko_names,
        henneko_chara_faces,
        henneko_chara_linq,
        henneko_manpu_map,
        henneko_flowcharts,
        henneko_album_list,
        henneko_map_select,
        henneko_nekogami,
        ano_key_table: None,
        ano_map_table: None,
        ano_uv_table: None,
        toaru_map_data: None,
        toaru_album_table: None,
        gen3_bgm_list,
        gen3_voice_list,
        gen3_scene_list,
        gen3_model_csv,
        gen3_event_lists,
        gen3_motion_change_list,
        gen3_motion_lists,
        gen3_motion_complements,
    })
}

/// Parses Gen 2.0b `Charactersname.csv` (`<speaker_name>,<sg_nameNNN>`).
pub fn parse_tsuisou_charaname_csv(raw: &[u8]) -> CharaNameTable {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut entries = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split(',');
        let name = parts.next().unwrap_or("").trim().to_string();
        if name.is_empty() {
            continue;
        }
        let index = entries.len();
        entries.push(CharaNameEntry {
            index,
            name,
            atlas_rect: [0; 4],
        });
    }
    CharaNameTable { entries }
}

/// Parses Gen 2.0b `itemlist.csv` (`<id>,<name>,<select_tex>,<get_tex>,<list_tex>`).
pub fn parse_tsuisou_itemlist_csv(raw: &[u8]) -> ItemListTable {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut entries = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.len() < 2 {
            continue;
        }
        let id = cols[0].parse::<usize>().unwrap_or(entries.len());
        let name = cols[1].to_string();
        let description = cols.get(2).copied().unwrap_or("").to_string();
        if name.is_empty() {
            continue;
        }
        entries.push(ItemListEntry {
            index: id,
            name,
            description,
        });
    }
    ItemListTable { entries }
}

/// Parses Gen 2.0b `hintmail.csv` (RFC-4180 multi-line quoted Shift-JIS CSV).
pub fn parse_tsuisou_hintmail_csv(raw: &[u8]) -> Vec<TsuisouHintMail> {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let rows = parse_rfc4180_csv(&text);
    let mut out = Vec::new();
    for row in rows {
        if row.len() < 6 {
            continue;
        }
        let sender = row[0].trim().to_string();
        let subject = row[5].trim().to_string();
        if sender.is_empty() && subject.is_empty() {
            continue;
        }
        let idx = out.len();
        out.push(TsuisouHintMail {
            index: idx,
            sender,
            recipient: row[1].trim().to_string(),
            location: row[2].trim().to_string(),
            day: row[3].trim().to_string(),
            time: row[4].trim().to_string(),
            subject,
            body: row.get(6).map(|s| s.trim().to_string()).unwrap_or_default(),
        });
    }
    out
}

/// Parses Gen 2.0b `pamphlet.dat/<PHASE>.csv` schedule tables (`HHMM,cell1,cell2,...`).
pub fn parse_tsuisou_pamphlet_csv(phase_id: &str, raw: &[u8]) -> TsuisouPhaseTable {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut slots = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let cols: Vec<&str> = trimmed.split(',').map(str::trim).collect();
        if cols.is_empty() || cols[0].is_empty() {
            continue;
        }
        let cells: Vec<String> = cols[1..]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| (*s).to_string())
            .collect();
        slots.push(TsuisouPhaseSlot {
            time_code: cols[0].to_string(),
            cells,
        });
    }
    TsuisouPhaseTable {
        phase_id: phase_id.to_string(),
        slots,
    }
}

/// Parses Gen 2.0b `stamp.dat/stamp.csv` (`page,phase_num,x,y,size,stamp_id`).
pub fn parse_tsuisou_stamp_csv(raw: &[u8]) -> Vec<TsuisouStampEntry> {
    let dec = maybe_gunzip(raw).unwrap_or(std::borrow::Cow::Borrowed(raw));
    let text = decode_shift_jis(&dec);
    let mut out = Vec::new();
    for line in text.lines() {
        let cols: Vec<&str> = line.trim().split(',').map(str::trim).collect();
        if cols.len() < 6 {
            continue;
        }
        if let (Ok(page), Ok(phase_num), Ok(x), Ok(y), Ok(size), Ok(stamp_id)) = (
            cols[0].parse::<u32>(),
            cols[1].parse::<u32>(),
            cols[2].parse::<i32>(),
            cols[3].parse::<i32>(),
            cols[4].parse::<u32>(),
            cols[5].parse::<u32>(),
        ) {
            out.push(TsuisouStampEntry {
                page,
                phase_num,
                x,
                y,
                size,
                stamp_id,
            });
        }
    }
    out
}

fn parse_rfc4180_csv(input: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else if c != '\r' {
                field.push(c);
            }
        } else {
            match c {
                '"' => in_quotes = true,
                ',' => {
                    row.push(std::mem::take(&mut field));
                }
                '\n' => {
                    row.push(std::mem::take(&mut field));
                    if row.iter().any(|s| !s.trim().is_empty()) {
                        rows.push(std::mem::take(&mut row));
                    } else {
                        row.clear();
                    }
                }
                '\r' => {}
                _ => field.push(c),
            }
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        if row.iter().any(|s| !s.trim().is_empty()) {
            rows.push(row);
        }
    }
    rows
}
