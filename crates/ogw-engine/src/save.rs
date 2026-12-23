use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_script::{DialogueLine, LayerSlot, VmState};
use serde::{Deserialize, Serialize};

use crate::fingerprint::Result;
use crate::portrait::{SavedLive2dPortraitState, SavedMotionPortraitState, SavedPortraitState};

/// Single entry in the rolling dialogue backlog history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct BacklogEntry {
    pub script_id: usize,
    pub insn_index: usize,
    pub speaker: Option<String>,
    pub line: DialogueLine,
    pub voice_id: i16,
}

/// Complete serializable save-game snapshot persisted to JSON by `SaveManager`.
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
    pub script_name: String,
    pub chapter_title: Option<String>,
    pub last_speaker: Option<String>,
    pub last_dialogue: String,
    pub saved_at_unix: u64,
}

/// Manages JSON save-state slots in a local directory outside the repository.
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
    /// for `disc_id` (e.g. `~/Library/Application Support/OpenGuyzware/saves/<disc_id>` on macOS).
    pub fn default_for_disc(disc_id: &str) -> Self {
        let safe_id: String = disc_id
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

    /// Writes a save snapshot to numbered slot `slot` atomically (`.tmp` + rename).
    pub fn save_slot(&self, slot: usize, snapshot: &SaveSnapshot) -> Result<PathBuf> {
        let path = self.slot_path(slot);
        write_json_atomic(&path, snapshot)?;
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
        write_json_atomic(&path, snapshot)?;
        Ok(path)
    }

    /// Loads the quick-save slot (`quicksave.json`).
    pub fn quick_load(&self) -> Result<SaveSnapshot> {
        let json = std::fs::read_to_string(self.quicksave_path())?;
        SaveSnapshot::from_json(&json)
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

fn write_json_atomic(path: &Path, snapshot: &SaveSnapshot) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = snapshot.to_json()?;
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
}
