use std::collections::HashMap;

use ogw_script::{
    CharaNameTable, DialogueLine, EnvPspConfig, FlistDir, IrScript, ItemListTable, LayerImageCmd,
    LoadScriptImageTable, ObjScript, PlaceNameTable, PortraitOp, ScriptError, ScriptList, ScriptVm,
    SeList, Utf16Table, Utf8Table, VmHost, VmYield, VoicePack, Zz1Table, Zz2Table, Zz3Table,
};
use ogw_vfs::{EngineGeneration, MountedVfs, SeekmapEntry};

use crate::fingerprint::{EngineError, Result};

/// Parsed disc-level environment config and `first.dat/text/*` metadata tables.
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
}

/// Resolved seekmap entries for a single scenario script and its companion voicepack.
#[derive(Debug, Clone)]
pub struct ResolvedScriptEntry {
    pub script_id: usize,
    pub stem: String,
    pub obj_entry: SeekmapEntry,
    pub voicepack_entry: Option<SeekmapEntry>,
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
/// Gen 1.1 / 2.0 / 2.1, and act as a `VmHost` for headless or graphical execution.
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
    /// `first.dat/text/*`, `zz1/2/3.tmp`, and resolving every `.obj.gz` + companion voicepack.
    pub fn open(vfs: &'a mut MountedVfs) -> Result<Self> {
        let generation = vfs.features().generation;
        let tables = load_disc_text_tables(vfs)?;

        let (zz1, zz2, zz3) = {
            let first = vfs.first_dat()?;
            let script_gpda = first.open_nested("script")?;
            let z1 = Zz1Table::parse(script_gpda.read_raw("zz1.tmp")?)?;
            let z2 = Zz2Table::parse(script_gpda.read_raw("zz2.tmp")?)?;
            let z3 = Zz3Table::parse(script_gpda.read_raw("zz3.tmp")?)?;
            (z1, z2, z3)
        };

        let resolved_scripts = resolve_all_scripts(vfs, &tables.script_list)?;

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
        let entry = self.tables.script_list.find(query)?;
        self.resolved_scripts.get(entry.script_id)
    }

    /// Reads and parses the `.obj` bytecode for `script_id`.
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

    /// Finds the disc's entry-point script (`STARTPOINT`, `AASTARTPOINT`, or `_AASTARTPOINT`,
    /// falling back to `script_id == 0`).
    pub fn entry_script_id(&self) -> usize {
        for candidate in ["STARTPOINT", "AASTARTPOINT", "_AASTARTPOINT"] {
            if let Some(found) = self.tables.script_list.find(candidate) {
                return found.script_id;
            }
        }
        0
    }

    /// Runs a deterministic headless dry-run smoke test starting from `STARTPOINT` / `AASTARTPOINT`,
    /// verifying IR execution, save-state serialization/restore, and transitioning into the first
    /// scenario script (`script_id == 1`) if the entry script is a debug jump menu.
    pub fn run_headless_smoke_test(&mut self, max_yields: usize) -> Result<SmokeRunReport> {
        let start_id = self.entry_script_id();
        let start_name = self
            .resolved_scripts
            .get(start_id)
            .map(|r| r.stem.clone())
            .unwrap_or_else(|| format!("#{start_id}"));

        let zz2 = self.zz2.clone();
        let zz3 = self.zz3.clone();
        let mut vm = ScriptVm::new(Some(&zz2), Some(&zz3));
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
                    // Test save-state JSON serialization + restore mid-execution.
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
                VmYield::OisTsukkomi { .. } => {
                    choices_seen += 1;
                    final_yield = "OisTsukkomi".into();
                    vm.resolve_tsukkomi(true)?;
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

        // Also smoke-step script #1 (first narrative scenario, e.g. `_0000ESS1` / `AKYO_0000A`)
        // to confirm real `zz3.tmp` dialogue read-text tracking works end-to-end.
        if self.resolved_scripts.len() > 1 {
            vm.start_script(self, 1)?;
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
                    VmYield::OisChoice { .. } => {
                        vm.choose(0)?;
                    }
                    VmYield::OisTsukkomi { .. } => {
                        vm.resolve_tsukkomi(true)?;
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
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds (count={})",
                    self.resolved_scripts.len()
                ))
            })?;
        let obj = self.parse_obj(script_id).map_err(|e| match e {
            EngineError::Script(se) => se,
            EngineError::Vfs(ve) => ScriptError::Vfs(ve),
            other => ScriptError::VmError(other.to_string()),
        })?;
        let ir = IrScript::lower(&obj, Some(script_id), Some(stem));
        self.ir_cache.insert(script_id, ir.clone());
        if !self.scripts_loaded.contains(&script_id) {
            self.scripts_loaded.push(script_id);
        }
        Ok(ir)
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

/// Parses all environment configs and `first.dat/text/*` tables present on the mounted UMD.
pub fn load_disc_text_tables(vfs: &mut MountedVfs) -> Result<DiscTextTables> {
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

    // Prefer `scriptname.txt(.gz)` (exact `.obj` stems including leading underscores like `_0000ESS1`)
    // and fall back to `scriptlist.txt.gz`.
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
    let load_script_image = read_opt(&["loadscriptimage.csv.gz", "loadscriptimage.csv"])
        .map(LoadScriptImageTable::parse)
        .transpose()?;
    let item_list = read_opt(&["ItemList.csv.gz", "ItemList.csv"])
        .map(ItemListTable::parse)
        .transpose()?;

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
    })
}

fn resolve_all_scripts(
    vfs: &MountedVfs,
    script_list: &ScriptList,
) -> Result<Vec<ResolvedScriptEntry>> {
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
