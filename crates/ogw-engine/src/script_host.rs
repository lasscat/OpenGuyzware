use std::collections::{BTreeMap, HashMap};

use ogw_script::{
    decode_shift_jis, yakusoku_speaker_name, CharaNameEntry, CharaNameTable, DialogueLine,
    EnvPspConfig, FlistDir, HaganaiMapCsv, HaganaiMapSettings, IrScript, ItemListEntry,
    ItemListTable, LayerImageCmd, LoadScriptImageTable, ObjScript, ObjV1Script, PlaceNameTable,
    PortraitOp, ScriptError, ScriptList, ScriptListEntry, ScriptVm, SeList, Utf16Table, Utf8Table,
    VlFlagTable, VmHost, VmYield, VoicePack, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{maybe_gunzip, EngineGeneration, MountedVfs, SeekmapEntry};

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

/// Parsed disc-level environment config and text/config metadata tables across Gen 1.0–2.1.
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
}

/// Resolved script location (seekmap entry or Gen 1.0 loose UMD path) and optional voicepack.
#[derive(Debug, Clone)]
pub struct ResolvedScriptEntry {
    pub script_id: usize,
    pub stem: String,
    pub obj_entry: SeekmapEntry,
    pub voicepack_entry: Option<SeekmapEntry>,
    /// Populated on Gen 1.0 loose-filesystem UMDs (`data/script/s_*.dat`).
    pub loose_umd_path: Option<String>,
}

/// Summary of events observed during a headless `ScriptVm` smoke test.
#[derive(Debug, Clone, Default)]
pub struct SmokeRunReport {
    pub start_script_id: usize,
    pub start_script_name: String,
    pub steps_executed: u64,
    pub scripts_visited: Vec<usize>,
    pub dialogues_seen: usize,
    pub choices_seen: usize,
    pub bgm_events: usize,
    pub se_events: usize,
    pub layer_events: usize,
    pub portrait_events: usize,
    pub movie_events: usize,
    pub read_messages_recorded: usize,
    pub save_state_roundtrip_ok: bool,
    pub final_yield: String,
}

/// Bridges `MountedVfs` + `ogw-script` to load tables, resolve scripts/voicepacks across
/// Gen 1.0 / 1.1 / 2.0 / 2.0b / 2.1, and act as a `VmHost` for headless or graphical execution.
pub struct VfsScriptHost<'a> {
    vfs: &'a mut MountedVfs,
    generation: EngineGeneration,
    tables: DiscTextTables,
    zz1: Zz1Table,
    zz2: Zz2Table,
    zz3: Zz3Table,
    resolved_scripts: Vec<ResolvedScriptEntry>,
    ir_cache: HashMap<usize, IrScript>,
    // Lightweight event counters for headless smoke runs & diagnostics.
    pub scripts_loaded: Vec<usize>,
    pub dialogue_count: usize,
    pub bgm_count: usize,
    pub se_count: usize,
    pub layer_count: usize,
    pub portrait_count: usize,
    pub movie_count: usize,
}

impl<'a> VfsScriptHost<'a> {
    /// Initializes a script host over a mounted UMD VFS, parsing `envpsp.dat` / `flist.dir`,
    /// `first.dat/text/*` (or Gen 1.0 loose `data/script/s_*.dat`), `zz1/2/3.tmp`, and resolving
    /// every scenario script + companion voicepack.
    pub fn open(vfs: &'a mut MountedVfs) -> Result<Self> {
        let generation = vfs.features().generation;
        let is_loose = vfs.features().is_loose_filesystem;
        let tables = load_disc_text_tables(vfs)?;

        let (zz1, zz2, zz3) = if is_loose {
            (
                Zz1Table {
                    entries: Vec::new(),
                },
                Zz2Table {
                    records: Vec::new(),
                },
                Zz3Table {
                    records: Vec::new(),
                },
            )
        } else {
            let first = vfs.first_dat()?;
            let script_gpda = first.open_nested("script")?;
            let z1 = Zz1Table::parse(script_gpda.read_raw("zz1.tmp")?)?;
            let z2 = Zz2Table::parse(script_gpda.read_raw("zz2.tmp")?)?;
            let z3 = Zz3Table::parse(script_gpda.read_raw("zz3.tmp")?)?;
            (z1, z2, z3)
        };

        let resolved_scripts = resolve_disc_scripts(vfs, &tables.script_list)?;

        Ok(Self {
            vfs,
            generation,
            tables,
            zz1,
            zz2,
            zz3,
            resolved_scripts,
            ir_cache: HashMap::new(),
            scripts_loaded: Vec::new(),
            dialogue_count: 0,
            bgm_count: 0,
            se_count: 0,
            layer_count: 0,
            portrait_count: 0,
            movie_count: 0,
        })
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
    }

    pub fn tables(&self) -> &DiscTextTables {
        &self.tables
    }

    pub fn zz1(&self) -> &Zz1Table {
        &self.zz1
    }

    pub fn zz2(&self) -> &Zz2Table {
        &self.zz2
    }

    pub fn zz3(&self) -> &Zz3Table {
        &self.zz3
    }

    pub fn resolved_scripts(&self) -> &[ResolvedScriptEntry] {
        &self.resolved_scripts
    }

    /// Resolves a user script query (stem, filename, or numeric `script_id`).
    pub fn find_script(&self, query: &str) -> Option<&ResolvedScriptEntry> {
        let cleaned = query
            .trim()
            .strip_suffix(".dat")
            .or_else(|| query.trim().strip_suffix(".DAT"))
            .unwrap_or(query.trim());
        let entry = self
            .tables
            .script_list
            .find(query)
            .or_else(|| self.tables.script_list.find(cleaned))?;
        self.resolved_scripts.get(entry.script_id)
    }

    /// Reads and parses the Gen 1.1–2.1 `.obj` bytecode for `script_id`.
    pub fn parse_obj(&mut self, script_id: usize) -> Result<ObjScript> {
        let entry = self
            .resolved_scripts
            .get(script_id)
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?
            .obj_entry
            .clone();
        let raw = self.vfs.read_seekmap_entry(&entry)?;
        Ok(ObjScript::parse(&raw, self.generation)?)
    }

    /// Reads and parses a Gen 1.0 `OBJ\0` loose script (`data/script/s_*.dat`) for `script_id`.
    pub fn parse_obj_v1(&mut self, script_id: usize) -> Result<ObjV1Script> {
        let path = self
            .resolved_scripts
            .get(script_id)
            .and_then(|r| r.loose_umd_path.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} has no loose Gen 1.0 script path"
                )))
            })?;
        let raw = self.vfs.read_virtual(&path)?;
        Ok(ObjV1Script::parse(&raw)?)
    }

    /// Parses and lowers `script_id` to unified [`IrScript`] regardless of engine generation.
    pub fn parse_ir(&mut self, script_id: usize) -> Result<IrScript> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?;
        if self.generation == EngineGeneration::Gen1_0 {
            let v1 = self.parse_obj_v1(script_id)?;
            Ok(v1.to_ir(Some(script_id), Some(stem)))
        } else {
            let obj = self.parse_obj(script_id)?;
            Ok(IrScript::lower(&obj, Some(script_id), Some(stem)))
        }
    }

    /// Reads and parses the companion voicepack (`<script>.dat.gz` or `001voicepack.gz`) for `script_id`.
    pub fn parse_voicepack(&mut self, script_id: usize) -> Result<Option<VoicePack>> {
        let vp_entry = self
            .resolved_scripts
            .get(script_id)
            .and_then(|r| r.voicepack_entry.clone());
        match vp_entry {
            Some(entry) => {
                let raw = self.vfs.read_seekmap_entry(&entry)?;
                Ok(Some(VoicePack::parse(&raw)?))
            }
            None => Ok(None),
        }
    }

    /// Finds the disc's entry-point script across Gen 1.0–2.1:
    /// - Gen 1.0 (*Yakusoku*): `s_0000ess0`
    /// - Gen 2.0b (*Tsuisou*): `A01_07AA0` (skipping developer debug menus `A00_00AA0`/`A00_00AA1`)
    /// - Gen 2.0c (*Haganai Portable*): `_0011ess0` (skipping developer jump menu `_0000Index`)
    /// - Gen 1.1 / 2.0 / 2.1: `STARTPOINT`, `AASTARTPOINT`, or `_AASTARTPOINT` (fallback `0`)
    pub fn entry_script_id(&self) -> usize {
        if self.generation == EngineGeneration::Gen1_0 {
            for cand in ["s_0000ess0", "s_0000ess1"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::Gen2_0b {
            if let Some(found) = self.tables.script_list.find("A01_07AA0") {
                return found.script_id;
            }
        }
        if self.generation == EngineGeneration::Gen2_0c {
            if let Some(found) = self.tables.script_list.find("_0011ess0") {
                return found.script_id;
            }
        }
        for candidate in ["STARTPOINT", "AASTARTPOINT", "_AASTARTPOINT"] {
            if let Some(found) = self.tables.script_list.find(candidate) {
                return found.script_id;
            }
        }
        0
    }

    /// Runs a deterministic headless dry-run smoke test starting from the disc's entry script,
    /// verifying IR execution, save-state serialization/restore, and real dialogue tracking.
    pub fn run_headless_smoke_test(&mut self, max_yields: usize) -> Result<SmokeRunReport> {
        let start_id = self.entry_script_id();
        let start_name = self
            .resolved_scripts
            .get(start_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("#{start_id}"));

        let zz2 = self.zz2.clone();
        let zz3 = self.zz3.clone();
        let mut vm = ScriptVm::new(
            (!zz2.records.is_empty()).then_some(&zz2),
            (!zz3.records.is_empty()).then_some(&zz3),
        );
        vm.start_script(self, start_id)?;

        let mut choices_seen = 0usize;
        let mut final_yield = String::from("Continue");
        let mut saved_once = false;
        let mut save_roundtrip_ok = false;

        for _ in 0..max_yields {
            let y = vm.run_until_yield(self, 512)?;
            match y {
                VmYield::Dialogue { .. } => {
                    final_yield = "Dialogue".into();
                    if !saved_once {
                        let json = vm.snapshot().to_json()?;
                        let restored = ogw_script::VmState::from_json(&json)?;
                        save_roundtrip_ok = restored == vm.snapshot();
                        vm.restore(self, restored)?;
                        saved_once = true;
                    }
                }
                VmYield::Choice {
                    options,
                    is_debug_menu,
                    ..
                } => {
                    choices_seen += 1;
                    final_yield = if is_debug_menu {
                        "JumpMenu".into()
                    } else {
                        "Choice".into()
                    };
                    if !saved_once {
                        let json = vm.snapshot().to_json()?;
                        let restored = ogw_script::VmState::from_json(&json)?;
                        save_roundtrip_ok = restored == vm.snapshot();
                        vm.restore(self, restored)?;
                        saved_once = true;
                    }
                    if !options.is_empty() {
                        vm.choose(0)?;
                    } else {
                        break;
                    }
                }
                VmYield::OisChoice { options, .. } => {
                    choices_seen += 1;
                    final_yield = "OisChoice".into();
                    let _ = options;
                    vm.choose(0)?;
                }
                VmYield::Sos2TopicMenu { groups, .. } => {
                    choices_seen += 1;
                    final_yield = "Sos2TopicMenu".into();
                    if !groups.is_empty() {
                        vm.choose(0)?;
                    } else {
                        break;
                    }
                }
                VmYield::OisTsukkomi { .. } => {
                    choices_seen += 1;
                    final_yield = "OisTsukkomi".into();
                    vm.resolve_tsukkomi(true)?;
                }
                VmYield::MapSelect {
                    map_id, hide_flags, ..
                } => {
                    choices_seen += 1;
                    final_yield = format!("MapSelect({map_id})");
                    let target_stem = self
                        .tables
                        .map_csvs
                        .get(&map_id)
                        .and_then(|m| m.visible_places(&hide_flags).into_iter().next())
                        .map(|(_, p)| p.script_stem.clone());
                    vm.resolve_map_select(self, target_stem.as_deref())?;
                }
                VmYield::AaaDialogue { .. } => {
                    final_yield = "AaaDialogue".into();
                }
                VmYield::AaaChoice { options, .. } => {
                    choices_seen += 1;
                    final_yield = "AaaChoice".into();
                    if !options.is_empty() {
                        vm.choose(0)?;
                    } else {
                        vm.resolve_aaa_timeout()?;
                    }
                }
                VmYield::Wait { .. } => {
                    final_yield = "Wait".into();
                }
                VmYield::Movie { filename, .. } => {
                    final_yield = format!("Movie({filename})");
                }
                VmYield::Halted => {
                    final_yield = "Halted".into();
                    break;
                }
                VmYield::StepLimitReached => {
                    final_yield = "StepLimitReached".into();
                    break;
                }
                VmYield::Continue => {}
            }
        }

        // Also smoke-step the first narrative scenario script (script #1 on Gen 1.1/2.0/2.1,
        // or entry_script_id on Gen 1.0/2.0b/2.0c where script #0 may be a debug menu).
        let narrative_sid = if matches!(
            self.generation,
            EngineGeneration::Gen1_0 | EngineGeneration::Gen2_0b | EngineGeneration::Gen2_0c
        ) {
            start_id
        } else {
            1
        };
        if self.resolved_scripts.len() > narrative_sid && narrative_sid != start_id {
            vm.start_script(self, narrative_sid)?;
            for _ in 0..16 {
                match vm.run_until_yield(self, 256)? {
                    VmYield::Dialogue {
                        global_msg_id: Some(_),
                        ..
                    } => {
                        if !saved_once {
                            let json = vm.snapshot().to_json()?;
                            let restored = ogw_script::VmState::from_json(&json)?;
                            save_roundtrip_ok = restored == vm.snapshot();
                            vm.restore(self, restored)?;
                            saved_once = true;
                        }
                        break;
                    }
                    VmYield::Choice { options, .. } if !options.is_empty() => {
                        vm.choose(0)?;
                    }
                    VmYield::OisChoice { .. } | VmYield::Sos2TopicMenu { .. } => {
                        vm.choose(0)?;
                    }
                    VmYield::OisTsukkomi { .. } => {
                        vm.resolve_tsukkomi(true)?;
                    }
                    VmYield::MapSelect {
                        map_id, hide_flags, ..
                    } => {
                        let target_stem = self
                            .tables
                            .map_csvs
                            .get(&map_id)
                            .and_then(|m| m.visible_places(&hide_flags).into_iter().next())
                            .map(|(_, p)| p.script_stem.clone());
                        vm.resolve_map_select(self, target_stem.as_deref())?;
                    }
                    VmYield::AaaChoice { options, .. } => {
                        if !options.is_empty() {
                            vm.choose(0)?;
                        } else {
                            vm.resolve_aaa_timeout()?;
                        }
                    }
                    VmYield::Halted | VmYield::StepLimitReached => break,
                    _ => {}
                }
            }
        }

        if !saved_once {
            let json = vm.snapshot().to_json()?;
            let restored = ogw_script::VmState::from_json(&json)?;
            save_roundtrip_ok = restored == vm.snapshot();
        }

        Ok(SmokeRunReport {
            start_script_id: start_id,
            start_script_name: start_name,
            steps_executed: vm.state().steps_executed,
            scripts_visited: self.scripts_loaded.clone(),
            dialogues_seen: self.dialogue_count,
            choices_seen,
            bgm_events: self.bgm_count,
            se_events: self.se_count,
            layer_events: self.layer_count,
            portrait_events: self.portrait_count,
            movie_events: self.movie_count,
            read_messages_recorded: vm.state().read_messages.len(),
            save_state_roundtrip_ok: save_roundtrip_ok,
            final_yield,
        })
    }
}

impl VmHost for VfsScriptHost<'_> {
    fn load_script(&mut self, script_id: usize) -> ogw_script::Result<IrScript> {
        if let Some(cached) = self.ir_cache.get(&script_id) {
            return Ok(cached.clone());
        }
        let ir = self.parse_ir(script_id).map_err(|e| match e {
            EngineError::Script(se) => se,
            EngineError::Vfs(ve) => ScriptError::Vfs(ve),
            other => ScriptError::VmError(other.to_string()),
        })?;
        self.ir_cache.insert(script_id, ir.clone());
        if !self.scripts_loaded.contains(&script_id) {
            self.scripts_loaded.push(script_id);
        }
        Ok(ir)
    }

    fn resolve_script_name(&mut self, name: &str) -> Option<usize> {
        self.find_script(name).map(|r| r.script_id)
    }

    fn on_dialogue(
        &mut self,
        _script_id: usize,
        _insn_index: usize,
        _voice_id: i16,
        _speaker_id: i16,
        _line: &DialogueLine,
        _is_notice: bool,
    ) {
        self.dialogue_count += 1;
    }

    fn on_layer_image(&mut self, _cmd: &LayerImageCmd) {
        self.layer_count += 1;
    }

    fn on_portrait(&mut self, _op: &PortraitOp) {
        self.portrait_count += 1;
    }

    fn on_play_bgm(&mut self, _channel: u8, _track_id: u32, _volume_pct: u32) {
        self.bgm_count += 1;
    }

    fn on_play_se(&mut self, _se_id: u32, _volume_pct: u32) {
        self.se_count += 1;
    }

    fn on_play_movie(&mut self, _filename: &str, _skippable: bool) {
        self.movie_count += 1;
    }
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
    ) = {
        let first = vfs.first_dat()?;
        let text_gpda = first.open_nested("text")?;

        let read_opt = |names: &[&str]| -> Option<&[u8]> {
            for name in names {
                if let Ok(raw) = text_gpda.read_raw(name) {
                    return Some(raw);
                }
            }
            None
        };

        let utf8_table = read_opt(&["utf8.txt.gz", "utf8.txt"])
            .map(Utf8Table::parse)
            .transpose()?;
        let utf16_table = read_opt(&["utf16.txt.gz", "utf16.txt"])
            .map(Utf16Table::parse)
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
        let script_list = ScriptList::parse(script_list_raw)?;

        let chara_names = read_opt(&["charaname.txt.gz", "charaname.txt"])
            .map(CharaNameTable::parse)
            .transpose()?;
        let place_names = read_opt(&["placename.txt.gz", "placename.txt"])
            .map(PlaceNameTable::parse)
            .transpose()?;
        let se_list = read_opt(&["selist.txt.gz", "selist.txt"])
            .map(SeList::parse)
            .transpose()?;
        // On Gen 2.0c (*Haganai Portable*), `first.dat/text.dat/loadscriptimage.csv.gz` is an
        // uncleaned Oreimo 1 leftover (300 lines vs 674 Haganai scripts) — ignore it.
        let load_script_image = if generation == EngineGeneration::Gen2_0c {
            None
        } else {
            read_opt(&["loadscriptimage.csv.gz", "loadscriptimage.csv"])
                .map(LoadScriptImageTable::parse)
                .transpose()?
        };
        let item_list = read_opt(&["ItemList.csv.gz", "ItemList.csv"])
            .map(ItemListTable::parse)
            .transpose()?;
        let vl_flags = read_opt(&["vl_flg.txt.gz", "vl_flg.txt"])
            .map(VlFlagTable::parse)
            .transpose()?;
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
        )
    };

    // Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) stores speaker names, items, hint mails,
    // pamphlet phase schedules, and collectible stamps inside `RES.DAT/main_resource.dat/...`.
    let mut hint_mails = Vec::new();
    let mut pamphlet_phases = Vec::new();
    let mut stamps = Vec::new();
    let mut map_settings: Option<HaganaiMapSettings> = None;
    let mut map_csvs: BTreeMap<String, HaganaiMapCsv> = BTreeMap::new();

    if let Some(map) = vfs.seekmap().cloned() {
        let mut chara_csv_entry = None;
        let mut item_csv_entry = None;
        let mut hint_csv_entry = None;
        let mut stamp_csv_entry = None;
        let mut pamphlet_entries: Vec<(String, SeekmapEntry)> = Vec::new();
        let mut map_settings_entry = None;
        let mut map_csv_entries: Vec<(String, SeekmapEntry)> = Vec::new();

        for entry in map.leaf_entries() {
            let low = entry.name.to_ascii_lowercase();
            let path_low = entry.path.to_ascii_lowercase();
            if low == "charactersname.csv" {
                chara_csv_entry = Some(entry.clone());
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
                if let Some(num_str) = low
                    .strip_prefix("map")
                    .and_then(|s| s.strip_suffix(".csv"))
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

/// Resolves every script in `script_list` against either Gen 1.0 loose `data/script/s_*.dat`
/// files or Gen 1.1–2.1 seekmap `.obj(.gz)` + companion voicepack entries.
pub fn resolve_disc_scripts(
    vfs: &MountedVfs,
    script_list: &ScriptList,
) -> Result<Vec<ResolvedScriptEntry>> {
    if vfs.features().is_loose_filesystem {
        let mut by_stem: HashMap<String, (String, u64)> = HashMap::new();
        for f in vfs.umd().list_files() {
            let low = f.path.to_ascii_lowercase();
            if let Some(rel) = low.strip_prefix("psp_game/usrdir/data/script/") {
                if let Some(stem) = rel.strip_suffix(".dat") {
                    let usrdir_rel = f
                        .path
                        .get("PSP_GAME/USRDIR/".len()..)
                        .unwrap_or(&f.path)
                        .to_string();
                    by_stem.insert(stem.to_string(), (usrdir_rel, f.size));
                }
            }
        }

        let mut resolved = Vec::with_capacity(script_list.entries.len());
        for s in &script_list.entries {
            let key = s.stem.to_ascii_lowercase();
            let (rel_path, size) = by_stem
                .get(&key)
                .cloned()
                .unwrap_or_else(|| (format!("data/script/{}", s.raw_name), 0));
            let synthetic_entry = SeekmapEntry {
                depth: 1,
                name: s.raw_name.clone(),
                path: rel_path.clone(),
                offset: 0,
                size,
                crc32: 0,
                child_count: None,
            };
            resolved.push(ResolvedScriptEntry {
                script_id: s.script_id,
                stem: s.stem.clone(),
                obj_entry: synthetic_entry,
                voicepack_entry: None,
                loose_umd_path: Some(rel_path),
            });
        }
        return Ok(resolved);
    }

    let map = vfs
        .seekmap()
        .ok_or_else(|| EngineError::Vfs(ogw_vfs::VfsError::NotFound("seekmap".into())))?;

    // Index all `.obj.gz` leaf entries by normalized stem and all sibling companion voicepacks by parent dir.
    let mut obj_by_stem: HashMap<String, SeekmapEntry> = HashMap::new();
    let mut vp_by_parent: HashMap<String, SeekmapEntry> = HashMap::new();

    for entry in map.leaf_entries() {
        let low = entry.name.to_ascii_lowercase();
        let parent = entry
            .path
            .rsplit_once('/')
            .map(|(p, _)| p.to_ascii_lowercase())
            .unwrap_or_default();

        if low.ends_with(".obj.gz") || low.ends_with(".obj") {
            let mut stem = low
                .strip_suffix(".obj.gz")
                .or_else(|| low.strip_suffix(".obj"))
                .unwrap_or(&low)
                .to_string();
            if let Some(stripped) = stem.strip_prefix("000script") {
                stem = stripped.to_string();
            }
            obj_by_stem.insert(stem, entry.clone());
        } else if low == "001voicepack.gz"
            || low == "001voicepack"
            || (low.ends_with(".dat.gz") && parent.contains("script"))
        {
            vp_by_parent.insert(parent, entry.clone());
        }
    }

    let mut resolved = Vec::with_capacity(script_list.entries.len());
    for s in &script_list.entries {
        let key = s.stem.to_ascii_lowercase();
        let obj_entry = obj_by_stem
            .get(&key)
            .or_else(|| obj_by_stem.get(key.trim_start_matches('_')))
            .cloned()
            .ok_or_else(|| {
                EngineError::Vfs(ogw_vfs::VfsError::NotFound(format!(
                    "script .obj.gz for {} (script_id={})",
                    s.stem, s.script_id
                )))
            })?;

        let parent = obj_entry
            .path
            .rsplit_once('/')
            .map(|(p, _)| p.to_ascii_lowercase())
            .unwrap_or_default();
        let voicepack_entry = vp_by_parent.get(&parent).cloned();

        resolved.push(ResolvedScriptEntry {
            script_id: s.script_id,
            stem: s.stem.clone(),
            obj_entry,
            voicepack_entry,
            loose_umd_path: None,
        });
    }

    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ogw_script::build_synthetic_obj;
    use ogw_vfs::{build_synthetic_gpda, crc32_mpeg2};

    fn utf16_prefixed(s: &str) -> Vec<u8> {
        let units: Vec<u16> = s.encode_utf16().collect();
        let mut out = Vec::with_capacity(4 + units.len() * 2);
        out.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in units {
            out.extend_from_slice(&u.to_le_bytes());
        }
        out
    }

    #[test]
    fn opens_synthetic_umd_and_runs_headless_smoke_test() {
        let unique = format!(
            "ogw_engine_script_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let root = std::env::temp_dir().join(unique);
        std::fs::create_dir_all(root.join("PSP_GAME/USRDIR")).unwrap();
        std::fs::create_dir_all(root.join("PSP_GAME/INSDIR")).unwrap();
        std::fs::write(
            root.join("UMD_DATA.BIN"),
            b"NPJH-50568|0000000000000000|0001|G             |",
        )
        .unwrap();

        // Build synthetic envpsp.dat (Gen 2.1)
        let mut env = Vec::new();
        env.extend_from_slice(&1u16.to_le_bytes());
        env.extend_from_slice(&[1u8, 0u8]);
        for s in ["ULJS00358", "Prev", "Save", "Detail"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&5u32.to_le_bytes());
        for s in [
            "NPJH50568",
            "NPJH50569",
            "NPJH50568",
            "Test Disc 1",
            "Save",
            "Detail",
        ] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        env.extend_from_slice(&7u32.to_le_bytes());
        for s in ["Msg1", "Msg2", "Msg3"] {
            env.extend_from_slice(&utf16_prefixed(s));
        }
        std::fs::write(root.join("PSP_GAME/USRDIR/envpsp.dat"), &env).unwrap();

        // Build synthetic AASTARTPOINT.obj (2 insns: MSG + RETURN) and 001voicepack
        let mut msg = vec![0u8];
        msg.extend_from_slice(&0i16.to_le_bytes());
        msg.extend_from_slice(&(-1i16).to_le_bytes());
        msg.extend_from_slice(&utf16_prefixed("テスト《漢字：かんじ》"));
        let obj_bytes = build_synthetic_obj("2012/01/01 00:00:00", &[(100, &msg), (705, &[0; 4])]);
        let vp_bytes = build_synthetic_gpda(&[("TEST_0000.wav.vol", b"500,0110")]);

        // Place in INSDIR/RES.DAT at offsets 2048 and 4096
        let mut archive = vec![0u8; 8192];
        archive[2048..2048 + obj_bytes.len()].copy_from_slice(&obj_bytes);
        archive[4096..4096 + vp_bytes.len()].copy_from_slice(&vp_bytes);
        std::fs::write(root.join("PSP_GAME/INSDIR/RES.DAT"), &archive).unwrap();

        let sm_text = format!(
            "res.dat 0 8192 0 0 1 \r\n\
             \tscript 2048 6144 0 0 1 \r\n\
             \t\tAASTARTPOINT 2048 6144 0 0 1 \r\n\
             \t\t\t000 2048 6144 0 0 2 \r\n\
             \t\t\t\t000scriptAASTARTPOINT.obj.gz 2048 {} {} \r\n\
             \t\t\t\t001voicepack.gz 4096 {} {} \r\n",
            obj_bytes.len(),
            crc32_mpeg2(&obj_bytes),
            vp_bytes.len(),
            crc32_mpeg2(&vp_bytes)
        );
        let sm_gpda = build_synthetic_gpda(&[("res.map.gz", sm_text.as_bytes())]);

        let text_gpda = build_synthetic_gpda(&[
            ("scriptname.txt", b"AASTARTPOINT.txt\r\n"),
            ("selist.txt", b"SE000.hca\r\n"),
            ("loadscriptimage.csv", b"AASTARTPOINT.txt,0,0,0,1\r\n"),
        ]);

        let mut z1 = Vec::new();
        z1.extend_from_slice(&1u32.to_le_bytes());
        z1.extend_from_slice(&2u32.to_le_bytes());
        let z2 = 0u32.to_le_bytes().to_vec();
        let mut z3 = Vec::new();
        z3.extend_from_slice(&1u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        z3.extend_from_slice(&0u32.to_le_bytes());
        let script_gpda =
            build_synthetic_gpda(&[("zz1.tmp", &z1), ("zz2.tmp", &z2), ("zz3.tmp", &z3)]);

        let first_dat = build_synthetic_gpda(&[
            ("seekmap", &sm_gpda),
            ("text", &text_gpda),
            ("script", &script_gpda),
        ]);
        std::fs::write(root.join("PSP_GAME/USRDIR/first.dat"), &first_dat).unwrap();

        // Mount and verify end-to-end
        // Note: synthetic UMD has no .awb file, so generation auto-detects as Unknown;
        // add a dummy empty .awb so EngineGeneration::Gen2_1 is auto-detected.
        std::fs::write(root.join("PSP_GAME/USRDIR/bgm.awb"), b"AFS2").unwrap();

        let mut vfs = MountedVfs::open(&root).unwrap();
        assert_eq!(vfs.features().generation, EngineGeneration::Gen2_1);

        let mut host = VfsScriptHost::open(&mut vfs).unwrap();
        assert_eq!(
            host.tables().envpsp.as_ref().unwrap().active_disc_id(),
            "NPJH50568"
        );
        assert_eq!(host.resolved_scripts().len(), 1);

        let vp = host.parse_voicepack(0).unwrap().unwrap();
        assert_eq!(vp.len(), 1);
        assert_eq!(vp.entries[0].duration_ms, 500);

        let report = host.run_headless_smoke_test(16).unwrap();
        assert!(report.save_state_roundtrip_ok);
        assert_eq!(report.dialogues_seen, 1);
        assert_eq!(report.read_messages_recorded, 1);
        assert_eq!(report.final_yield, "Halted");

        let _ = std::fs::remove_dir_all(&root);
    }
}
