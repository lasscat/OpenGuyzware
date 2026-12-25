use std::collections::{BTreeMap, HashSet};

use ogw_script::{TownMapCsv, TownMapEffect, TownMapZone};

use super::{MapSelectPlaceView, MapSelectPresentation, ToradoraMapSelectMeta};
use crate::save::{SavedToradoraActiveScene, SavedToradoraMapEffect, SavedToradoraMapState};

/// Active in-map cutscene/trigger prompt blocking free-roam inside a Gen 1.1 town-map hub.
#[derive(Debug, Clone, PartialEq)]
pub struct ActiveTownMapScene {
    pub event_name: String,
    pub scene_name: String,
    pub zone: String,
    pub actors_label: String,
    pub x: i32,
    pub y: i32,
    pub remaining_secs: f32,
    pub queued_effects: Vec<TownMapEffect>,
}

/// Outcome returned when a town-map event or active scene finishes executing its effects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToradoraMapAction {
    StayInHub,
    ExitToScript(String),
}

/// Interactive state machine for Gen 1.1 (*Toradora! Portable!*) `_<stem>.csv` town-map hubs.
#[derive(Debug, Clone, PartialEq)]
pub struct ToradoraTownMapState {
    pub script_stem: String,
    pub obj_path: String,
    pub csv: TownMapCsv,
    pub time_of_day: u8,
    pub current_zone: String,
    pub player_x: i32,
    pub player_y: i32,
    pub event_enabled: BTreeMap<String, bool>,
    pub active_scene: Option<ActiveTownMapScene>,
}

impl ToradoraTownMapState {
    /// Initializes a town-map hub from its parsed CSV, `OP 1101` disabled events, and optional
    /// `OP 1102` spawn override, then immediately evaluates zone auto-triggers.
    pub fn new(
        script_stem: String,
        obj_path: String,
        csv: TownMapCsv,
        disabled_events: &HashSet<String>,
        spawn_override: Option<&(String, i32, i32)>,
    ) -> Self {
        let time_of_day = csv.init.as_ref().map_or(0, |i| i.time_of_day);
        let (init_zone, init_x, init_y) = match &csv.init {
            Some(init) => (init.zone.clone(), init.x, init.y),
            None => (
                csv.zones
                    .first()
                    .map(|z| z.name.clone())
                    .unwrap_or_default(),
                0,
                0,
            ),
        };
        let (current_zone, player_x, player_y) = match spawn_override {
            Some((z, x, y)) => {
                let zone = if csv.zone(z).is_some() {
                    z.clone()
                } else {
                    init_zone
                };
                (zone, *x, *y)
            }
            None => (init_zone, init_x, init_y),
        };
        let mut event_enabled = BTreeMap::new();
        for ev in &csv.events {
            event_enabled.insert(
                ev.name.clone(),
                ev.initial_enabled && !disabled_events.contains(&ev.name),
            );
        }
        let mut state = Self {
            script_stem,
            obj_path,
            csv,
            time_of_day,
            current_zone,
            player_x,
            player_y,
            event_enabled,
            active_scene: None,
        };
        state.evaluate_zone_auto_triggers();
        state
    }

    pub fn is_event_enabled(&self, event_name: &str) -> bool {
        self.event_enabled.get(event_name).copied().unwrap_or(false)
    }

    /// Returns `(bg_gim_stem, fg_gim_stem)` for `zone` at the hub's current `time_of_day`.
    pub fn zone_gim_stems(&self, zone: &str) -> (Option<String>, Option<String>) {
        let Some(z) = self.csv.zone(zone) else {
            return (None, None);
        };
        let (bg, fg) = z.bg_fg_for_time(self.time_of_day);
        (
            TownMapZone::zone_image_to_gim_stem(bg),
            TownMapZone::zone_image_to_gim_stem(fg),
        )
    }

    /// Returns `(bg_gim_stem, fg_gim_stem)` for `self.current_zone` at `self.time_of_day`.
    pub fn current_zone_gim_stems(&self) -> (Option<String>, Option<String>) {
        self.zone_gim_stems(&self.current_zone)
    }

    /// Evaluates enabled `auto_trigger` events in `self.current_zone` within radius of the player.
    pub fn evaluate_zone_auto_triggers(&mut self) {
        for _ in 0..16 {
            if self.active_scene.is_some() {
                break;
            }
            let matched = self.csv.events.iter().find(|ev| {
                if !self.is_event_enabled(&ev.name)
                    || !ev.auto_trigger
                    || ev.zone != self.current_zone
                    || ev.effects.is_empty()
                {
                    return false;
                }
                let dx = i64::from(self.player_x) - i64::from(ev.x);
                let dy = i64::from(self.player_y) - i64::from(ev.y);
                let r = i64::from(ev.radius.max(1));
                dx * dx + dy * dy <= r * r
            });
            let Some(ev) = matched else {
                break;
            };
            let ev_name = ev.name.clone();
            let ev_zone = ev.zone.clone();
            let ev_x = ev.x;
            let ev_y = ev.y;
            let ev_persistent = ev.persistent;
            let ev_actor_label = ev
                .actor
                .as_ref()
                .map(|a| a.chara_name.clone())
                .unwrap_or_default();
            let effects = ev.effects.clone();

            if !ev_persistent {
                self.event_enabled.insert(ev_name.clone(), false);
            }

            // Leading `EventToggle` effects apply immediately (e.g. `_a163aaa0` before `SCENE`).
            let mut idx = 0usize;
            while let Some(TownMapEffect::EventToggle {
                event_name,
                enabled,
            }) = effects.get(idx)
            {
                self.event_enabled.insert(event_name.clone(), *enabled);
                idx += 1;
            }
            let remaining: Vec<TownMapEffect> = effects.into_iter().skip(idx).collect();

            if let Some(TownMapEffect::Scene { scene_name }) = remaining.first() {
                if let Some(scene) = self.csv.scene(scene_name).cloned() {
                    if !scene.zone.is_empty() {
                        self.current_zone = scene.zone.clone();
                    }
                    let actors_label = format_unique_actors(&scene.actors);
                    let mut queued_effects = scene.effects;
                    queued_effects.extend(remaining.into_iter().skip(1));
                    self.active_scene = Some(ActiveTownMapScene {
                        event_name: ev_name,
                        scene_name: scene.name,
                        zone: self.current_zone.clone(),
                        actors_label,
                        x: ev_x,
                        y: ev_y,
                        remaining_secs: 2.2,
                        queued_effects,
                    });
                }
                break;
            }
            if remaining
                .iter()
                .any(|e| matches!(e, TownMapEffect::Exit { .. }))
            {
                self.active_scene = Some(ActiveTownMapScene {
                    event_name: ev_name,
                    scene_name: String::new(),
                    zone: ev_zone,
                    actors_label: ev_actor_label,
                    x: ev_x,
                    y: ev_y,
                    remaining_secs: 1.6,
                    queued_effects: remaining,
                });
                break;
            }
            if let Some(TownMapEffect::Jump { zone, x, y, .. }) = remaining.first() {
                self.current_zone = zone.clone();
                self.player_x = *x;
                self.player_y = *y;
            }
        }
    }

    /// Executes an event or scene effect sequence, pausing on `Scene` or returning on `Exit`.
    pub fn run_effects(
        &mut self,
        event_name: &str,
        x: i32,
        y: i32,
        effects: Vec<TownMapEffect>,
    ) -> ToradoraMapAction {
        let mut iter = effects.into_iter();
        while let Some(effect) = iter.next() {
            match effect {
                TownMapEffect::EventToggle {
                    event_name,
                    enabled,
                } => {
                    self.event_enabled.insert(event_name, enabled);
                }
                TownMapEffect::Jump { zone, x, y, .. } => {
                    self.current_zone = zone;
                    self.player_x = x;
                    self.player_y = y;
                }
                TownMapEffect::Scene { scene_name } => {
                    if let Some(scene) = self.csv.scene(&scene_name).cloned() {
                        if !scene.zone.is_empty() {
                            self.current_zone = scene.zone.clone();
                        }
                        let actors_label = format_unique_actors(&scene.actors);
                        let mut queued_effects = scene.effects;
                        queued_effects.extend(iter);
                        self.active_scene = Some(ActiveTownMapScene {
                            event_name: event_name.to_string(),
                            scene_name: scene.name,
                            zone: self.current_zone.clone(),
                            actors_label,
                            x,
                            y,
                            remaining_secs: 2.2,
                            queued_effects,
                        });
                        return ToradoraMapAction::StayInHub;
                    }
                }
                TownMapEffect::Exit { script_stem } => {
                    return ToradoraMapAction::ExitToScript(script_stem);
                }
            }
        }
        self.evaluate_zone_auto_triggers();
        ToradoraMapAction::StayInHub
    }

    /// Finishes the currently displayed trigger scene and runs its queued effects.
    pub fn complete_active_scene(&mut self) -> ToradoraMapAction {
        let Some(sc) = self.active_scene.take() else {
            return ToradoraMapAction::StayInHub;
        };
        self.run_effects(&sc.event_name, sc.x, sc.y, sc.queued_effects)
    }

    /// Manually activates an enabled map event by name during free-roam exploration.
    pub fn trigger_event(&mut self, event_key: &str) -> ToradoraMapAction {
        let Some(ev) = self
            .csv
            .events
            .iter()
            .find(|ev| ev.name == event_key && self.is_event_enabled(&ev.name))
            .cloned()
        else {
            return ToradoraMapAction::StayInHub;
        };
        self.current_zone = ev.zone;
        self.player_x = ev.x;
        self.player_y = ev.y;
        if !ev.persistent {
            self.event_enabled.insert(ev.name.clone(), false);
        }
        self.run_effects(&ev.name, ev.x, ev.y, ev.effects)
    }

    /// Builds the `MapSelectPresentation` view model for either trigger-scene or exploration mode.
    pub fn build_map_select_presentation(
        &self,
        selected_hint: usize,
        resolve_script_id: impl Fn(&str) -> Option<usize>,
    ) -> MapSelectPresentation {
        if let Some(ref sc) = self.active_scene {
            let exit_stem = sc.queued_effects.iter().find_map(|e| match e {
                TownMapEffect::Exit { script_stem } => Some(script_stem.clone()),
                _ => None,
            });
            let target_script_id = exit_stem.as_deref().and_then(&resolve_script_id);
            return MapSelectPresentation {
                map_id: self.script_stem.clone(),
                hide_flags: Vec::new(),
                places: vec![MapSelectPlaceView {
                    raw_index: 0,
                    map_name: sc.zone.clone(),
                    place_name: sc.event_name.clone(),
                    x: sc.x,
                    y: sc.y,
                    script_stem: exit_stem.unwrap_or_default(),
                    chara_image: String::new(),
                    scale: 1.0,
                    target_script_id,
                    place_id: None,
                    event_key: Some(sc.event_name.clone()),
                    is_jump: false,
                }],
                selected: 0,
                toradora_hub: Some(ToradoraMapSelectMeta {
                    current_zone: sc.zone.clone(),
                    trigger_scene_title: Some(sc.event_name.clone()),
                    trigger_scene_actors: sc.actors_label.clone(),
                }),
            };
        }

        let companions: Vec<_> = self
            .csv
            .events
            .iter()
            .filter(|ev| self.is_event_enabled(&ev.name) && ev.effects.is_empty())
            .collect();

        let mut rows: Vec<(bool, bool, usize, MapSelectPlaceView)> = Vec::new();
        for (orig_idx, ev) in self.csv.events.iter().enumerate() {
            if !self.is_event_enabled(&ev.name) || ev.effects.is_empty() {
                continue;
            }
            let primary_label = if ev.name.is_ascii() {
                ev.actor
                    .as_ref()
                    .map(|a| a.chara_name.as_str())
                    .filter(|c| !c.is_empty())
                    .unwrap_or(&ev.name)
            } else {
                &ev.name
            };
            let mut label_parts = vec![primary_label.to_string()];
            for comp in &companions {
                if comp.zone == ev.zone && comp.x == ev.x && comp.y == ev.y {
                    let comp_label = if comp.name.is_ascii() {
                        comp.actor
                            .as_ref()
                            .map(|a| a.chara_name.as_str())
                            .filter(|c| !c.is_empty())
                            .unwrap_or(&comp.name)
                    } else {
                        &comp.name
                    };
                    if !label_parts.iter().any(|existing| existing == comp_label) {
                        label_parts.push(comp_label.to_string());
                    }
                }
            }
            let display_label = label_parts.join("・");
            let is_jump = ev
                .effects
                .iter()
                .all(|e| matches!(e, TownMapEffect::Jump { .. }));
            let exit_stem = ev
                .effects
                .iter()
                .find_map(|e| match e {
                    TownMapEffect::Exit { script_stem } => Some(script_stem.clone()),
                    _ => None,
                })
                .or_else(|| {
                    ev.effects.iter().find_map(|e| {
                        let TownMapEffect::Scene { scene_name } = e else {
                            return None;
                        };
                        self.csv.scene(scene_name).and_then(|sc| {
                            sc.effects.iter().find_map(|se| match se {
                                TownMapEffect::Exit { script_stem } => Some(script_stem.clone()),
                                _ => None,
                            })
                        })
                    })
                });
            let target_script_id = exit_stem.as_deref().and_then(&resolve_script_id);
            let chara_image = ev
                .actor
                .as_ref()
                .map(|a| a.chara_name.clone())
                .unwrap_or_default();
            rows.push((
                is_jump,
                ev.zone != self.current_zone,
                orig_idx,
                MapSelectPlaceView {
                    raw_index: orig_idx,
                    map_name: ev.zone.clone(),
                    place_name: display_label,
                    x: ev.x,
                    y: ev.y,
                    script_stem: exit_stem.unwrap_or_default(),
                    chara_image,
                    scale: 1.0,
                    target_script_id,
                    place_id: None,
                    event_key: Some(ev.name.clone()),
                    is_jump,
                },
            ));
        }
        // Prioritize non-JUMP events first (avoiding persistent door loops), then current zone, then CSV order.
        rows.sort_by_key(|(is_jump, other_zone, orig_idx, _)| (*is_jump, *other_zone, *orig_idx));
        let places: Vec<MapSelectPlaceView> = rows.into_iter().map(|(_, _, _, p)| p).collect();
        let selected = selected_hint.min(places.len().saturating_sub(1));
        MapSelectPresentation {
            map_id: self.script_stem.clone(),
            hide_flags: Vec::new(),
            places,
            selected,
            toradora_hub: Some(ToradoraMapSelectMeta {
                current_zone: self.current_zone.clone(),
                trigger_scene_title: None,
                trigger_scene_actors: String::new(),
            }),
        }
    }

    /// Exports deterministic save state suitable for `SaveSnapshot` JSON round-trips.
    pub fn to_saved(&self, selected: usize) -> SavedToradoraMapState {
        SavedToradoraMapState {
            current_zone: self.current_zone.clone(),
            player_x: self.player_x,
            player_y: self.player_y,
            event_enabled: self
                .event_enabled
                .iter()
                .map(|(k, v)| (k.clone(), *v))
                .collect(),
            active_scene: self
                .active_scene
                .as_ref()
                .map(|sc| SavedToradoraActiveScene {
                    event_name: sc.event_name.clone(),
                    scene_name: sc.scene_name.clone(),
                    zone: sc.zone.clone(),
                    actors_label: sc.actors_label.clone(),
                    x: sc.x,
                    y: sc.y,
                    remaining_ms: (sc.remaining_secs.max(0.0) * 1000.0).round() as u32,
                    queued_effects: sc
                        .queued_effects
                        .iter()
                        .map(saved_effect_from_csv)
                        .collect(),
                }),
            selected,
        }
    }

    /// Reconstructs live hub state from a parsed CSV and persisted `SavedToradoraMapState`.
    pub fn from_saved(
        script_stem: String,
        obj_path: String,
        csv: TownMapCsv,
        saved: &SavedToradoraMapState,
    ) -> Self {
        let time_of_day = csv.init.as_ref().map_or(0, |i| i.time_of_day);
        let event_enabled: BTreeMap<String, bool> = saved.event_enabled.iter().cloned().collect();
        let active_scene = saved.active_scene.as_ref().map(|sc| ActiveTownMapScene {
            event_name: sc.event_name.clone(),
            scene_name: sc.scene_name.clone(),
            zone: sc.zone.clone(),
            actors_label: sc.actors_label.clone(),
            x: sc.x,
            y: sc.y,
            remaining_secs: sc.remaining_ms as f32 / 1000.0,
            queued_effects: sc
                .queued_effects
                .iter()
                .map(csv_effect_from_saved)
                .collect(),
        });
        Self {
            script_stem,
            obj_path,
            csv,
            time_of_day,
            current_zone: saved.current_zone.clone(),
            player_x: saved.player_x,
            player_y: saved.player_y,
            event_enabled,
            active_scene,
        }
    }
}

fn format_unique_actors(actors: &[(String, String)]) -> String {
    let mut unique: Vec<&str> = Vec::new();
    for (name, _) in actors {
        let trimmed = name.trim();
        if !trimmed.is_empty() && !unique.contains(&trimmed) {
            unique.push(trimmed);
        }
    }
    unique.join("・")
}

fn saved_effect_from_csv(effect: &TownMapEffect) -> SavedToradoraMapEffect {
    match effect {
        TownMapEffect::Exit { script_stem } => SavedToradoraMapEffect::Exit {
            script_stem: script_stem.clone(),
        },
        TownMapEffect::Scene { scene_name } => SavedToradoraMapEffect::Scene {
            scene_name: scene_name.clone(),
        },
        TownMapEffect::EventToggle {
            event_name,
            enabled,
        } => SavedToradoraMapEffect::EventToggle {
            event_name: event_name.clone(),
            enabled: *enabled,
        },
        TownMapEffect::Jump {
            zone,
            x,
            y,
            facing_deg,
        } => SavedToradoraMapEffect::Jump {
            zone: zone.clone(),
            x: *x,
            y: *y,
            facing_deg: *facing_deg,
        },
    }
}

fn csv_effect_from_saved(effect: &SavedToradoraMapEffect) -> TownMapEffect {
    match effect {
        SavedToradoraMapEffect::Exit { script_stem } => TownMapEffect::Exit {
            script_stem: script_stem.clone(),
        },
        SavedToradoraMapEffect::Scene { scene_name } => TownMapEffect::Scene {
            scene_name: scene_name.clone(),
        },
        SavedToradoraMapEffect::EventToggle {
            event_name,
            enabled,
        } => TownMapEffect::EventToggle {
            event_name: event_name.clone(),
            enabled: *enabled,
        },
        SavedToradoraMapEffect::Jump {
            zone,
            x,
            y,
            facing_deg,
        } => TownMapEffect::Jump {
            zone: zone.clone(),
            x: *x,
            y: *y,
            facing_deg: *facing_deg,
        },
    }
}
