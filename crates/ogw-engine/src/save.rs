use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use ogw_gfx::{decode_png_rgba, downscale_rgba_bilinear, encode_png_rgba, DecodedRgbaImage};
use ogw_script::{DialogueLine, LayerSlot, TextSegment, VmState};
use ogw_vfs::format_disc_id;
use serde::{Deserialize, Serialize};

use crate::fingerprint::{EngineError, Result};
use crate::portrait::{SavedLive2dPortraitState, SavedMotionPortraitState, SavedPortraitState};
use crate::profile::canonical_series_save_id;
use crate::settings::UserSettings;

/// Standard save slot thumbnail width in pixels (`16:9`, matches PSP aspect cleanly).
pub const SAVE_THUMB_WIDTH: u32 = 160;
/// Standard save slot thumbnail height in pixels.
pub const SAVE_THUMB_HEIGHT: u32 = 90;

/// Formats accumulated play time in seconds as `HH:MM:SS`.
pub fn format_play_time(secs: u64) -> String {
    let h = secs / 3600;
    let m = (secs % 3600) / 60;
    let s = secs % 60;
    format!("{h:02}:{m:02}:{s:02}")
}

/// Formats a Unix epoch timestamp (UTC) as `YYYY-MM-DD HH:MM` with zero external crates.
pub fn format_saved_timestamp(unix_secs: u64) -> String {
    if unix_secs == 0 {
        return "--".to_string();
    }
    let days = (unix_secs / 86_400) as i64;
    let rem = unix_secs % 86_400;
    let h = rem / 3600;
    let m = (rem % 3600) / 60;

    // Civil date from Unix days (Howard Hinnant algorithm)
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let yr = if mo <= 2 { y + 1 } else { y };
    format!("{yr:04}-{mo:02}-{d:02} {h:02}:{m:02}")
}

/// Builds a concise single-line dialogue preview snippet suitable for save slot cards.
pub fn build_dialogue_preview(speaker: Option<&str>, text: &str) -> String {
    let clean = text
        .replace(['\r', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let combined = match speaker.map(str::trim).filter(|s| !s.is_empty()) {
        Some(sp) if !clean.starts_with(sp) && !clean.is_empty() => format!("{sp}: {clean}"),
        _ => clean,
    };
    combined.chars().take(64).collect()
}

/// Builds a concise single-line dialogue preview stripping inline furigana readings
/// so ruby-annotated lines read naturally on Save/Load cards.
pub fn build_dialogue_preview_clean(speaker: Option<&str>, line: &DialogueLine) -> String {
    let mut base_text = String::new();
    for seg in &line.segments {
        match seg {
            TextSegment::Text(t) => base_text.push_str(t),
            TextSegment::LineBreak => base_text.push(' '),
            TextSegment::Ruby { base, .. } => base_text.push_str(base),
            TextSegment::Tag { content, .. } => base_text.push_str(content),
            TextSegment::Pause { .. }
            | TextSegment::VoiceSync { .. }
            | TextSegment::Color { .. } => {}
        }
    }
    build_dialogue_preview(speaker.or(line.speaker_name.as_deref()), &base_text)
}

fn default_one_f32() -> f32 {
    1.0
}

fn default_bgm_volumes() -> [f32; 2] {
    [0.8, 0.8]
}

/// Single entry in the rolling dialogue backlog history.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BacklogEntry {
    pub script_id: usize,
    pub insn_index: usize,
    pub speaker: Option<String>,
    pub line: DialogueLine,
    pub voice_id: i16,
    #[serde(default)]
    pub voice_name: Option<String>,
    #[serde(default = "default_one_f32")]
    pub voice_volume: f32,
}

/// Rich per-layer visual state persisted alongside `scene_layers` in `SaveSnapshot`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedLayerState {
    pub image_id: i32,
    pub alpha: f32,
    pub scale: f32,
    pub mode: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asset_path: Option<String>,
}

/// Serializable Gen 3.0 2D Chat-ADV panel state (`script_chat_bg` / `script_character`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedGen3ChatPanelState {
    pub slot: u16,
    pub visible: bool,
    pub image_id: i32,
    pub center_x_1280: f32,
    pub center_y_1280: f32,
    pub native_w: f32,
    pub native_h: f32,
    pub scale_pct: f32,
    pub alpha: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texture_path: Option<String>,
}

/// Serializable Gen 3.0 3D actor state (`OP 1003..1028`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SavedGen3ActorState {
    pub name: String,
    pub visible: bool,
    pub x_offset: f32,
    pub yaw_rad: f32,
    pub scale: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_id: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idle_motion_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expression: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bundle_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub motion_bundle_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub costume_var: Option<String>,
    #[serde(default)]
    pub costume_labels: Vec<String>,
}

/// Serializable Gen 3.0 PS3 (*Oreimo Happy End*) scene subsystem snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedGen3State {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stage_bundle_name: Option<String>,
    #[serde(default)]
    pub actors: Vec<SavedGen3ActorState>,
    #[serde(default)]
    pub chat_mode: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_bg_slot: Option<SavedGen3ChatPanelState>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_portrait_slot: Option<SavedGen3ChatPanelState>,
    #[serde(default)]
    pub camera_eye: [f32; 3],
    #[serde(default)]
    pub camera_target: [f32; 3],
    #[serde(default)]
    pub camera_fov_y_deg: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window_face_path: Option<String>,
    #[serde(default)]
    pub slot_sprites: BTreeMap<u16, usize>,
    #[serde(default)]
    pub slot_speaker_names: BTreeMap<u16, String>,
    #[serde(default)]
    pub bg_offset: [f32; 3],
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_route_id: Option<i32>,
    #[serde(default)]
    pub unlocked_scenes: BTreeSet<String>,
    #[serde(default)]
    pub hub_active: bool,
    #[serde(default)]
    pub hub_year: u16,
    #[serde(default)]
    pub hub_month: u8,
    #[serde(default)]
    pub hub_day: u8,
    #[serde(default)]
    pub completed_scripts: BTreeSet<String>,
    #[serde(default)]
    pub replied_sns_threads: BTreeMap<String, u8>,
    #[serde(default)]
    pub hub_tutorial_seen: bool,
}

/// Toradora town map pin recorded by `OP 1102` (`MAP_PIN`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TownMapPin {
    pub name: String,
    pub x: i32,
    pub y: i32,
}

/// Serializable effect entry inside an active Gen 1.1 town-map cutscene prompt.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SavedToradoraMapEffect {
    Exit {
        script_stem: String,
    },
    Scene {
        scene_name: String,
    },
    EventToggle {
        event_name: String,
        enabled: bool,
    },
    Jump {
        zone: String,
        x: i32,
        y: i32,
        facing_deg: i32,
    },
}

/// Serializable active trigger-scene prompt inside a Gen 1.1 town-map hub.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedToradoraActiveScene {
    pub event_name: String,
    pub scene_name: String,
    pub zone: String,
    pub actors_label: String,
    pub x: i32,
    pub y: i32,
    pub remaining_ms: u32,
    #[serde(default)]
    pub queued_effects: Vec<SavedToradoraMapEffect>,
}

/// Serializable live Gen 1.1 town-map hub state for deterministic JSON save round-trips.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SavedToradoraMapState {
    pub current_zone: String,
    pub player_x: i32,
    pub player_y: i32,
    #[serde(default)]
    pub event_enabled: Vec<(String, bool)>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_scene: Option<SavedToradoraActiveScene>,
    #[serde(default)]
    pub selected: usize,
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

/// Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) S.O.S. interactive dialogue & mood/tension subsystem state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SosState {
    pub active: bool,
    pub mood: [i32; 4],
    pub tension: i32,
    #[serde(default)]
    pub active_character: Option<String>,
    #[serde(default)]
    pub active_btd: Option<String>,
    #[serde(default)]
    pub active_map: Option<String>,
}

/// Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II & timeline/Phase-Jump subsystem state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Sos2State {
    pub active: bool,
    #[serde(default)]
    pub phase_id: Option<String>,
    #[serde(default)]
    pub day: u8,
    #[serde(default)]
    pub hour: u8,
    #[serde(default)]
    pub minute: u8,
    #[serde(default)]
    pub active_scene_union: Option<String>,
    #[serde(default)]
    pub actor_slots: Vec<String>,
    #[serde(default)]
    pub topic_flags: BTreeMap<u32, i32>,
    #[serde(default)]
    pub bookmarks: Vec<String>,
    #[serde(default)]
    pub received_hint_mails: Vec<usize>,
}

/// Single unlocked Gen 2.0c (*Haganai Portable*) keyword recorded by `OP 1004`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HaganaiKeywordRecord {
    pub keyword_id: u32,
    pub symbol: String,
    pub display_name: String,
}

/// Active Gen 2.0c Neighbor's Club `AAA` slot-to-character binding (`OP 1007` / `OP 1015`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HaganaiAaaSlotBinding {
    pub slot: u32,
    pub character_id: u32,
    #[serde(default)]
    pub visible: bool,
    #[serde(default)]
    pub alpha: f32,
    #[serde(default)]
    pub pos_x: i32,
    #[serde(default)]
    pub pos_y: i32,
    #[serde(default)]
    pub scale_x: f32,
    #[serde(default)]
    pub scale_y: f32,
    #[serde(default)]
    pub idle_motion_id: Option<u32>,
    #[serde(default)]
    pub expr_id: Option<u32>,
}

/// Active timed floating `AAA_DIALOGUE` speech bubble (`OP 1012`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HaganaiAaaBubbleState {
    pub voice_id: u32,
    pub speaker_id: i32,
    pub speaker_name: Option<String>,
    pub text: String,
    pub pos_x: u32,
    pub pos_y: u32,
    pub scale: f32,
    pub remaining_ms: f32,
    pub duration_ms: u32,
    pub fade_ms: u32,
    pub bubble_slot: u32,
    pub bubble_style: u32,
}

/// Gen 2.0c (*Haganai Portable*) subsystem state serialized with Save/Load snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct HaganaiSubsystemState {
    /// Keywords unlocked via `OP 1004` (enriched with `VlFlagTable` display names).
    #[serde(default)]
    pub unlocked_keywords: Vec<HaganaiKeywordRecord>,
    /// Most recent Haganai mode flag toggled by `OP 1900 (enable, mode_id)`.
    #[serde(default)]
    pub active_mode_id: Option<u32>,
    #[serde(default)]
    pub active_mode_enabled: bool,
    /// Neighbor's Club `AAA` mode active flag (`OP 1007..1027`).
    #[serde(default)]
    pub aaa_active: bool,
    /// Slot bindings for active Neighbor's Club `AAA` real-time conversation.
    #[serde(default)]
    pub aaa_slots: BTreeMap<u32, HaganaiAaaSlotBinding>,
    /// Currently visible timed floating speech bubbles (`OP 1012`).
    #[serde(default)]
    pub aaa_bubbles: Vec<HaganaiAaaBubbleState>,
    /// Most recently visited flowmap node index (`OP 1800`, `0..=441`).
    #[serde(default)]
    pub current_flowmap_node: Option<u32>,
    /// All visited flowmap node indices in the current playthrough (`OP 1800`).
    #[serde(default)]
    pub visited_flowmap_nodes: BTreeSet<u32>,
    /// Last computed Tomo-chan Zannen-do rank score (`OP 1901` -> `L[997]`).
    #[serde(default)]
    pub last_tomo_rank: Option<i32>,
    /// Last background preload pair issued by `OP 227`.
    #[serde(default)]
    pub preloaded_bgs: [i32; 2],
    /// Last dual-BG transition metadata issued by `OP 226`.
    #[serde(default)]
    pub last_dual_bg_ids: [i32; 2],
    /// Last `OP 229` layer FX state `(mode, duration_ms)`.
    #[serde(default)]
    pub last_layer_fx_229: Option<(i32, u32)>,
}

impl HaganaiSubsystemState {
    /// Computes the Tomo-chan Zannen-do rank score (`0..=100`) from unlocked keywords and flowmap progress.
    pub fn compute_tomo_rank(&self) -> i32 {
        let kw_score = (self.unlocked_keywords.len() as i32 * 4).min(60);
        let node_score = (self.visited_flowmap_nodes.len() as i32 / 2).min(40);
        (kw_score + node_score).clamp(0, 100)
    }
}

/// Gen 1.1b (*Ookami Kakushi*) subsystem state serialized with Save/Load snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct OokamiSubsystemState {
    /// Unlocked Actpedia encyclopedia entries (`ap_id -> update_level`).
    #[serde(default)]
    pub actpedia_unlocked: BTreeMap<u32, u32>,
    /// Most recent Actpedia unlock toast banner message (`OP 709`).
    #[serde(default)]
    pub actpedia_toast: Option<String>,
    /// Active nested layer setup group stack (`OP 222` / `OP 224`).
    #[serde(default)]
    pub layer_group_stack: Vec<i32>,
    /// Marks alternate-branch/variant scene (`OP 708` / `OP 700 is_alt`).
    #[serde(default)]
    pub alt_scene: bool,
}

/// Gen 2.2 (*Hentai Ouji to Warawanai Neko.*) subsystem state serialized with Save/Load snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct HennekoSubsystemState {
    /// Active Manpu anime emoticon overlay (`OP 1009`, `0..=18`).
    #[serde(default)]
    pub manpu_id: Option<i32>,
    #[serde(default)]
    pub manpu_slot: i32,
    #[serde(default)]
    pub manpu_ox: i32,
    #[serde(default)]
    pub manpu_oy: i32,
    /// Active 2D portrait lighting RGB tint (`OP 512`).
    #[serde(default = "default_henneko_tint_rgb")]
    pub portrait_tint_rgb: [u8; 3],
    /// Active Stony Cat wish accessories (`CharaLinqData.txt`).
    #[serde(default)]
    pub active_accessories: Vec<String>,
    /// Active or last Daihinmin minigame match ID (`OP 1004` / `OP 1005`).
    #[serde(default)]
    pub daihinmin_match_id: Option<i32>,
    /// Cumulative Daihinmin match wins.
    #[serde(default)]
    pub daihinmin_wins: u32,
    /// True while inside a Live2D interactive scene (`OP 1007` / `OP 1008`).
    #[serde(default)]
    pub live2d_interactive_active: bool,
    /// Visited map select destination IDs (`OP 1003` / `sharing_data.csv`).
    #[serde(default)]
    pub visited_map_places: BTreeSet<i32>,
}

fn default_henneko_tint_rgb() -> [u8; 3] {
    [255, 255, 255]
}

/// `CpkAno` (*Anohana*) subsystem state serialized with Save/Load snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnohanaSubsystemState {
    /// Unlocked "Kyou no Omoide" / flower diary keyword IDs (`0x00DD` / `dat_key_flag.dat`).
    #[serde(default)]
    pub unlocked_keywords: BTreeSet<u32>,
    /// Active Chichibu map pins `(x, y, loc_id)`.
    #[serde(default)]
    pub active_map_pins: Vec<(u16, u16, u16)>,
    /// Current speaker name override (`0x00F8`).
    #[serde(default)]
    pub current_speaker_name: Option<String>,
    /// Active `.PSP` sprite slots (`slot -> filename`).
    #[serde(default)]
    pub active_sprite_slots: BTreeMap<u16, String>,
}

/// `CpkSsb` (*Toaru Majutsu to Kagaku no Ensemble*) subsystem state serialized with Save/Load snapshots.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToaruSubsystemState {
    /// Current Day/Hour/Route tag from `MapData.dat` (e.g. `D1_0700_KMJ`).
    #[serde(default)]
    pub current_day_hour_tag: Option<String>,
    /// Unlocked scenario IDs from `MapData.dat` (`0..=147`).
    #[serde(default)]
    pub unlocked_scenario_ids: BTreeSet<u32>,
    /// Active `.lbd` Live2D or `.sup` stand-up sprite actors (`slot -> filename`).
    #[serde(default)]
    pub active_actors: BTreeMap<u16, String>,
    /// Esper/Magic route status flags tracked by `.ssb` `SYS 201`.
    #[serde(default)]
    pub route_flags: BTreeMap<String, i32>,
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
    /// Concise single-line dialogue preview shown on Save/Load slot cards.
    #[serde(default)]
    pub dialogue_preview: String,
    /// Accumulated play time in seconds when the save was captured.
    #[serde(default)]
    pub play_time_secs: u64,
    pub saved_at_unix: u64,
    pub vm_state: VmState,
    pub scene_layers: BTreeMap<LayerSlot, i32>,
    /// Optional loose-file asset paths (e.g. Gen 1.0 `data/bg/*.gim`) paired with `scene_layers`.
    #[serde(default)]
    pub scene_layer_paths: BTreeMap<LayerSlot, String>,
    /// Rich per-layer alpha/scale/mode/path state for faithful CPK & non-CPK save restoration.
    #[serde(default)]
    pub scene_layer_states: BTreeMap<LayerSlot, SavedLayerState>,
    /// Optional active named BGM paths per channel (`[ch0, ch1]`) for loose/CPK games.
    #[serde(default)]
    pub active_bgm_paths: [Option<String>; 2],
    /// Active BGM channel volume multipliers (`0.0..=1.5`).
    #[serde(default = "default_bgm_volumes")]
    pub active_bgm_volumes: [f32; 2],
    /// Saved dialogue window open flag (for closed-window CG holds).
    #[serde(default)]
    pub window_open: Option<bool>,
    /// Saved dialogue window opacity (`0.0..=1.0`).
    #[serde(default)]
    pub window_alpha: Option<f32>,
    /// Saved Gen 3.0 PS3 PhyreEngine 3D stage/actor/camera/chat-panel state.
    #[serde(default)]
    pub gen3_state: Option<SavedGen3State>,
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
    /// Gen 1.0 (*Suzumiya Haruhi no Yakusoku*) S.O.S. mood/tension & topic state.
    #[serde(default)]
    pub sos_state: Option<SosState>,
    /// Gen 2.0b (*Suzumiya Haruhi no Tsuisou*) S.O.S. II timeline/actor/bookmark state.
    #[serde(default)]
    pub sos2_state: Option<Sos2State>,
    /// Gen 2.0c (*Haganai Portable*) keywords, AAA conversation, flowmap, and rank state.
    #[serde(default)]
    pub haganai_state: Option<HaganaiSubsystemState>,
    /// Gen 1.1b (*Ookami Kakushi*) Actpedia and layer-group state.
    #[serde(default)]
    pub ookami_state: Option<OokamiSubsystemState>,
    /// Gen 2.2 (*Henneko*) Manpu, tint, accessories, Daihinmin, and Live2D interactive state.
    #[serde(default)]
    pub henneko_state: Option<HennekoSubsystemState>,
    /// `CpkAno` (*Anohana*) keywords, Chichibu map pins, speaker, and `.PSP` sprite slots.
    #[serde(default)]
    pub anohana_state: Option<AnohanaSubsystemState>,
    /// `CpkSsb` (*Toaru Ensemble*) Day/Hour/Route tag, scenario IDs, actors, and route flags.
    #[serde(default)]
    pub toaru_state: Option<ToaruSubsystemState>,
    /// Gen 1.1 (*Toradora! Portable!*) live town-map hub state while paused in `MapSelect`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toradora_map_state: Option<SavedToradoraMapState>,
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
    #[serde(default)]
    pub dialogue_preview: String,
    #[serde(default)]
    pub play_time_secs: u64,
    pub saved_at_unix: u64,
    /// Path to companion `160×90` PNG thumbnail (`slot_XX.png` or `quicksave.png`) if present on disk.
    #[serde(default)]
    pub thumbnail_path: Option<PathBuf>,
}

impl SaveSlotInfo {
    fn from_snapshot(slot: usize, snap: SaveSnapshot, thumb_path: PathBuf) -> Self {
        let dialogue_preview = if !snap.dialogue_preview.trim().is_empty() {
            snap.dialogue_preview
        } else {
            build_dialogue_preview(snap.last_speaker.as_deref(), &snap.last_dialogue)
        };
        Self {
            slot,
            disc_id: snap.disc_id,
            script_name: snap.script_name,
            chapter_title: snap.chapter_title,
            last_speaker: snap.last_speaker,
            last_dialogue: snap.last_dialogue,
            dialogue_preview,
            play_time_secs: snap.play_time_secs,
            saved_at_unix: snap.saved_at_unix,
            thumbnail_path: thumb_path.is_file().then_some(thumb_path),
        }
    }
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

    pub fn slot_thumbnail_path(&self, slot: usize) -> PathBuf {
        self.save_dir.join(format!("slot_{slot:02}.png"))
    }

    pub fn quicksave_path(&self) -> PathBuf {
        self.save_dir.join("quicksave.json")
    }

    pub fn quicksave_thumbnail_path(&self) -> PathBuf {
        self.save_dir.join("quicksave.png")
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

    /// Writes a save snapshot plus downscaled `160×90` PNG thumbnail (`slot_XX.png`) atomically.
    pub fn save_slot_with_thumbnail(
        &self,
        slot: usize,
        snapshot: &SaveSnapshot,
        thumb_rgba: Option<(u32, u32, &[u8])>,
    ) -> Result<PathBuf> {
        let path = self.save_slot(slot, snapshot)?;
        if let Some((w, h, rgba)) = thumb_rgba {
            let _ = self.save_slot_thumbnail(slot, w, h, rgba);
        }
        Ok(path)
    }

    /// Encodes and writes a downscaled `160×90` PNG thumbnail for numbered slot `slot`.
    pub fn save_slot_thumbnail(
        &self,
        slot: usize,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<PathBuf> {
        let path = self.slot_thumbnail_path(slot);
        write_thumbnail_png_atomic(&path, width, height, rgba)?;
        Ok(path)
    }

    /// Loads and decodes a slot's `160×90` PNG thumbnail (`slot_XX.png`) if present.
    pub fn load_slot_thumbnail(&self, slot: usize) -> Option<DecodedRgbaImage> {
        let bytes = std::fs::read(self.slot_thumbnail_path(slot)).ok()?;
        decode_png_rgba(&bytes).ok()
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

    /// Writes the quick-save slot (`quicksave.json`) alongside its `160×90` PNG thumbnail (`quicksave.png`).
    pub fn quick_save_with_thumbnail(
        &self,
        snapshot: &SaveSnapshot,
        thumb_rgba: Option<(u32, u32, &[u8])>,
    ) -> Result<PathBuf> {
        let path = self.quick_save(snapshot)?;
        if let Some((w, h, rgba)) = thumb_rgba {
            let _ = self.save_quicksave_thumbnail(w, h, rgba);
        }
        Ok(path)
    }

    /// Encodes and writes the `160×90` quick-save PNG thumbnail (`quicksave.png`).
    pub fn save_quicksave_thumbnail(
        &self,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<PathBuf> {
        let path = self.quicksave_thumbnail_path();
        write_thumbnail_png_atomic(&path, width, height, rgba)?;
        Ok(path)
    }

    /// Loads and decodes `quicksave.png` if present.
    pub fn load_quicksave_thumbnail(&self) -> Option<DecodedRgbaImage> {
        let bytes = std::fs::read(self.quicksave_thumbnail_path()).ok()?;
        decode_png_rgba(&bytes).ok()
    }

    /// Loads the quick-save slot (`quicksave.json`).
    pub fn quick_load(&self) -> Result<SaveSnapshot> {
        let json = std::fs::read_to_string(self.quicksave_path())?;
        SaveSnapshot::from_json(&json)
    }

    /// Returns lightweight slot metadata (including `quicksave.png` path) if a quick-save exists.
    pub fn quicksave_info(&self) -> Option<SaveSlotInfo> {
        let snap = self.quick_load().ok()?;
        Some(SaveSlotInfo::from_snapshot(
            0,
            snap,
            self.quicksave_thumbnail_path(),
        ))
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

    /// Deletes a numbered save slot (and its companion `slot_XX.png` thumbnail) if it exists.
    pub fn delete_slot(&self, slot: usize) -> Result<bool> {
        let path = self.slot_path(slot);
        let thumb = self.slot_thumbnail_path(slot);
        if thumb.exists() {
            let _ = std::fs::remove_file(thumb);
        }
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
                    out.push(SaveSlotInfo::from_snapshot(
                        slot,
                        snap,
                        self.slot_thumbnail_path(slot),
                    ));
                }
            }
        }
        out
    }
}

fn write_thumbnail_png_atomic(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<()> {
    let downscaled =
        downscale_rgba_bilinear(width, height, rgba, SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT);
    let png_bytes = encode_png_rgba(SAVE_THUMB_WIDTH, SAVE_THUMB_HEIGHT, &downscaled)
        .map_err(|e| EngineError::Runtime(format!("thumbnail PNG encode failed: {e}")))?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("png.tmp");
    std::fs::write(&tmp, png_bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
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

pub(crate) fn default_user_data_dir() -> PathBuf {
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
            dialogue_preview: "桐乃: 人生相談があるの".into(),
            play_time_secs: 3725,
            saved_at_unix: 1_700_000_000,
            vm_state,
            scene_layers: BTreeMap::from([(LayerSlot::Background, 65)]),
            scene_layer_paths: BTreeMap::new(),
            scene_layer_states: BTreeMap::new(),
            active_bgm_paths: [None, None],
            active_bgm_volumes: [0.8, 0.8],
            window_open: Some(true),
            window_alpha: Some(1.0),
            gen3_state: None,
            portraits: vec![SavedPortraitState {
                slot: 28,
                x: 240.0,
                y: 10.0,
                scale: 1.0,
                alpha: 1.0,
                visible: true,
                expression_id: 2,
                pose_id: 0,
                asset_path: None,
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
                voice_name: None,
                voice_volume: 1.0,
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
            sos_state: None,
            sos2_state: None,
            haganai_state: None,
            ookami_state: None,
            henneko_state: None,
            anohana_state: None,
            toaru_state: None,
            toradora_map_state: None,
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

    #[test]
    fn saves_and_reloads_160x90_png_thumbnails_and_rich_metadata() {
        let dir = std::env::temp_dir().join(format!(
            "ogw_thumb_save_test_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mgr = SaveManager::new(&dir);

        let snap = SaveSnapshot {
            schema_version: 1,
            disc_id: "NPJH-50568".into(),
            script_name: "AKYO_0000A".into(),
            chapter_title: Some("Chapter 1".into()),
            last_speaker: Some("Kirino".into()),
            last_dialogue: "I have a life consultation.".into(),
            dialogue_preview: build_dialogue_preview(Some("Kirino"), "I have a life consultation."),
            play_time_secs: 4512,
            saved_at_unix: 1_700_123_456,
            vm_state: VmState::default(),
            scene_layers: BTreeMap::new(),
            scene_layer_paths: BTreeMap::new(),
            scene_layer_states: BTreeMap::new(),
            active_bgm_paths: [None, None],
            active_bgm_volumes: [0.8, 0.8],
            window_open: Some(true),
            window_alpha: Some(1.0),
            gen3_state: None,
            portraits: Vec::new(),
            live2d_portraits: Vec::new(),
            motion_portrait: None,
            portrait_tint: [1.0, 1.0, 1.0],
            backlog: Vec::new(),
            location_name: None,
            location_bg_id: None,
            calendar_date: None,
            map_pins: Vec::new(),
            inventory: Vec::new(),
            document_popup: None,
            sos_state: None,
            sos2_state: None,
            haganai_state: None,
            ookami_state: None,
            henneko_state: None,
            anohana_state: None,
            toaru_state: None,
            toradora_map_state: None,
        };

        // Pass an oversized 320x180 RGBA buffer to verify automatic 160x90 downscaling
        let mut src = vec![0u8; 320 * 180 * 4];
        for px in src.as_chunks_mut::<4>().0 {
            *px = [42, 128, 220, 255];
        }

        mgr.save_slot_with_thumbnail(2, &snap, Some((320, 180, &src)))
            .unwrap();
        mgr.quick_save_with_thumbnail(&snap, Some((320, 180, &src)))
            .unwrap();

        assert!(mgr.slot_thumbnail_path(2).is_file());
        assert!(mgr.quicksave_thumbnail_path().is_file());

        let slot_thumb = mgr.load_slot_thumbnail(2).unwrap();
        assert_eq!((slot_thumb.width, slot_thumb.height), (160, 90));
        assert_eq!(&slot_thumb.rgba[0..4], &[42, 128, 220, 255]);

        let q_thumb = mgr.load_quicksave_thumbnail().unwrap();
        assert_eq!((q_thumb.width, q_thumb.height), (160, 90));

        let listed = mgr.list_slots(8);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].slot, 2);
        assert_eq!(listed[0].play_time_secs, 4512);
        assert_eq!(format_play_time(listed[0].play_time_secs), "01:15:12");
        assert_eq!(listed[0].chapter_title.as_deref(), Some("Chapter 1"));
        assert_eq!(listed[0].disc_id, "NPJH-50568");
        assert_eq!(
            listed[0].dialogue_preview,
            "Kirino: I have a life consultation."
        );
        assert_eq!(listed[0].thumbnail_path, Some(mgr.slot_thumbnail_path(2)));

        let q_info = mgr.quicksave_info().unwrap();
        assert_eq!(q_info.thumbnail_path, Some(mgr.quicksave_thumbnail_path()));

        // Deleting slot removes companion PNG too
        assert!(mgr.delete_slot(2).unwrap());
        assert!(!mgr.slot_thumbnail_path(2).exists());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn milestone11_subsystem_states_roundtrip_and_stay_backwards_compatible() {
        let mut ookami = OokamiSubsystemState::default();
        ookami.actpedia_unlocked.insert(1, 2);
        ookami.actpedia_toast = Some("九澄博士の情報が登録されました。".into());
        ookami.layer_group_stack.push(42);
        ookami.alt_scene = true;

        let mut henneko = HennekoSubsystemState {
            manpu_id: Some(5),
            manpu_slot: 1,
            manpu_ox: 12,
            manpu_oy: -8,
            portrait_tint_rgb: [255, 229, 178],
            daihinmin_match_id: Some(3),
            daihinmin_wins: 2,
            live2d_interactive_active: true,
            ..Default::default()
        };
        henneko.active_accessories.push("耳".into());
        henneko.visited_map_places.insert(17);

        let mut anohana = AnohanaSubsystemState {
            current_speaker_name: Some("めんま".into()),
            ..Default::default()
        };
        anohana.unlocked_keywords.insert(10);
        anohana.active_map_pins.push((120, 80, 4));
        anohana
            .active_sprite_slots
            .insert(0, "CHR01_00_00_00.PSP".into());

        let mut toaru = ToaruSubsystemState {
            current_day_hour_tag: Some("D1_0700_KMJ".into()),
            ..Default::default()
        };
        toaru.unlocked_scenario_ids.insert(0);
        toaru.active_actors.insert(0, "mikoto_model.lbd".into());
        toaru.route_flags.insert("ESPER".into(), 1);

        let snap = SaveSnapshot {
            schema_version: 1,
            disc_id: "ULJM-05413".into(),
            script_name: "A_AA01A".into(),
            chapter_title: Some("黄泉比良坂編".into()),
            last_speaker: Some("博士".into()),
            last_dialogue: "朝の教室だ。".into(),
            dialogue_preview: "博士: 朝の教室だ。".into(),
            play_time_secs: 60,
            saved_at_unix: 1_700_000_000,
            vm_state: VmState::default(),
            scene_layers: BTreeMap::new(),
            scene_layer_paths: BTreeMap::new(),
            scene_layer_states: BTreeMap::new(),
            active_bgm_paths: [None, None],
            active_bgm_volumes: [0.8, 0.8],
            window_open: Some(true),
            window_alpha: Some(1.0),
            gen3_state: None,
            portraits: Vec::new(),
            live2d_portraits: Vec::new(),
            motion_portrait: None,
            portrait_tint: [1.0, 1.0, 1.0],
            backlog: Vec::new(),
            location_name: None,
            location_bg_id: None,
            calendar_date: None,
            map_pins: Vec::new(),
            inventory: Vec::new(),
            document_popup: None,
            sos_state: None,
            sos2_state: None,
            haganai_state: None,
            ookami_state: Some(ookami),
            henneko_state: Some(henneko),
            anohana_state: Some(anohana),
            toaru_state: Some(toaru),
            toradora_map_state: None,
        };

        let json = snap.to_json().unwrap();
        let loaded = SaveSnapshot::from_json(&json).unwrap();
        assert_eq!(loaded, snap);

        // Verify legacy JSON omitting Milestone 11 & Wave 2B fields still parses cleanly.
        let mut val: serde_json::Value = serde_json::from_str(&json).unwrap();
        let obj = val.as_object_mut().unwrap();
        obj.remove("ookami_state");
        obj.remove("henneko_state");
        obj.remove("anohana_state");
        obj.remove("toaru_state");
        obj.remove("scene_layer_states");
        obj.remove("active_bgm_paths");
        obj.remove("active_bgm_volumes");
        obj.remove("window_open");
        obj.remove("window_alpha");
        obj.remove("gen3_state");
        let legacy = SaveSnapshot::from_json(&serde_json::to_string(&val).unwrap()).unwrap();
        assert!(legacy.ookami_state.is_none());
        assert!(legacy.henneko_state.is_none());
        assert!(legacy.anohana_state.is_none());
        assert!(legacy.toaru_state.is_none());
        assert!(legacy.scene_layer_states.is_empty());
        assert_eq!(legacy.active_bgm_paths, [None, None]);
        assert!((legacy.active_bgm_volumes[0] - 0.8).abs() < 1e-5);
        assert!(legacy.window_open.is_none());
        assert!(legacy.window_alpha.is_none());
        assert!(legacy.gen3_state.is_none());
    }

    #[test]
    fn clean_dialogue_preview_and_timestamp_formatting_work() {
        let line = DialogueLine::parse("きりりん「《稀人：まれびと》の＿物語」<w=250>");
        assert_eq!(
            build_dialogue_preview_clean(Some("きりりん"), &line),
            "きりりん: 「稀人の 物語」"
        );
        assert_eq!(format_saved_timestamp(0), "--");
        assert_eq!(format_saved_timestamp(1_700_000_000), "2023-11-14 22:13");
    }
}
