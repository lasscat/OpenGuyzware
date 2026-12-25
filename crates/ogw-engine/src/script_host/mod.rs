mod resolve;
mod smoke;
mod tables;
#[cfg(test)]
mod tests;

use std::collections::HashMap;

use ogw_script::{
    AnoMesTable, AnoScript, DialogueLine, IrScript, LayerImageCmd, ObjScript, ObjV1Script,
    PortraitOp, ScriptError, SsbScript, VmHost, VoicePack, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{maybe_gunzip, CpkArchive, EngineGeneration, GpdaArchive, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

pub use resolve::resolve_disc_scripts;
pub use tables::{
    load_disc_text_tables, parse_tsuisou_charaname_csv, parse_tsuisou_hintmail_csv,
    parse_tsuisou_itemlist_csv, parse_tsuisou_pamphlet_csv, parse_tsuisou_stamp_csv,
    DiscTextTables, TsuisouHintMail, TsuisouPhaseSlot, TsuisouPhaseTable, TsuisouStampEntry,
};

/// Maps *Ookami Kakushi* (`ULJM-05413`, Gen 1.1b) `OP 100::speaker_id` (`0..=68`)
/// to its canonical Japanese character name following `image_charactor.dat` alphabetical order
/// (`AN`, `FU`, `HI`, `IS`, `JI`, `KA`, `KN`, `MA`, `MI`, `NE`, `OH`, `PA`, `SY`, `TU`, `ZO`).
pub fn ookami_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        0..=1 => Some("アン"),
        2..=3 => Some("ふみ"),
        4..=5 => Some("博士"),
        6..=13 => Some("五十鈴"),
        14 => Some("爺さん"),
        15..=27 => Some("香織"),
        28..=33 => Some("かなめ"),
        34..=41 => Some("マナ"),
        42 => Some("みゆき"),
        43..=56 => Some("眠"),
        57..=59 => Some("おやじ"),
        60 => Some("パパン"),
        61..=65 => Some("俊一郎"),
        66 => Some("つぐみ"),
        67..=68 => Some("臓"),
        _ => None,
    }
}

/// Maps Gen 3.0 (*Oreimo Happy End*, `BLJS-10238` / `NPJB-00412`) `OP 100::speaker_id`
/// main character IDs to their display names (with `OP 1008` `CH_<PREFIX>` fallback in `SceneHost`).
pub fn gen3_speaker_name(speaker_id: i16) -> Option<&'static str> {
    match speaker_id {
        0 => Some("京介"),
        1 => Some("桐乃"),
        2 => Some("黒猫"),
        3 => Some("あやせ"),
        4 => Some("加奈子"),
        5 => Some("麻奈実"),
        6 => Some("沙織"),
        7 => Some("赤城"),
        8 => Some("瀬菜"),
        9 => Some("珠希"),
        10 => Some("日向"),
        _ => None,
    }
}

/// Derives a clean Japanese speaker name from a Gen 3.0 `script_character.dat` entry name
/// (e.g. `"CH_KIR_..."` -> `"桐乃"`, `"CH_KUR_..."` -> `"黒猫"`).
pub fn gen3_speaker_name_from_asset(asset_name: &str) -> Option<&'static str> {
    let up = asset_name.to_ascii_uppercase();
    let stem = up.strip_prefix("CH_").unwrap_or(&up);
    let prefix = stem.split(['_', '.']).next().unwrap_or(stem);
    match prefix {
        "KYO" | "KYOUSUKE" => Some("京介"),
        "KIR" | "KIRINO" => Some("桐乃"),
        "KUR" | "KURONEKO" => Some("黒猫"),
        "AYA" | "AYASE" => Some("あやせ"),
        "KAN" | "KANAKO" => Some("加奈子"),
        "MAN" | "MANAMI" => Some("麻奈実"),
        "SAO" | "SAORI" => Some("沙織"),
        "AKA" | "AKAGI" => Some("赤城"),
        "SEN" | "SENA" => Some("瀬菜"),
        "TAM" | "TAMAKI" => Some("珠希"),
        "HIN" | "HINATA" => Some("日向"),
        "MER" | "MERURU" => Some("メルル"),
        "KOU" | "KOUHEI" => Some("コウヘイ"),
        "GEN" => Some("父"),
        "MOT" | "YOS" => Some("母"),
        _ => None,
    }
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
        let is_non_gpda = vfs.features().is_loose_filesystem
            || matches!(
                generation,
                EngineGeneration::CpkAno | EngineGeneration::CpkSsb
            );
        let tables = load_disc_text_tables(vfs)?;

        let (zz1, zz2, zz3) = if is_non_gpda {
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
            let z1 = Zz1Table::parse(&script_gpda.read_decompressed("zz1.tmp")?)?;
            let z2 = Zz2Table::parse(&script_gpda.read_decompressed("zz2.tmp")?)?;
            let z3 = Zz3Table::parse(&script_gpda.read_decompressed("zz3.tmp")?)?;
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

    /// Reads and parses the Gen 1.1–3.0 `.obj` bytecode for `script_id`.
    pub fn parse_obj(&mut self, script_id: usize) -> Result<ObjScript> {
        let (entry, stem) = {
            let r = self.resolved_scripts.get(script_id).ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                )))
            })?;
            (r.obj_entry.clone(), r.stem.clone())
        };
        let raw = self.vfs.read_seekmap_entry(&entry)?;
        let dec = maybe_gunzip(&raw)?;
        if GpdaArchive::is_gpda(&dec) {
            let gpda = GpdaArchive::parse(&dec)?;
            let want_gz = format!("{stem}.obj.gz");
            let want_obj = format!("{stem}.obj");
            let obj_idx = gpda
                .entries()
                .iter()
                .position(|e| {
                    e.name.eq_ignore_ascii_case(&want_gz)
                        || e.name.eq_ignore_ascii_case(&want_obj)
                        || e.name.to_ascii_lowercase().ends_with(".obj.gz")
                        || e.name.to_ascii_lowercase().ends_with(".obj")
                })
                .ok_or_else(|| {
                    EngineError::Vfs(ogw_vfs::VfsError::NotFound(format!(
                        "nested .obj inside {}",
                        entry.path
                    )))
                })?;
            let obj_bytes = maybe_gunzip(gpda.entry_bytes(obj_idx)?)?;
            return Ok(ObjScript::parse(&obj_bytes, self.generation)?);
        }
        Ok(ObjScript::parse(&dec, self.generation)?)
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
        } else if self.generation == EngineGeneration::CpkAno {
            let cpk_bytes = self.vfs.umd_mut().read_file("PSP_GAME/USRDIR/SCRIPT.cpk")?;
            let cpk = CpkArchive::parse(&cpk_bytes)?;
            let cmd_name = format!("{stem}_CMD.DAT");
            let mes_name = format!("{stem}_MES.DAT");
            let cmd_entry = cpk
                .find(&cmd_name)
                .ok_or_else(|| EngineError::Vfs(ogw_vfs::VfsError::NotFound(cmd_name.clone())))?;
            let cmd_raw = cpk.read_entry_decompressed(&cpk_bytes, cmd_entry)?;
            let ano = AnoScript::parse(&cmd_raw)?;
            let mes = if let Some(mes_entry) = cpk.find(&mes_name) {
                let mes_raw = cpk.read_entry_decompressed(&cpk_bytes, mes_entry)?;
                AnoMesTable::parse(&mes_raw)?
            } else {
                AnoMesTable {
                    messages: Vec::new(),
                }
            };
            let lookup_map: HashMap<String, usize> = self
                .resolved_scripts
                .iter()
                .map(|r| (r.stem.to_ascii_uppercase(), r.script_id))
                .collect();
            Ok(ano.to_ir(&mes, script_id, &stem, &|target: &str| {
                lookup_map.get(&target.to_ascii_uppercase()).copied()
            }))
        } else if self.generation == EngineGeneration::CpkSsb {
            let cpk_bytes = self.vfs.umd_mut().read_file("PSP_GAME/USRDIR/DATA.cpk")?;
            let cpk = CpkArchive::parse(&cpk_bytes)?;
            let ssb_name = format!("{stem}.ssb");
            let ssb_entry = cpk
                .find(&ssb_name)
                .ok_or_else(|| EngineError::Vfs(ogw_vfs::VfsError::NotFound(ssb_name.clone())))?;
            let ssb_raw = cpk.read_entry_decompressed(&cpk_bytes, ssb_entry)?;
            let ssb = SsbScript::parse(&ssb_raw)?;
            Ok(ssb.to_ir(script_id, &stem))
        } else {
            let obj = self.parse_obj(script_id)?;
            Ok(IrScript::lower(&obj, Some(script_id), Some(stem)))
        }
    }

    /// Reads and parses the companion voicepack (`<script>.dat.gz` or `001voicepack.gz`) for `script_id`.
    pub fn parse_voicepack(&mut self, script_id: usize) -> Result<Option<VoicePack>> {
        let (vp_entry, stem) = match self.resolved_scripts.get(script_id) {
            Some(r) => (r.voicepack_entry.clone(), r.stem.clone()),
            None => return Ok(None),
        };
        match vp_entry {
            Some(entry) => {
                let raw = self.vfs.read_seekmap_entry(&entry)?;
                if self.generation == EngineGeneration::Gen3_0 && GpdaArchive::is_gpda(&raw) {
                    if let Ok(gpda) = GpdaArchive::parse(&raw) {
                        let want_gz = format!("{stem}.dat.gz");
                        if let Some((idx, _)) =
                            gpda.entries()
                                .iter()
                                .enumerate()
                                .find(|(_, e)| e.name.eq_ignore_ascii_case(&want_gz))
                                .or_else(|| {
                                    gpda.entries().iter().enumerate().find(|(_, e)| {
                                        e.name.to_ascii_lowercase().ends_with(".dat.gz")
                                    })
                                })
                        {
                            let inner = gpda.entry_bytes(idx)?;
                            return Ok(Some(VoicePack::parse(inner)?));
                        }
                    }
                }
                Ok(Some(VoicePack::parse(&raw)?))
            }
            None => Ok(None),
        }
    }

    /// Finds the disc's entry-point script across Gen 1.0–2.2, `CpkAno`, and `CpkSsb`:
    /// - Gen 1.0 (*Yakusoku*): `s_0000ess0`
    /// - Gen 1.1b (*Ookami Kakushi*): `A_AA01A` (`sid=0`, skipping debug menu `StartPoint` `sid=175`)
    /// - Gen 2.0b (*Tsuisou*): `A01_07AA0` (skipping developer debug menus `A00_00AA0`/`A00_00AA1`)
    /// - Gen 2.0c (*Haganai Portable*): `_0011ess0` (skipping developer jump menu `_0000Index`)
    /// - Gen 2.2 (*Henneko*): `A_K00_prologue` (`sid=0`)
    /// - `CpkAno` (*Anohana*): `ANO00_00_00_00` (jumps straight to `ANO00_00_01_01`)
    /// - `CpkSsb` (*Toaru Ensemble*): first non-debug story script in `MapData.dat` (skipping `D1_0700_PAN`)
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
        if self.generation == EngineGeneration::Gen1_1b {
            if let Some(found) = self.tables.script_list.find("A_AA01A") {
                return found.script_id;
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
        if self.generation == EngineGeneration::Gen2_2 {
            if let Some(found) = self.tables.script_list.find("A_K00_prologue") {
                return found.script_id;
            }
            return 0;
        }
        if self.generation == EngineGeneration::Gen3_0 {
            for cand in ["APR_NONE0000", "BST_KIRI0000"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::CpkAno {
            for cand in ["ANO00_00_00_00", "ANO00_00_01_01"] {
                if let Some(found) = self.tables.script_list.find(cand) {
                    return found.script_id;
                }
            }
            return 0;
        }
        if self.generation == EngineGeneration::CpkSsb {
            if let Some(ref map) = self.tables.toaru_map_data {
                for e in &map.entries {
                    let stem = e
                        .ssb_name
                        .strip_suffix(".ssb")
                        .or_else(|| e.ssb_name.strip_suffix(".SSB"))
                        .unwrap_or(&e.ssb_name);
                    if stem.eq_ignore_ascii_case("D1_0700_PAN") {
                        continue;
                    }
                    if let Some(found) = self.tables.script_list.find(stem) {
                        return found.script_id;
                    }
                }
            }
            for r in &self.resolved_scripts {
                if !r.stem.eq_ignore_ascii_case("D1_0700_PAN") {
                    return r.script_id;
                }
            }
            return 0;
        }
        for candidate in ["STARTPOINT", "AASTARTPOINT", "_AASTARTPOINT"] {
            if let Some(found) = self.tables.script_list.find(candidate) {
                return found.script_id;
            }
        }
        0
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
