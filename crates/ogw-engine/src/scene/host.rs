use super::haganai_speaker_name;
use super::toaru_speaker_name;
use super::MpTopicPresentation;
use super::SceneHost;
use super::SceneState;
use crate::assets::ResolvedAudioHeader;
use crate::assets::ResolvedAudioTrack;
use crate::assets::ResolvedGimAsset;
use crate::assets::SceneAssetResolver;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::diagnostics::DiagnosticConfig;
use crate::diagnostics::DiagnosticSeverity as Severity;
use crate::diagnostics::RuntimeDiagnostics;
use crate::fingerprint::EngineError;
use crate::fingerprint::Result;
use crate::save::InventoryItem;
use crate::script_host::gen3_speaker_name;
use crate::script_host::load_disc_text_tables;
use crate::script_host::ookami_speaker_name;
use crate::script_host::resolve_disc_scripts;
use crate::script_host::DiscTextTables;
use crate::script_host::ResolvedScriptEntry;
use ogw_gfx::ColorFilterKind;
use ogw_gfx::DecodedGim;
use ogw_script::AnoMesTable;
use ogw_script::AnoScript;
use ogw_script::DialogueLine;
use ogw_script::IrOp;
use ogw_script::IrScript;
use ogw_script::LayerSlot;
use ogw_script::ObjScript;
use ogw_script::ObjV1Script;
use ogw_script::ScriptError;
use ogw_script::SsbScript;
use ogw_script::VoicePack;
use ogw_script::VoicePackEntry;
use ogw_script::Zz1Table;
use ogw_script::Zz2Table;
use ogw_script::Zz3Table;
use ogw_vfs::maybe_gunzip;
use ogw_vfs::EngineGeneration;
use ogw_vfs::GpdaArchive;
use ogw_vfs::MountedVfs;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

impl SceneHost {
    pub(super) fn resolution_error(&mut self, category: Category, message: String) {
        self.diagnostics
            .resolution_error(&mut self.state.stats, category, message);
    }

    pub(super) fn missing(&mut self, category: Category, message: String) {
        self.diagnostics
            .emit(Severity::Warn, category, "missing_asset", message);
    }

    pub(super) fn resolved<T>(
        &mut self,
        category: Category,
        label: std::fmt::Arguments<'_>,
        result: Result<Option<T>>,
    ) -> Option<T> {
        match result {
            Ok(Some(value)) => return Some(value),
            Ok(None) => self.missing(category, format!("{label} not found")),
            Err(err) => self.resolution_error(category, format!("{label}: {err}")),
        }
        None
    }

    pub(super) fn check_anomalies(&mut self) {
        self.diagnostics.check_scene_anomalies_for_generation(
            &self.state,
            &self.state.stats,
            Some(self.generation),
        );
    }

    /// Opens a `SceneHost` over an owned `MountedVfs`.
    pub fn open(vfs: MountedVfs) -> Result<Self> {
        Self::open_with_diagnostics(vfs, DiagnosticConfig::from_env())
    }

    pub fn open_with_diagnostics(mut vfs: MountedVfs, config: DiagnosticConfig) -> Result<Self> {
        let generation = vfs.features().generation;
        let is_non_gpda = vfs.features().is_loose_filesystem
            || matches!(
                generation,
                EngineGeneration::CpkAno | EngineGeneration::CpkSsb
            );
        let disc_id = vfs.disc_id().unwrap_or("UNKNOWN").to_string();
        let tables = load_disc_text_tables(&mut vfs)?;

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

        let resolved_scripts = resolve_disc_scripts(&vfs, &tables.script_list)?;
        let assets = SceneAssetResolver::index(&vfs);

        Ok(Self {
            vfs,
            generation,
            disc_id,
            tables,
            zz1,
            zz2,
            zz3,
            resolved_scripts,
            assets,
            ir_cache: HashMap::new(),
            voicepack_cache: HashMap::new(),
            voiced_ordinals: HashMap::new(),
            current_script_stem: None,
            pending_mp_blink: None,
            pending_mp_camera: None,
            pending_mp_sway: None,
            pending_mp_topic_yield: false,
            pending_sos_btd_menu: None,
            pending_loose_voice_lip_sync: None,
            pending_loose_voice_name: None,
            pending_document_yield: false,
            pending_wait_ms: None,
            pending_gen3_route_ui: None,
            active_gen3_route_ui_var: None,
            pending_local_writes: Vec::new(),
            pending_gen11_clock_end: false,
            gen11_clock_tried: HashMap::new(),
            toradora_disabled_events: std::collections::HashSet::new(),
            toradora_spawn_override: None,
            pending_toradora_map_commit: false,
            gen10_parent_index: None,
            state: SceneState::default(),
            verify_audio_headers: false,
            diagnostics: RuntimeDiagnostics::new(config),
        })
    }

    pub fn vfs(&self) -> &MountedVfs {
        &self.vfs
    }

    /// Pushes a loose-file mod / translation override directory onto the active VFS and clears
    /// cached scripts so translation overrides take effect immediately.
    pub fn push_override_dir(&mut self, dir: PathBuf) {
        self.vfs.push_override_dir(dir);
        self.ir_cache.clear();
    }

    /// Enables or disables loose `.png` override aliasing on the mounted VFS.
    /// Clears decoded texture caches when the setting changes.
    pub fn set_allow_png_overrides(&mut self, allow: bool) {
        if self.vfs.allow_png_overrides() != allow {
            self.vfs.set_allow_png_overrides(allow);
            self.assets.clear_texture_caches();
        }
    }

    pub fn vfs_mut(&mut self) -> &mut MountedVfs {
        &mut self.vfs
    }

    pub fn generation(&self) -> EngineGeneration {
        self.generation
    }

    pub fn disc_id(&self) -> &str {
        &self.disc_id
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

    /// Resolve compact trace entries lazily, only for a visible inspector or explicit dump.
    pub(crate) fn expand_trace(&self, entry: &crate::VmTraceEntry) -> crate::VmTraceEntry {
        let mut expanded = entry.clone();
        if expanded.ir.is_none() {
            if let Some(insn) = self
                .ir_cache
                .get(&entry.script_id)
                .and_then(|s| s.instructions.get(entry.pc))
            {
                if entry.opcode == Some(insn.opcode) {
                    expanded.ir = Some(format!("{:?}", insn.op));
                }
            }
        }
        expanded
    }

    pub fn resolved_scripts(&self) -> &[ResolvedScriptEntry] {
        &self.resolved_scripts
    }

    pub fn assets(&self) -> &SceneAssetResolver {
        &self.assets
    }

    pub fn assets_mut(&mut self) -> &mut SceneAssetResolver {
        &mut self.assets
    }

    pub(crate) fn vfs_and_assets_mut(&mut self) -> (&mut MountedVfs, &mut SceneAssetResolver) {
        (&mut self.vfs, &mut self.assets)
    }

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

    /// Resolves a script stem tolerating optional leading `_` (e.g. `"0011koh0"` -> `"_0011KOH0"`).
    pub fn find_script_flexible(&self, stem: &str) -> Option<usize> {
        let trimmed = stem.trim();
        if trimmed.is_empty() {
            return None;
        }
        self.find_script(trimmed)
            .or_else(|| self.find_script(&format!("_{trimmed}")))
            .or_else(|| trimmed.strip_prefix('_').and_then(|s| self.find_script(s)))
            .map(|r| r.script_id)
    }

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

    /// Returns the first playable story script ID:
    /// - Gen 1.0 (*Yakusoku*): `s_0000ess0`
    /// - Gen 1.1b (*Ookami Kakushi*): `A_AA01A`
    /// - Gen 2.0b (*Tsuisou*): `A01_07AA0`
    /// - Gen 2.0c (*Haganai Portable*): `_0011ess0`
    /// - Gen 2.2 (*Henneko*): `A_K00_prologue`
    /// - `CpkAno` (*Anohana*): `ANO00_00_00_00`
    /// - `CpkSsb` (*Toaru Ensemble*): first non-debug script in `MapData.dat`
    /// - Gen 1.1 / 2.0 / 2.1: script `1` when script `0` is a debug jump menu `STARTPOINT`/`AASTARTPOINT`
    pub fn first_story_script_id(&self) -> usize {
        let entry = self.entry_script_id();
        if matches!(
            self.generation,
            EngineGeneration::Gen1_0
                | EngineGeneration::Gen1_1b
                | EngineGeneration::Gen2_0b
                | EngineGeneration::Gen2_0c
                | EngineGeneration::Gen2_2
                | EngineGeneration::CpkAno
                | EngineGeneration::CpkSsb
        ) {
            return entry;
        }
        if let Some(r) = self.resolved_scripts.get(entry) {
            let up = r.stem.to_ascii_uppercase();
            if matches!(up.as_str(), "STARTPOINT" | "AASTARTPOINT" | "_AASTARTPOINT")
                && self.resolved_scripts.len() > 1
            {
                return 1;
            }
        }
        entry
    }

    /// Parses the raw Gen 1.1–2.1 `.obj` bytecode for `script_id` (used by `FlowchartGraph` and CLI tools).
    pub fn parse_obj_public(&mut self, script_id: usize) -> Result<ObjScript> {
        self.parse_obj(script_id)
    }

    /// Parses a Gen 1.0 loose `OBJ\0` script (`data/script/s_*.dat`) for `script_id`.
    pub fn parse_obj_v1_public(&mut self, script_id: usize) -> Result<ObjV1Script> {
        self.parse_obj_v1(script_id)
    }

    /// Parses and returns an *Anohana* `AnoScript` + `AnoMesTable` pair from `SCRIPT.cpk`.
    pub fn parse_ano_public(&mut self, script_id: usize) -> Result<(AnoScript, AnoMesTable)> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds"
                )))
            })?;
        let Some(cpk) = self
            .assets
            .open_cached_cpk(&mut self.vfs, "PSP_GAME/USRDIR/SCRIPT.cpk")?
        else {
            return Err(EngineError::Vfs(ogw_vfs::VfsError::NotFound(
                "PSP_GAME/USRDIR/SCRIPT.cpk".to_string(),
            )));
        };
        let cmd_name = format!("{stem}_CMD.DAT");
        let mes_name = format!("{stem}_MES.DAT");
        let cmd_entry = cpk
            .find(&cmd_name)
            .cloned()
            .ok_or(EngineError::Vfs(ogw_vfs::VfsError::NotFound(cmd_name)))?;
        let cmd_raw = self.assets.read_cpk_entry_decompressed(
            &mut self.vfs,
            &cpk,
            "PSP_GAME/USRDIR/SCRIPT.cpk",
            &cmd_entry,
        )?;
        let ano = AnoScript::parse(&cmd_raw)?;
        let mes = if let Some(mes_entry) = cpk.find(&mes_name).cloned() {
            let mes_raw = self.assets.read_cpk_entry_decompressed(
                &mut self.vfs,
                &cpk,
                "PSP_GAME/USRDIR/SCRIPT.cpk",
                &mes_entry,
            )?;
            AnoMesTable::parse(&mes_raw)?
        } else {
            AnoMesTable {
                messages: Vec::new(),
            }
        };
        Ok((ano, mes))
    }

    /// Parses and returns a *Toaru Ensemble* `.ssb` script from `DATA.cpk`.
    pub fn parse_ssb_public(&mut self, script_id: usize) -> Result<SsbScript> {
        let stem = self
            .resolved_scripts
            .get(script_id)
            .map(|r| r.stem.clone())
            .ok_or_else(|| {
                EngineError::Script(ScriptError::VmError(format!(
                    "script_id {script_id} out of bounds"
                )))
            })?;
        let Some(cpk) = self
            .assets
            .open_cached_cpk(&mut self.vfs, "PSP_GAME/USRDIR/DATA.cpk")?
        else {
            return Err(EngineError::Vfs(ogw_vfs::VfsError::NotFound(
                "PSP_GAME/USRDIR/DATA.cpk".to_string(),
            )));
        };
        let ssb_name = format!("{stem}.ssb");
        let ssb_entry = cpk
            .find(&ssb_name)
            .cloned()
            .ok_or(EngineError::Vfs(ogw_vfs::VfsError::NotFound(ssb_name)))?;
        let ssb_raw = self.assets.read_cpk_entry_decompressed(
            &mut self.vfs,
            &cpk,
            "PSP_GAME/USRDIR/DATA.cpk",
            &ssb_entry,
        )?;
        Ok(SsbScript::parse(&ssb_raw)?)
    }

    /// Parses and lowers `script_id` to unified [`IrScript`] regardless of engine generation.
    pub fn parse_ir_public(&mut self, script_id: usize) -> Result<IrScript> {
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
            let (ano, mes) = self.parse_ano_public(script_id)?;
            let lookup_map: HashMap<String, usize> = self
                .resolved_scripts
                .iter()
                .map(|r| (r.stem.to_ascii_uppercase(), r.script_id))
                .collect();
            Ok(ano.to_ir(&mes, script_id, &stem, &|target: &str| {
                lookup_map.get(&target.to_ascii_uppercase()).copied()
            }))
        } else if self.generation == EngineGeneration::CpkSsb {
            let ssb = self.parse_ssb_public(script_id)?;
            Ok(ssb.to_ir(script_id, &stem))
        } else {
            let obj = self.parse_obj(script_id)?;
            Ok(IrScript::lower(&obj, Some(script_id), Some(stem)))
        }
    }

    /// Decodes a loose Gen 1.0 `.gim` texture by USRDIR path or stem.
    pub fn resolve_loose_gim_asset(&mut self, path_or_stem: &str) -> Option<ResolvedGimAsset> {
        self.assets
            .resolve_loose_gim(&mut self.vfs, path_or_stem)
            .ok()
            .flatten()
    }

    /// Decodes a named BGM track (Gen 1.0 loose `.adx`, `CpkAno` `BGM.acb`/`BGM.AWB`, or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_bgm(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkAno => self.assets.decode_ano_bgm(&mut self.vfs, path_or_stem),
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => self.assets.decode_loose_bgm(&mut self.vfs, path_or_stem),
        }
    }

    /// Decodes a named SE track (Gen 1.0 loose `.adx` or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_se(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => self.assets.decode_loose_se(&mut self.vfs, path_or_stem),
        }
    }

    /// Decodes a named voice clip (Gen 1.0 loose `.dat`/`.ahx`, `CpkAno` `VOICE.acb`/`VOICE.AWB`, or `CpkSsb` `STRM.cpk`).
    pub fn decode_named_voice(&mut self, path_or_stem: &str) -> Result<Option<ResolvedAudioTrack>> {
        match self.generation {
            EngineGeneration::CpkAno => self.assets.decode_ano_voice(&mut self.vfs, path_or_stem),
            EngineGeneration::CpkSsb => self
                .assets
                .decode_toaru_stream_audio(&mut self.vfs, path_or_stem),
            _ => Ok(self
                .assets
                .decode_loose_voice(&mut self.vfs, path_or_stem)?
                .map(|(track, _)| track)),
        }
    }

    /// Looks up the companion `VoicePackEntry` synced to `(script_id, insn_index)`.
    pub fn lookup_voicepack_entry(
        &self,
        script_id: usize,
        insn_index: usize,
    ) -> Option<VoicePackEntry> {
        let ordinal = *self.voiced_ordinals.get(&script_id)?.get(&insn_index)?;
        let pack = self.voicepack_cache.get(&script_id)?.as_ref()?;
        pack.entries.get(ordinal).cloned()
    }

    /// Resolves a speaker display name from inline prefix, generation-specific name tables, or `charaname.txt`.
    pub fn resolve_speaker_name(&self, speaker_id: i16, line: &DialogueLine) -> Option<String> {
        if let Some(ref name) = line.speaker_name {
            return Some(name.clone());
        }
        if self.generation == EngineGeneration::CpkAno {
            if let Some(ref name) = self.state.anohana.current_speaker_name {
                if !name.is_empty() {
                    return Some(name.clone());
                }
            }
        }
        if speaker_id >= 0 {
            if self.generation == EngineGeneration::Gen1_1b {
                if let Some(name) = ookami_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen2_0c {
                if let Some(name) = haganai_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen2_2 {
                if let Some(ref table) = self.tables.henneko_names {
                    if let Some(entry) = table
                        .entries
                        .iter()
                        .find(|e| e.id == speaker_id as u32)
                        .or_else(|| table.entries.get(speaker_id as usize))
                    {
                        if !entry.display_name.is_empty() {
                            return Some(entry.display_name.clone());
                        }
                    }
                }
            }
            if self.generation == EngineGeneration::CpkSsb {
                if let Some(name) = toaru_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if self.generation == EngineGeneration::Gen3_0 {
                if let Some(name) = self.state.gen3.slot_speaker_names.get(&(speaker_id as u16)) {
                    return Some(name.clone());
                }
                if let Some(name) = gen3_speaker_name(speaker_id) {
                    return Some(name.to_string());
                }
            }
            if let Some(ref charas) = self.tables.chara_names {
                if let Some(entry) = charas.entries.get(speaker_id as usize) {
                    return Some(entry.name.clone());
                }
            }
        }
        None
    }

    /// Loads a resident UI atlas from `first.dat/image_sharing` (e.g. `sg_megwin.gim`).
    pub fn load_ui_atlas(&mut self, name: &str) -> Result<Option<Arc<DecodedGim>>> {
        self.assets.load_ui_atlas(&mut self.vfs, name)
    }

    pub fn resolve_title_backdrop_asset(&mut self) -> Option<ResolvedGimAsset> {
        self.assets
            .resolve_title_backdrop(&mut self.vfs)
            .ok()
            .flatten()
    }

    pub fn resolve_title_logo_asset(&mut self) -> Option<ResolvedGimAsset> {
        self.assets.resolve_title_logo(&mut self.vfs).ok().flatten()
    }

    pub fn decode_ui_sfx_asset(
        &mut self,
        kind: crate::assets::UiSfxKind,
    ) -> Option<ogw_audio::DecodedAudio> {
        self.assets
            .decode_ui_sfx(&mut self.vfs, kind)
            .ok()
            .flatten()
    }

    pub fn build_gallery_catalog(&mut self) -> crate::gallery::GalleryCatalog {
        crate::gallery::GalleryCatalog::build(&mut self.vfs, &self.assets)
    }

    pub fn resolve_event_cg_asset(&mut self, image_id: i32) -> Option<ResolvedGimAsset> {
        let result = if matches!(
            self.generation,
            EngineGeneration::Gen2_0 | EngineGeneration::Gen2_0c | EngineGeneration::Gen2_1
        ) {
            // On Oreimo Portable, Haganai, and Oreimo Tsuzuku `EVENT_CG_*` renders `image_bg`
            // (flashback/overlay backgrounds); gallery CGs remain indexed directly into
            // `image_event` (via `CUTIN_SET` on Oreimo).
            self.assets.resolve_image_event_gim(&mut self.vfs, image_id)
        } else {
            self.assets
                .resolve_layer_gim(&mut self.vfs, LayerSlot::EventCg, image_id)
        };
        result.ok().flatten()
    }

    /// Oreimo Portable / Oreimo Tsuzuku render `EVENT_CG_SET`/`EVENT_CG_DIFF` (`OP 208`/`209`)
    /// flashback backgrounds (`image_bg`) desaturated with a warm tint; mirror that in the post pass.
    pub(super) fn sync_oreimo_flashback_filter(&mut self, duration_ms: u32) {
        if !matches!(
            self.generation,
            EngineGeneration::Gen2_0 | EngineGeneration::Gen2_1
        ) {
            return;
        }
        let flashback_active = [LayerSlot::EventCg, LayerSlot::EventCgDiff]
            .iter()
            .any(|slot| {
                self.state
                    .layers
                    .get(slot)
                    .is_some_and(|layer| layer.visible)
            });
        if flashback_active {
            if self.state.color_grading.kind != ColorFilterKind::Flashback
                || self.state.color_grading.target_strength <= 0.001
            {
                self.state.color_grading.set(
                    ColorFilterKind::Flashback,
                    1.0,
                    [1.0, 0.90, 0.75],
                    duration_ms,
                );
            }
        } else if self.state.color_grading.kind == ColorFilterKind::Flashback {
            self.state.color_grading.clear(0);
        }
    }

    pub fn decode_seekmap_gim_asset(&mut self, path: &str) -> Option<ResolvedGimAsset> {
        self.assets
            .decode_seekmap_gim_path(&mut self.vfs, path)
            .ok()
            .flatten()
    }

    /// Reads raw bytes for Gen 2.0c `main_resource.dat/main_resource_data.dat/flowmap.dat/map.dat`.
    pub fn read_haganai_flowmap_dat(&mut self) -> Option<Vec<u8>> {
        let entry = self
            .vfs
            .seekmap()?
            .leaf_entries()
            .find(|e| {
                let p = e.path.to_ascii_lowercase();
                p.contains("flowmap.dat/") && e.name.eq_ignore_ascii_case("map.dat")
            })
            .cloned()?;
        self.vfs.read_seekmap_entry(&entry).ok()
    }

    pub fn decode_seekmap_audio_asset(&mut self, path: &str) -> Option<ogw_audio::DecodedAudio> {
        self.assets
            .decode_seekmap_audio_path(&mut self.vfs, path)
            .ok()
            .flatten()
    }

    pub fn assemble_toradora_card_rig(
        &mut self,
        char_id: &str,
    ) -> Option<(
        ogw_motionportrait::MotionPortraitInstance,
        crate::assets::DecodedTextureMap,
    )> {
        let manifest = self.assets.card_manifest()?.clone();
        self.assets
            .assemble_3d_character_rig(&mut self.vfs, &manifest, char_id, 0, 0)
            .ok()
            .flatten()
    }

    pub fn resolve_fmot_asset(&mut self, stem: &str) -> Option<Arc<ogw_motionportrait::FmotClip>> {
        self.assets.resolve_fmot(&mut self.vfs, stem).ok().flatten()
    }

    pub fn resolve_fgeo2_asset(
        &mut self,
        stem: &str,
    ) -> Option<Arc<ogw_motionportrait::Fgeo2Geometry>> {
        self.assets
            .resolve_fgeo2(&mut self.vfs, stem)
            .ok()
            .flatten()
    }

    pub fn load_mp_bundle_by_name_asset(
        &mut self,
        bundle_name: &str,
    ) -> Option<(
        ogw_motionportrait::MpBundleAssets,
        crate::assets::DecodedTextureMap,
    )> {
        self.assets
            .resolve_mp_bundle_by_name(&mut self.vfs, bundle_name)
            .ok()
            .flatten()
    }

    pub(super) fn take_pending_mp_topic_yield(&mut self) -> bool {
        std::mem::take(&mut self.pending_mp_topic_yield)
    }

    pub(super) fn take_pending_sos_btd_menu(&mut self) -> Option<MpTopicPresentation> {
        self.pending_sos_btd_menu.take()
    }

    /// Clears all pending cross-step host handoff flags and transient Gen 1.1 clock caches.
    pub fn reset_pending_flags(&mut self) {
        self.pending_mp_blink = None;
        self.pending_mp_camera = None;
        self.pending_mp_sway = None;
        self.pending_mp_topic_yield = false;
        self.pending_sos_btd_menu = None;
        self.pending_loose_voice_lip_sync = None;
        self.pending_loose_voice_name = None;
        self.pending_document_yield = false;
        self.pending_wait_ms = None;
        self.pending_gen3_route_ui = None;
        self.active_gen3_route_ui_var = None;
        self.pending_local_writes.clear();
        self.pending_gen11_clock_end = false;
        self.gen11_clock_tried.clear();
        self.toradora_disabled_events.clear();
        self.toradora_spawn_override = None;
        self.pending_toradora_map_commit = false;
    }

    pub(super) fn take_pending_toradora_map_commit(&mut self) -> bool {
        std::mem::take(&mut self.pending_toradora_map_commit)
    }

    pub(super) fn take_pending_loose_voice_lip_sync(&mut self) -> Option<VoicePackEntry> {
        self.pending_loose_voice_lip_sync.take()
    }

    pub(super) fn take_pending_loose_voice_name(&mut self) -> Option<String> {
        self.pending_loose_voice_name.take()
    }

    pub(super) fn take_pending_document_yield(&mut self) -> bool {
        std::mem::take(&mut self.pending_document_yield)
    }

    pub(super) fn take_pending_wait_ms(&mut self) -> Option<u32> {
        self.pending_wait_ms.take()
    }

    pub(super) fn take_pending_local_writes(&mut self) -> Vec<(u32, i32)> {
        std::mem::take(&mut self.pending_local_writes)
    }

    pub(super) fn take_pending_gen11_clock_end(&mut self) -> bool {
        std::mem::take(&mut self.pending_gen11_clock_end)
    }

    /// Selects the next untried `L[125] == <rhs>` branch immediately after a Gen 1.1
    /// (`OP 1001`) room-search loop header, defaulting to `-1` when exhausted or absent.
    /// Verified across all 22 Toradora `OP 1001` sites (e.g. `_0010ESS0` PC 230 requires
    /// visiting both mandatory hotspots before the `-3` exit check succeeds).
    pub(super) fn next_gen11_clock_result(&mut self, script_id: usize, op_pc: usize) -> i32 {
        let mut candidates = Vec::new();
        if let Some(ir) = self.ir_cache.get(&script_id) {
            for insn in ir.instructions.iter().skip(op_pc + 1).take(16) {
                if let IrOp::CondGuard { clauses } = &insn.op {
                    for c in clauses {
                        if c.scope == ogw_script::VarScope::Local
                            && c.var_id == 125
                            && c.rhs_type == 2
                            && !candidates.contains(&c.rhs_value)
                        {
                            candidates.push(c.rhs_value);
                        }
                    }
                }
            }
        }
        let tried = self
            .gen11_clock_tried
            .entry((script_id, op_pc))
            .or_default();
        let next = candidates
            .into_iter()
            .find(|v| !tried.contains(v))
            .unwrap_or(-1);
        if !tried.contains(&next) {
            tried.push(next);
        }
        next
    }

    pub(super) fn update_location_from_bg_path(&mut self, asset_path: &str) {
        let Some(ref places) = self.tables.place_names else {
            return;
        };
        let fname = asset_path.rsplit('/').next().unwrap_or(asset_path);
        let stem = fname
            .strip_suffix(".gim.gz")
            .or_else(|| fname.strip_suffix(".GIM.GZ"))
            .or_else(|| fname.strip_suffix(".gim"))
            .or_else(|| fname.strip_suffix(".GIM"))
            .unwrap_or(fname);
        if let Some(entry) = places
            .entries
            .iter()
            .find(|p| p.bg_id.eq_ignore_ascii_case(stem))
        {
            self.state.location_bg_id = Some(entry.bg_id.clone());
            self.state.location_name = Some(entry.name.clone());
        }
    }

    pub(super) fn set_location_by_place_index(&mut self, place_idx: i32) {
        if place_idx < 0 {
            self.state.location_bg_id = None;
            self.state.location_name = None;
            return;
        }
        if let Some(ref places) = self.tables.place_names {
            if let Some(entry) = places.entries.get(place_idx as usize) {
                self.state.location_bg_id = Some(entry.bg_id.clone());
                self.state.location_name = Some(entry.name.clone());
            }
        }
    }

    pub(super) fn record_toradora_item_event(&mut self, tag: &str) {
        let trimmed = tag.trim();
        let digits: String = trimmed
            .rsplit('_')
            .next()
            .unwrap_or(trimmed)
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect();
        let Ok(item_id) = digits.parse::<usize>() else {
            return;
        };
        if self.state.inventory.iter().any(|i| i.item_id == item_id) {
            return;
        }
        let (name, description) = self
            .tables
            .item_list
            .as_ref()
            .and_then(|tbl| tbl.entries.get(item_id))
            .map(|e| (e.name.clone(), e.description.clone()))
            .unwrap_or_else(|| (trimmed.to_string(), String::new()));

        self.state.banner_text = Some(format!("アイテム入手: {name}"));
        self.state.banner_remaining_secs = 3.5;
        self.state.inventory.push(InventoryItem {
            item_id,
            tag: trimmed.to_string(),
            name,
            description,
        });
    }

    pub fn decode_bgm(&self, channel: u8, track_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        self.assets.decode_bgm(&self.vfs, channel, track_id)
    }

    pub fn decode_se(&mut self, se_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        let se_list = self.tables.se_list.as_ref();
        if self.generation == EngineGeneration::Gen3_0 {
            let stem = self.current_script_stem.as_deref();
            return self
                .assets
                .decode_gen3_se(&mut self.vfs, stem, se_id, se_list);
        }
        self.assets.decode_se(&mut self.vfs, se_id, se_list)
    }

    pub fn decode_voice(&self, voice_id: u32) -> Result<Option<ResolvedAudioTrack>> {
        self.assets.decode_voice(&self.vfs, voice_id)
    }

    pub fn inspect_bgm_header(
        &self,
        channel: u8,
        track_id: u32,
    ) -> Result<Option<ResolvedAudioHeader>> {
        self.assets.inspect_bgm_header(&self.vfs, channel, track_id)
    }

    pub fn inspect_se_header(&mut self, se_id: u32) -> Result<Option<ResolvedAudioHeader>> {
        let se_list = self.tables.se_list.as_ref();
        if self.generation == EngineGeneration::Gen3_0 {
            let stem = self.current_script_stem.as_deref();
            return self
                .assets
                .inspect_gen3_se_header(&mut self.vfs, stem, se_id, se_list);
        }
        self.assets.inspect_se_header(&mut self.vfs, se_id, se_list)
    }

    pub fn inspect_voice_header(&self, voice_id: u32) -> Result<Option<ResolvedAudioHeader>> {
        self.assets.inspect_voice_header(&self.vfs, voice_id)
    }

    pub(super) fn parse_obj(&mut self, script_id: usize) -> Result<ObjScript> {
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

    pub(super) fn parse_obj_v1(&mut self, script_id: usize) -> Result<ObjV1Script> {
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

    pub(super) fn parse_voicepack(&mut self, script_id: usize) -> Result<Option<VoicePack>> {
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
}
