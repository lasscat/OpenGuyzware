use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_script::{DialogueLine, LayerSlot, VmState};
use ogw_vfs::format_disc_id;
use serde::{Deserialize, Serialize};

use crate::fingerprint::Result;
use crate::portrait::{SavedLive2dPortraitState, SavedMotionPortraitState, SavedPortraitState};
use crate::profile::canonical_series_save_id;
use crate::settings::UserSettings;

/// Single entry in the rolling dialogue backlog history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BacklogEntry {
    pub script_id: usize,
    pub insn_index: usize,
    pub speaker: Option<String>,
    pub line: DialogueLine,
    pub voice_id: i16,
}

/// Toradora town map pin recorded by `OP 1102` (`MAP_PIN`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TownMapPin {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// Toradora inventory item acquired via `OP 904` (`ITEM_EVENT`) backed by `ItemList.csv.gz`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InventoryItem {
    pub item_id: usize,
    pub tag: String,
    pub name: String,
    pub description: String,
}

/// Oreimo document popup category (`OP 1600` clue/chat vs `OP 1700` mail/BBS).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum OreimoDocumentKind {
    /// `OP 1600` (`OREIMO_CLUE_UI`): Deduction / chat log popup
    ClueChat,
    /// `OP 1700` (`OREIMO_MAIL_UI`): In-game email / BBS / blog viewer
    MailBbs,
}

/// Active Oreimo `OP 1600` / `OP 1700` document popup state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OreimoDocumentPopup {
    pub kind: OreimoDocumentKind,
    pub visible: bool,
    pub title: Option<String>,
    pub author: Option<String>,
    pub date: Option<String>,
    pub lines: Vec<String>,
}

/// Shared cross-disc **System Save** persisted separately from story save slots in `system.json`.
///
/// Stores global flags (`G[id]`), per-disc `zz2.tmp` visited choices, per-disc `zz3.tmp` read
/// messages, cleared endings, unlocked Event CGs, and unlocked BGM tracks so progress persists
/// seamlessly across Disc 1 ↔ Disc 2 hot-swaps (e.g. *Oreimo Tsuzuku* `NPJH-50568` ↔ `NPJH-50569`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemSave {
    pub schema_version: u32,
    pub series_id: String,
    /// Persistent global VM variables (`OP 0` scope=Global) shared across discs.
    #[serde(default)]
    pub global_vars: BTreeMap<u32, i32>,
    /// Per-disc `zz2.tmp` visited choices keyed by canonical `disc_id -> (choice_id -> option_indices)`.
    #[serde(default)]
    pub visited_choices_by_disc: BTreeMap<String, BTreeMap<usize, BTreeSet<usize>>>,
    /// Per-disc `zz3.tmp` read messages keyed by canonical `disc_id -> read_message_ids`.
    #[serde(default)]
    pub read_messages_by_disc: BTreeMap<String, BTreeSet<usize>>,
    /// Unlocked endings / cleared route identifiers.
    #[serde(default)]
    pub cleared_endings: BTreeSet<String>,
    /// Unlocked Event CG gallery keys (`<DISC_ID>:<image_id>` or asset path).
    #[serde(default)]
    pub unlocked_cgs: BTreeSet<String>,
    /// Unlocked BGM gallery keys (`<DISC_ID>:<track_id>`).
    #[serde(default)]
    pub unlocked_bgms: BTreeSet<String>,
    /// Per-disc visited route flowchart node IDs keyed by canonical `disc_id -> node_ids`.
    #[serde(default)]
    pub visited_flowchart_nodes_by_disc: BTreeMap<String, BTreeSet<String>>,
    /// Most recently played disc ID.
    #[serde(default)]
    pub last_disc_id: Option<String>,
    #[serde(default)]
    pub updated_at_unix: u64,
}

impl SystemSave {
    pub fn new(series_id: impl Into<String>) -> Self {
        Self {
            schema_version: 1,
            series_id: series_id.into(),
            updated_at_unix: SaveSnapshot::now_unix(),
            ..Default::default()
        }
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }

    /// Merges global variables and per-disc `zz2`/`zz3` progress from a live session
    /// without erasing progress recorded on other discs of the same multi-disc set.
    pub fn merge_disc_progress(
        &mut self,
        disc_id: &str,
        global_vars: &BTreeMap<u32, i32>,
        visited_choices: &BTreeMap<usize, BTreeSet<usize>>,
        read_messages: &BTreeSet<usize>,
    ) {
        let key = format_disc_id(disc_id);
        for (&k, &v) in global_vars {
            self.global_vars.insert(k, v);
        }
        let disc_choices = self.visited_choices_by_disc.entry(key.clone()).or_default();
        for (&choice_id, chosen) in visited_choices {
            disc_choices
                .entry(choice_id)
                .or_default()
                .extend(chosen.iter().copied());
        }
        self.read_messages_by_disc
            .entry(key.clone())
            .or_default()
            .extend(read_messages.iter().copied());
        self.last_disc_id = Some(key);
        self.schema_version = 1;
        self.updated_at_unix = SaveSnapshot::now_unix();
    }

    pub fn visited_choices_for_disc(&self, disc_id: &str) -> BTreeMap<usize, BTreeSet<usize>> {
        let key = format_disc_id(disc_id);
        self.visited_choices_by_disc
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn read_messages_for_disc(&self, disc_id: &str) -> BTreeSet<usize> {
        let key = format_disc_id(disc_id);
        self.read_messages_by_disc
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }

    pub fn merge_flowchart_nodes(&mut self, disc_id: &str, nodes: &BTreeSet<String>) {
        if nodes.is_empty() {
            return;
        }
        let key = format_disc_id(disc_id);
        self.visited_flowchart_nodes_by_disc
            .entry(key)
            .or_default()
            .extend(nodes.iter().cloned());
        self.updated_at_unix = SaveSnapshot::now_unix();
    }

    pub fn visited_flowchart_nodes_for_disc(&self, disc_id: &str) -> BTreeSet<String> {
        let key = format_disc_id(disc_id);
        self.visited_flowchart_nodes_by_disc
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }
}

/// Complete serializable story save-game snapshot persisted to JSON by `SaveManager`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SaveSnapshot {
    pub schema_version: u32,
    pub disc_id: String,
    pub script_name: String,
    pub chapter_title: Option<String>,
    pub last_speaker: Option<String>,
    pub last_dialogue: String,
    pub saved_at_unix: u64,
    pub vm_state: VmState,
    pub scene_layers: BTreeMap<LayerSlot, i32>,
    pub portraits: Vec<SavedPortraitState>,
    #[serde(default)]
    pub live2d_portraits: Vec<SavedLive2dPortraitState>,
    #[serde(default)]
    pub motion_portrait: Option<SavedMotionPortraitState>,
    pub portrait_tint: [f32; 3],
    pub backlog: Vec<BacklogEntry>,
    /// Toradora active town map location display name (`placename.txt.gz` / `OP 712`/`713`/`1102`).
    #[serde(default)]
    pub location_name: Option<String>,
    #[serde(default)]
    pub location_bg_id: Option<String>,
    /// Toradora calendar `(period, month, day)` (`OP 1004`).
    #[serde(default)]
    pub calendar_date: Option<(u8, u8, u8)>,
    #[serde(default)]
    pub map_pins: Vec<TownMapPin>,
    /// Toradora player inventory (`OP 904` + `ItemList.csv.gz`).
    #[serde(default)]
    pub inventory: Vec<InventoryItem>,
    /// Active Oreimo `OP 1600`/`1700` document popup state.
    #[serde(default)]
    pub document_popup: Option<OreimoDocumentPopup>,
}

impl SaveSnapshot {
    pub fn now_unix() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }

    pub fn to_json(&self) -> Result<String> {
        Ok(serde_json::to_string_pretty(self)?)
    }

    pub fn from_json(json: &str) -> Result<Self> {
        Ok(serde_json::from_str(json)?)
    }
}

/// Lightweight summary of a populated save slot for slot-picker UIs.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SaveSlotInfo {
    pub slot: usize,
    pub disc_id: String,
    pub script_name: String,
    pub chapter_title: Option<String>,
    pub last_speaker: Option<String>,
    pub last_dialogue: String,
    pub saved_at_unix: u64,
}

/// Manages per-slot JSON story saves and the shared cross-disc `system.json` System Save
/// in a local directory outside the repository.
#[derive(Debug, Clone)]
pub struct SaveManager {
    save_dir: PathBuf,
}

impl SaveManager {
    /// Creates a `SaveManager` storing save files under `save_dir`.
    pub fn new(save_dir: impl Into<PathBuf>) -> Self {
        Self {
            save_dir: save_dir.into(),
        }
    }

    /// Computes a clean platform-native local save directory outside the repository
    /// for `disc_id` (normalizing multi-disc titles such as `NPJH-50569` -> `NPJH-50568`
    /// so Disc 1 and Disc 2 automatically share `system.json` and save slots).
    pub fn default_for_disc(disc_id: &str) -> Self {
        let series_id = canonical_series_save_id(disc_id);
        Self::default_for_series(&series_id)
    }

    /// Computes the platform-native local save directory for a logical `series_id`.
    pub fn default_for_series(series_id: &str) -> Self {
        let safe_id: String = series_id
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect();
        let base = default_user_data_dir().join("OpenGuyzware").join("saves");
        Self::new(base.join(if safe_id.is_empty() {
            "unknown"
        } else {
            &safe_id
        }))
    }

    pub fn save_dir(&self) -> &Path {
        &self.save_dir
    }

    pub fn slot_path(&self, slot: usize) -> PathBuf {
        self.save_dir.join(format!("slot_{slot:02}.json"))
    }

    pub fn quicksave_path(&self) -> PathBuf {
        self.save_dir.join("quicksave.json")
    }

    pub fn system_save_path(&self) -> PathBuf {
        self.save_dir.join("system.json")
    }

    pub fn settings_path(&self) -> PathBuf {
        self.save_dir.join("settings.json")
    }

    /// Writes `UserSettings` to `settings.json` atomically.
    pub fn save_settings(&self, settings: &UserSettings) -> Result<PathBuf> {
        let path = self.settings_path();
        write_string_atomic(&path, &settings.to_json()?)?;
        Ok(path)
    }

    /// Loads `UserSettings` from `settings.json`, returning `None` if not yet created.
    pub fn load_settings(&self) -> Result<Option<UserSettings>> {
        let path = self.settings_path();
        if !path.exists() {
            return Ok(None);
        }
        let json = std::fs::read_to_string(path)?;
        Ok(Some(UserSettings::from_json(&json)?))
    }

    /// Loads `UserSettings` or returns defaults if `settings.json` does not exist or is unreadable.
    pub fn load_or_default_settings(&self) -> UserSettings {
        self.load_settings()
            .ok()
            .flatten()
            .unwrap_or_default()
            .sanitized()
    }

    /// Returns the most recently written save across `quicksave.json` and numbered slots `0..max_slots`.
    pub fn latest_save_snapshot(&self, max_slots: usize) -> Option<(String, SaveSnapshot)> {
        let mut best: Option<(String, SaveSnapshot)> = None;
        if let Ok(q) = self.quick_load() {
            best = Some(("Quick Save".to_string(), q));
        }
        for slot in 0..max_slots {
            if let Ok(snap) = self.load_slot(slot) {
                let replace = best
                    .as_ref()
                    .is_none_or(|(_, cur)| snap.saved_at_unix >= cur.saved_at_unix);
                if replace {
                    best = Some((format!("Slot {}", slot + 1), snap));
                }
            }
        }
        best
    }

    /// Returns `true` if any save (`quicksave.json` or `slot_00..slot_XX.json`) exists.
    pub fn has_any_save(&self, max_slots: usize) -> bool {
        if self.quicksave_path().is_file() {
            return true;
        }
        (0..max_slots).any(|slot| self.slot_path(slot).is_file())
    }

    /// Writes a save snapshot to numbered slot `slot` atomically (`.tmp` + rename).
    pub fn save_slot(&self, slot: usize, snapshot: &SaveSnapshot) -> Result<PathBuf> {
        let path = self.slot_path(slot);
        write_string_atomic(&path, &snapshot.to_json()?)?;
        Ok(path)
    }

    /// Loads a save snapshot from numbered slot `slot`.
    pub fn load_slot(&self, slot: usize) -> Result<SaveSnapshot> {
        let json = std::fs::read_to_string(self.slot_path(slot))?;
        SaveSnapshot::from_json(&json)
    }

    /// Writes the quick-save slot (`quicksave.json`).
    pub fn quick_save(&self, snapshot: &SaveSnapshot) -> Result<PathBuf> {
        let path = self.quicksave_path();
        write_string_atomic(&path, &snapshot.to_json()?)?;
        Ok(path)
    }

    /// Loads the quick-save slot (`quicksave.json`).
    pub fn quick_load(&self) -> Result<SaveSnapshot> {
        let json = std::fs::read_to_string(self.quicksave_path())?;
        SaveSnapshot::from_json(&json)
    }

    /// Writes the shared cross-disc **System Save** (`system.json`) atomically.
    pub fn save_system_save(&self, system_save: &SystemSave) -> Result<PathBuf> {
        let path = self.system_save_path();
        write_string_atomic(&path, &system_save.to_json()?)?;
        Ok(path)
    }

    /// Loads the shared cross-disc **System Save** (`system.json`), returning `None` if not yet created.
    pub fn load_system_save(&self) -> Result<Option<SystemSave>> {
        let path = self.system_save_path();
        if !path.exists() {
            return Ok(None);
        }
        let json = std::fs::read_to_string(path)?;
        Ok(Some(SystemSave::from_json(&json)?))
    }

    /// Loads the shared System Save or creates a fresh empty one for `series_id`.
    pub fn load_or_init_system_save(&self, series_id: &str) -> Result<SystemSave> {
        Ok(self
            .load_system_save()?
            .unwrap_or_else(|| SystemSave::new(series_id)))
    }

    /// Deletes a numbered save slot if it exists.
    pub fn delete_slot(&self, slot: usize) -> Result<bool> {
        let path = self.slot_path(slot);
        if path.exists() {
            std::fs::remove_file(path)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }

    /// Lists metadata for all valid numbered slots (`0..max_slots`) currently present on disk.
    pub fn list_slots(&self, max_slots: usize) -> Vec<SaveSlotInfo> {
        let mut out = Vec::new();
        for slot in 0..max_slots {
            let path = self.slot_path(slot);
            if let Ok(json) = std::fs::read_to_string(path) {
                if let Ok(snap) = SaveSnapshot::from_json(&json) {
                    out.push(SaveSlotInfo {
                        slot,
                        disc_id: snap.disc_id,
                        script_name: snap.script_name,
                        chapter_title: snap.chapter_title,
                        last_speaker: snap.last_speaker,
                        last_dialogue: snap.last_dialogue,
                        saved_at_unix: snap.saved_at_unix,
                    });
                }
            }
        }
        out
    }
}

fn write_string_atomic(path: &Path, json: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn default_user_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata);
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME") {
            if !xdg.is_empty() {
                return PathBuf::from(xdg);
            }
        }
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(".local/share");
        }
    }
    std::env::temp_dir()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_lists_and_reloads_slots_roundtrip() {
        let dir = std::env::temp_dir().join(format!(
            "ogw_save_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let mgr = SaveManager::new(&dir);

        let mut vm_state = VmState {
            script_id: 1,
            pc: 42,
            chapter_title: Some("プロローグ".into()),
            ..Default::default()
        };
        vm_state.read_messages.insert(7);

        let snap = SaveSnapshot {
            schema_version: 1,
            disc_id: "NPJH-50568".into(),
            script_name: "AKYO_0000A".into(),
            chapter_title: Some("プロローグ".into()),
            last_speaker: Some("桐乃".into()),
            last_dialogue: "人生相談があるの".into(),
            saved_at_unix: 1_700_000_000,
            vm_state,
            scene_layers: BTreeMap::from([(LayerSlot::Background, 65)]),
            portraits: vec![SavedPortraitState {
                slot: 28,
                x: 240.0,
                y: 10.0,
                scale: 1.0,
                alpha: 1.0,
                visible: true,
                expression_id: 2,
                pose_id: 0,
            }],
            live2d_portraits: Vec::new(),
            motion_portrait: None,
            portrait_tint: [1.0, 1.0, 1.0],
            backlog: vec![BacklogEntry {
                script_id: 1,
                insn_index: 29,
                speaker: Some("桐乃".into()),
                line: DialogueLine::parse("桐乃「人生相談があるの」"),
                voice_id: 1364,
            }],
            location_name: Some("２年Ｃ組教室".into()),
            location_bg_id: Some("BG007".into()),
            calendar_date: Some((1, 12, 30)),
            map_pins: vec![TownMapPin {
                name: "駅前".into(),
                x: 144,
                y: 82,
            }],
            inventory: vec![InventoryItem {
                item_id: 4,
                tag: "D_ITM_004".into(),
                name: "木刀".into(),
                description: "手乗りタイガーの愛用品".into(),
            }],
            document_popup: None,
        };

        mgr.save_slot(1, &snap).unwrap();
        mgr.quick_save(&snap).unwrap();

        let listed = mgr.list_slots(10);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].slot, 1);
        assert_eq!(listed[0].script_name, "AKYO_0000A");

        let loaded = mgr.load_slot(1).unwrap();
        assert_eq!(loaded, snap);
        let qloaded = mgr.quick_load().unwrap();
        assert_eq!(qloaded, snap);

        assert!(mgr.delete_slot(1).unwrap());
        assert!(!mgr.delete_slot(1).unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shared_system_save_persists_across_disc1_and_disc2() {
        let dir = std::env::temp_dir().join(format!(
            "ogw_syssave_test_{}_{}",
            std::process::id(),
            SaveSnapshot::now_unix()
        ));
        let mgr = SaveManager::new(&dir);
        assert!(mgr.load_system_save().unwrap().is_none());

        let mut sys = mgr.load_or_init_system_save("NPJH-50568").unwrap();
        let d1_globals = BTreeMap::from([(10u32, 1i32), (42, 7)]);
        let d1_choices = BTreeMap::from([(3usize, BTreeSet::from([0usize, 1usize]))]);
        let d1_reads = BTreeSet::from([0usize, 1, 2, 3]);
        sys.merge_disc_progress("NPJH-50568", &d1_globals, &d1_choices, &d1_reads);
        sys.unlocked_cgs.insert("NPJH-50568:EV001".into());
        sys.cleared_endings.insert("KIRINO_GOOD".into());
        mgr.save_system_save(&sys).unwrap();

        // Reload on Disc 2 and add Disc 2 progress without clobbering Disc 1's zz2/zz3 progress
        let mut loaded = mgr.load_system_save().unwrap().unwrap();
        let d2_globals = BTreeMap::from([(42u32, 9i32), (99, 1)]);
        let d2_choices = BTreeMap::from([(0usize, BTreeSet::from([2usize]))]);
        let d2_reads = BTreeSet::from([10usize, 11]);
        loaded.merge_disc_progress("NPJH-50569", &d2_globals, &d2_choices, &d2_reads);
        loaded.unlocked_cgs.insert("NPJH-50569:EV100".into());
        mgr.save_system_save(&loaded).unwrap();

        let final_sys = mgr.load_system_save().unwrap().unwrap();
        assert_eq!(final_sys.global_vars.get(&10), Some(&1));
        assert_eq!(final_sys.global_vars.get(&42), Some(&9));
        assert_eq!(final_sys.global_vars.get(&99), Some(&1));
        assert_eq!(final_sys.read_messages_for_disc("NPJH-50568"), d1_reads);
        assert_eq!(final_sys.read_messages_for_disc("NPJH-50569"), d2_reads);
        assert_eq!(final_sys.visited_choices_for_disc("NPJH-50568"), d1_choices);
        assert_eq!(final_sys.visited_choices_for_disc("NPJH-50569"), d2_choices);
        assert!(final_sys.cleared_endings.contains("KIRINO_GOOD"));
        assert_eq!(final_sys.unlocked_cgs.len(), 2);
        assert_eq!(final_sys.last_disc_id.as_deref(), Some("NPJH-50569"));

        let _ = std::fs::remove_dir_all(&dir);
    }
}
