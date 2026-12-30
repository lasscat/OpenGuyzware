//! Interactive in-game Gen 3.0 PS3 (*Oreimo Happy End*, `BLJS-10238`) Calendar & SNS
//! Progression Hub.
//!
//! On PS3 hardware, route chapters (`BST_*0000..0019`) and mini-events (`FMINIS_*`, `HMINIA_*`,
//! `JMINIBCH_*`) end in `WAIT 1` / EOF and hand control back to the weekly SNS & Calendar hub
//! rather than chaining directly via `OP 703`. This module bridges those script completions into
//! a playable Calendar + SNS + Mini-Event hub persisted in [`crate::save::SavedGen3State`].

use std::collections::BTreeMap;

use ogw_gfx::{
    push_panel_box, QuadCommand, UiHitRect, HIT_ACTION_A, HIT_ACTION_B, HIT_ACTION_C, HIT_BACK,
    VIRTUAL_HEIGHT, VIRTUAL_WIDTH,
};
use ogw_script::{SnsRecordKind, VarScope};
use ogw_vfs::EngineGeneration;

use super::{AudioOutputBackend, PlayerAction, PlayerOverlayMode, VnPlayerCore};
use crate::assets::UiSfxKind;
use crate::gen3_catalog::Gen3SnsRouteCatalog;

const HEROINE_ROUTES: [(&str, &str, [&str; 3]); 5] = [
    ("Kirino", "KIRI", ["Imouto", "Education", "Otaku"]),
    ("Kuroneko", "KURO", ["Chuuni", "Angel", "Home"]),
    ("Ayase", "AYAS", ["Pure", "One-Hit", "Pro"]),
    ("Kanako", "KANA", ["W-Kanako", "World", "Underdog"]),
    ("Manami", "MANA", ["Diva", "Retro", "Healing"]),
];

/// Hit-rect index namespace for the Gen 3.0 Progression Hub UI.
const HUB_HIT_EVENT_BASE: usize = 0; // 0..64: left-column events (0 = next main story, 1.. = mini-events)
const HUB_HIT_SNS_BASE: usize = 100; // 100..164: right-column SNS threads
const HUB_HIT_REPLY_GOOD: usize = HIT_ACTION_A;
const HUB_HIT_REPLY_STICK: usize = HIT_ACTION_B;
const HUB_HIT_REPLY_PASS: usize = HIT_ACTION_C;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Gen3HubPane {
    #[default]
    Events,
    Sns,
}

#[derive(Debug, Clone)]
pub(super) struct Gen3HubUiState {
    pub(super) pane: Gen3HubPane,
    pub(super) event_selected: usize,
    pub(super) sns_selected: usize,
    pub(super) reply_selected: usize,
    pub(super) last_reply_preview: Option<(String, String)>,
    pub(super) cached_route_idx: Option<usize>,
    pub(super) cached_events: Vec<Gen3HubEventItem>,
    pub(super) cached_threads: Vec<Gen3HubSnsThread>,
    pub(super) cache_dirty: bool,
}

impl Default for Gen3HubUiState {
    fn default() -> Self {
        Self {
            pane: Gen3HubPane::default(),
            event_selected: 0,
            sns_selected: 0,
            reply_selected: 0,
            last_reply_preview: None,
            cached_route_idx: None,
            cached_events: Vec::new(),
            cached_threads: Vec::new(),
            cache_dirty: true,
        }
    }
}

impl Gen3HubUiState {
    pub(super) fn invalidate_cache(&mut self) {
        self.cache_dirty = true;
    }
}

#[derive(Debug, Clone)]
pub(super) struct Gen3HubEventItem {
    pub(super) script_id: usize,
    pub(super) script_stem: String,
    pub(super) is_main_story: bool,
    pub(super) year: u16,
    pub(super) month: u8,
    pub(super) day: u8,
    pub(super) label: String,
}

#[derive(Debug, Clone)]
pub(super) struct Gen3HubSnsThread {
    pub(super) thread_id: String,
    pub(super) speaker: String,
    pub(super) prompt_text: String,
    pub(super) good_reply: Option<String>,
    pub(super) stick_reply: Option<String>,
    pub(super) pass_reply: Option<String>,
    pub(super) chosen_reply: Option<u8>,
}

fn route_index_from_stem(stem: &str) -> Option<usize> {
    let up = stem.to_ascii_uppercase();
    if up.contains("KIRI") {
        Some(0)
    } else if up.contains("KURO") {
        Some(1)
    } else if up.contains("AYAS") {
        Some(2)
    } else if up.contains("KANA") {
        Some(3)
    } else if up.contains("MANA") {
        Some(4)
    } else {
        None
    }
}

fn is_gen3_ending_or_non_hub_stem(stem: &str) -> bool {
    let up = stem.trim().to_ascii_uppercase();
    up.is_empty()
        || up == "APR_NONE0000"
        || up.starts_with("EDB_")
        || up.starts_with("EDG_")
        || up.starts_with("EDT_")
        || up.starts_with("KINSTALL")
}

fn is_gen3_mini_event_stem(stem: &str) -> bool {
    let up = stem.trim().to_ascii_uppercase();
    up.starts_with("FMINIS")
        || up.starts_with("GMINISCH")
        || up.starts_with("HMINIA")
        || up.starts_with("IMINIACH")
        || up.starts_with("JMINIBCH")
}

/// Maps `DSCH_XXXX000N` <-> `BST_XXXX000N` sibling key so completing either marks the chapter done.
fn chapter_slot_key(stem: &str) -> String {
    let up = stem.trim().to_ascii_uppercase();
    if let Some(rest) = up.strip_prefix("DSCH_") {
        format!("CH_{rest}")
    } else if let Some(rest) = up.strip_prefix("BST_") {
        format!("CH_{rest}")
    } else {
        up
    }
}

fn month_in_window(month: u8, start: u8, end: u8) -> bool {
    if start == 0 || end == 0 {
        return true;
    }
    if start <= end {
        (start..=end).contains(&month)
    } else {
        // Year wrap (e.g. Nov..Jan -> 11..12 or 1)
        month >= start || month <= end
    }
}

impl VnPlayerCore {
    /// Returns the active Gen 3.0 heroine route index (`0..=4`) inferred from `OP 1016`,
    /// VM `L[400]` (`VL_ROOT_FLAG`), or the current script stem.
    pub(super) fn resolve_gen3_route_index(&self) -> Option<usize> {
        if let Some(r) = self.runtime.state().gen3.active_route_id {
            if (0..=4).contains(&r) {
                return Some(r as usize);
            }
        }
        let l400 = self.runtime.vm().get_var(VarScope::Local, 400);
        if (0..=4).contains(&l400) {
            // Distinguish default uninitialized `0` from an explicit route by checking script stem first.
            let sid = self.runtime.vm().state().script_id;
            if let Some(stem) = self
                .runtime
                .host()
                .resolved_scripts()
                .get(sid)
                .map(|r| r.stem.as_str())
            {
                if let Some(from_stem) = route_index_from_stem(stem) {
                    return Some(from_stem);
                }
            }
            if l400 > 0 {
                return Some(l400 as usize);
            }
        }
        let sid = self.runtime.vm().state().script_id;
        self.runtime
            .host()
            .resolved_scripts()
            .get(sid)
            .and_then(|r| route_index_from_stem(&r.stem))
    }

    /// Returns `true` when a `RuntimeBlock::Halted` Gen 3.0 story/mini-event script should
    /// transition into the interactive Calendar/SNS Progression Hub instead of `TitleMenu`.
    pub(super) fn should_enter_gen3_hub_on_halt(&self) -> bool {
        if self.runtime.host().generation() != EngineGeneration::Gen3_0 {
            return false;
        }
        let sid = self.runtime.vm().state().script_id;
        let Some(stem) = self
            .runtime
            .host()
            .resolved_scripts()
            .get(sid)
            .map(|r| r.stem.as_str())
        else {
            return false;
        };
        if is_gen3_ending_or_non_hub_stem(stem) {
            return false;
        }
        let Some(route_idx) = self.resolve_gen3_route_index() else {
            return false;
        };
        let has_event_list = self
            .runtime
            .host()
            .tables()
            .gen3_event_lists
            .get(route_idx)
            .is_some_and(|el| !el.entries.is_empty());
        let has_sns = self
            .gen3_sns_catalog
            .as_ref()
            .and_then(|c| c.routes.get(route_idx))
            .is_some_and(|r| !r.posts.is_empty() || !r.b_event_triggers.is_empty());
        has_event_list || has_sns
    }

    /// Transitions from a completed Gen 3.0 ADV script into the interactive Calendar / SNS
    /// Progression Hub, recording script completion and granting mini-event stat rewards.
    pub(super) fn enter_gen3_hub(&mut self, audio: &mut impl AudioOutputBackend) {
        self.ensure_gen3_catalogs_loaded();
        let route_idx = self.resolve_gen3_route_index().unwrap_or(0);
        let sid = self.runtime.vm().state().script_id;
        let finished_stem = self
            .runtime
            .host()
            .resolved_scripts()
            .get(sid)
            .map(|r| r.stem.clone())
            .unwrap_or_default();
        let finished_up = finished_stem.trim().to_ascii_uppercase();

        let is_new_completion = if !finished_up.is_empty() {
            let prog = &mut self.runtime.host_mut().state.gen3.progression;
            let inserted_raw = prog.completed_scripts.insert(finished_up.clone());
            prog.completed_scripts
                .insert(chapter_slot_key(&finished_up));
            inserted_raw
        } else {
            false
        };

        // Award stat & view progress when returning from a completed mini-event.
        if is_new_completion && is_gen3_mini_event_stem(&finished_up) {
            let p1 = self.runtime.vm().get_var(VarScope::Local, 500) + 12;
            let p2 = self.runtime.vm().get_var(VarScope::Local, 501) + 12;
            let p3 = self.runtime.vm().get_var(VarScope::Local, 502) + 12;
            let fav = self.runtime.vm().get_var(VarScope::Local, 503) + 8;
            let views_k = self.runtime.vm().get_var(VarScope::Local, 504) + 2;
            self.runtime.vm_mut().set_var(VarScope::Local, 500, p1);
            self.runtime.vm_mut().set_var(VarScope::Local, 501, p2);
            self.runtime.vm_mut().set_var(VarScope::Local, 502, p3);
            self.runtime.vm_mut().set_var(VarScope::Local, 503, fav);
            self.runtime.vm_mut().set_var(VarScope::Local, 504, views_k);
        }

        // Sync active route & calendar date.
        self.runtime.host_mut().state.gen3.active_route_id = Some(route_idx as i32);
        self.runtime
            .vm_mut()
            .set_var(VarScope::Local, 400, route_idx as i32);

        let next_main = self.next_gen3_main_story_event(route_idx);
        {
            let prog = &mut self.runtime.host_mut().state.gen3.progression;
            prog.hub_active = true;
            if prog.year == 0 || prog.month == 0 {
                if let Some(ref ev) = next_main {
                    prog.year = ev.year;
                    prog.month = ev.month;
                    prog.day = ev.day;
                } else {
                    prog.year = 2013;
                    prog.month = 7;
                    prog.day = 29;
                }
            } else if !is_gen3_mini_event_stem(&finished_up) {
                if let Some(ref ev) = next_main {
                    prog.year = ev.year;
                    prog.month = ev.month;
                    prog.day = ev.day;
                }
            }
            if !prog.tutorial_seen {
                prog.tutorial_seen = true;
            }
        }

        audio.stop_voice();
        self.runtime.host_mut().state.active_voice_label = None;
        self.runtime.host_mut().state.reset_transient_overlays();
        self.runtime.host_mut().state.gen3.chat_mode = false;
        self.runtime.host_mut().state.gen3.chat_bg_slot = None;
        self.runtime.host_mut().state.gen3.chat_portrait_slot = None;
        self.runtime.host_mut().state.gen3.window_face_path = None;
        self.runtime.host_mut().state.gen3.window_face_texture = None;
        self.gen3_hub_ui.event_selected = 0;
        self.gen3_hub_ui.sns_selected = 0;
        self.gen3_hub_ui.reply_selected = 0;
        self.gen3_hub_ui.last_reply_preview = None;
        self.gen3_hub_ui.invalidate_cache();
        self.overlay_mode = PlayerOverlayMode::Gen3Hub;
        self.persist_system_save();
        if is_new_completion && is_gen3_mini_event_stem(&finished_up) {
            self.notify("Mini-event complete! Params & Views increased");
        }
    }

    fn effective_gen3_branch(&self) -> i32 {
        let l1 = self.runtime.vm().get_var(VarScope::Local, 1);
        if (1..=3).contains(&l1) {
            return l1;
        }
        let p1 = self.runtime.vm().get_var(VarScope::Local, 500);
        let p2 = self.runtime.vm().get_var(VarScope::Local, 501);
        let p3 = self.runtime.vm().get_var(VarScope::Local, 502);
        if p2 > p1 && p2 >= p3 {
            2
        } else if p3 > p1 && p3 > p2 {
            3
        } else {
            1
        }
    }

    fn event_condition_matches(&self, cond: &str) -> bool {
        let t = cond.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("ALL") {
            return true;
        }
        if let Some(rhs) = t.strip_prefix("?L1") {
            let val_str = rhs.trim().trim_start_matches("==").trim();
            if let Ok(want) = val_str.parse::<i32>() {
                return self.effective_gen3_branch() == want;
            }
        }
        true
    }

    /// Resolves the next uncompleted main-story chapter for `route_idx` (`0..=4`).
    pub(super) fn next_gen3_main_story_event(&self, route_idx: usize) -> Option<Gen3HubEventItem> {
        let completed = &self.runtime.state().gen3.progression.completed_scripts;
        let host = self.runtime.host();
        let (_, code, _) = HEROINE_ROUTES.get(route_idx).copied()?;

        if let Some(ev_list) = host.tables().gen3_event_lists.get(route_idx) {
            for e in &ev_list.entries {
                let raw_stem = e
                    .script_stem
                    .trim()
                    .trim_end_matches(".txt")
                    .trim_end_matches(".TXT")
                    .to_string();
                let up = raw_stem.to_ascii_uppercase();
                if up.is_empty() || up == "APR_NONE0000" || up.ends_with("0000") {
                    continue;
                }
                if !self.event_condition_matches(&e.tag) {
                    continue;
                }
                let slot_key = chapter_slot_key(&up);
                if completed.contains(&up) || completed.contains(&slot_key) {
                    continue;
                }
                // Normalize `EventList_01_KIR.csv` (`BST_KIRI0001..0004`) to launch its matching
                // `DSCH_KIRI0001..0004` intro when available (which chains directly into `BST_*`).
                let launch_stem = if let Some(rest) = up.strip_prefix("BST_") {
                    let dsch = format!("DSCH_{rest}");
                    if host.find_script_flexible(&dsch).is_some() {
                        dsch
                    } else {
                        raw_stem.clone()
                    }
                } else {
                    raw_stem.clone()
                };
                if let Some(script_id) = host.find_script_flexible(&launch_stem) {
                    let label = self.gen3_scene_title_for_stem(&launch_stem);
                    return Some(Gen3HubEventItem {
                        script_id,
                        script_stem: launch_stem,
                        is_main_story: true,
                        year: e.year as u16,
                        month: e.month as u8,
                        day: e.day as u8,
                        label,
                    });
                }
            }
        }

        // Fallback finale chapter (`DSCH_<CODE>0009` / `0014` / `0019`) if the last EventList entry
        // didn't directly `JMP_SCRIPT` into the finale.
        let branch = self.effective_gen3_branch();
        let finale_num = match branch {
            2 => "0014",
            3 => "0019",
            _ => "0009",
        };
        for prefix in ["DSCH", "BST"] {
            let stem = format!("{prefix}_{code}{finale_num}");
            let slot_key = chapter_slot_key(&stem);
            if !completed.contains(&stem) && !completed.contains(&slot_key) {
                if let Some(script_id) = host.find_script_flexible(&stem) {
                    let label = self.gen3_scene_title_for_stem(&stem);
                    return Some(Gen3HubEventItem {
                        script_id,
                        script_stem: stem,
                        is_main_story: true,
                        year: 2014,
                        month: 2,
                        day: 1,
                        label,
                    });
                }
            }
        }
        None
    }

    fn gen3_scene_title_for_stem(&self, stem: &str) -> String {
        let target_key = chapter_slot_key(stem);
        let up = stem.to_ascii_uppercase();
        if let Some(ref sl) = self.runtime.host().tables().gen3_scene_list {
            for e in &sl.entries {
                let s = e
                    .script_filename
                    .rsplit('/')
                    .next()
                    .unwrap_or(&e.script_filename)
                    .trim_end_matches(".txt")
                    .trim_end_matches(".TXT")
                    .trim_end_matches(".obj")
                    .trim_end_matches(".OBJ")
                    .to_ascii_uppercase();
                if (s == up || chapter_slot_key(&s) == target_key) && !e.title.trim().is_empty() {
                    return e.title.trim().to_string();
                }
            }
        }
        stem.to_string()
    }

    pub(super) fn build_gen3_hub_events(&self, route_idx: usize) -> Vec<Gen3HubEventItem> {
        let mut out = Vec::new();
        if let Some(main_ev) = self.next_gen3_main_story_event(route_idx) {
            out.push(main_ev);
        }
        let completed = &self.runtime.state().gen3.progression.completed_scripts;
        let cur_month = self.runtime.state().gen3.progression.month;
        let host = self.runtime.host();
        if let Some(route) = self
            .gen3_sns_catalog
            .as_ref()
            .and_then(|c| c.routes.get(route_idx))
        {
            let mut seen = std::collections::BTreeSet::new();
            for trig in route
                .sa_event_triggers
                .iter()
                .chain(route.b_event_triggers.iter())
            {
                if !month_in_window(cur_month, trig.start_month, trig.end_month) {
                    continue;
                }
                let raw = trig
                    .event_script_stem
                    .trim()
                    .trim_end_matches(".txt")
                    .trim_end_matches(".TXT");
                let up = raw.to_ascii_uppercase();
                if up.is_empty() || completed.contains(&up) || !seen.insert(up.clone()) {
                    continue;
                }
                if let Some(script_id) = host.find_script_flexible(&up) {
                    let label = self.gen3_scene_title_for_stem(&up);
                    out.push(Gen3HubEventItem {
                        script_id,
                        script_stem: up,
                        is_main_story: false,
                        year: self.runtime.state().gen3.progression.year.max(2013),
                        month: trig.start_month.max(cur_month),
                        day: trig.start_day.max(1),
                        label,
                    });
                    if out.len() >= 8 {
                        break;
                    }
                }
            }
        }
        out
    }

    pub(super) fn ensure_gen3_hub_cache(&mut self, route_idx: usize) {
        if !self.gen3_hub_ui.cache_dirty && self.gen3_hub_ui.cached_route_idx == Some(route_idx) {
            return;
        }
        let events = self.build_gen3_hub_events(route_idx);
        let threads = self.build_gen3_hub_sns_threads(route_idx);
        self.gen3_hub_ui.cached_route_idx = Some(route_idx);
        self.gen3_hub_ui.cached_events = events;
        self.gen3_hub_ui.cached_threads = threads;
        self.gen3_hub_ui.cache_dirty = false;
    }

    pub(super) fn build_gen3_hub_sns_threads(&self, route_idx: usize) -> Vec<Gen3HubSnsThread> {
        let Some(route) = self
            .gen3_sns_catalog
            .as_ref()
            .and_then(|c| c.routes.get(route_idx))
        else {
            return Vec::new();
        };
        let cur_month = self.runtime.state().gen3.progression.month;
        let replied = &self.runtime.state().gen3.progression.replied_sns_threads;
        collect_monthly_sns_threads(route, cur_month, replied)
    }

    pub(super) fn step_gen3_hub_scroll(&mut self, delta: isize) {
        let route_idx = self.resolve_gen3_route_index().unwrap_or(0);
        match self.gen3_hub_ui.pane {
            Gen3HubPane::Events => {
                let len = self.build_gen3_hub_events(route_idx).len();
                if len > 0 {
                    self.gen3_hub_ui.event_selected =
                        (self.gen3_hub_ui.event_selected as isize + delta).rem_euclid(len as isize)
                            as usize;
                }
            }
            Gen3HubPane::Sns => {
                let len = self.build_gen3_hub_sns_threads(route_idx).len();
                if len > 0 {
                    self.gen3_hub_ui.sns_selected = (self.gen3_hub_ui.sns_selected as isize + delta)
                        .rem_euclid(len as isize)
                        as usize;
                }
            }
        }
    }

    pub(super) fn handle_gen3_hub_action(
        &mut self,
        action: PlayerAction,
        audio: &mut impl AudioOutputBackend,
    ) {
        let route_idx = self.resolve_gen3_route_index().unwrap_or(0);
        let events = self.build_gen3_hub_events(route_idx);
        let threads = self.build_gen3_hub_sns_threads(route_idx);

        match action {
            PlayerAction::NavigateLeft => {
                if self.gen3_hub_ui.pane == Gen3HubPane::Sns {
                    if self.gen3_hub_ui.reply_selected > 0 {
                        self.gen3_hub_ui.reply_selected -= 1;
                    } else {
                        self.gen3_hub_ui.pane = Gen3HubPane::Events;
                    }
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
            }
            PlayerAction::NavigateRight => {
                if self.gen3_hub_ui.pane == Gen3HubPane::Events {
                    if !threads.is_empty() {
                        self.gen3_hub_ui.pane = Gen3HubPane::Sns;
                        self.gen3_hub_ui.reply_selected = 0;
                        self.play_ui_sfx(UiSfxKind::Cursor, audio);
                    }
                } else {
                    self.gen3_hub_ui.reply_selected = (self.gen3_hub_ui.reply_selected + 1) % 3;
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
            }
            PlayerAction::NavigateUp => {
                match self.gen3_hub_ui.pane {
                    Gen3HubPane::Events if !events.is_empty() => {
                        self.gen3_hub_ui.event_selected =
                            (self.gen3_hub_ui.event_selected + events.len() - 1) % events.len();
                    }
                    Gen3HubPane::Sns if !threads.is_empty() => {
                        self.gen3_hub_ui.sns_selected =
                            (self.gen3_hub_ui.sns_selected + threads.len() - 1) % threads.len();
                    }
                    _ => {}
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::NavigateDown => {
                match self.gen3_hub_ui.pane {
                    Gen3HubPane::Events if !events.is_empty() => {
                        self.gen3_hub_ui.event_selected =
                            (self.gen3_hub_ui.event_selected + 1) % events.len();
                    }
                    Gen3HubPane::Sns if !threads.is_empty() => {
                        self.gen3_hub_ui.sns_selected =
                            (self.gen3_hub_ui.sns_selected + 1) % threads.len();
                    }
                    _ => {}
                }
                self.play_ui_sfx(UiSfxKind::Cursor, audio);
            }
            PlayerAction::Advance => match self.gen3_hub_ui.pane {
                Gen3HubPane::Events => {
                    if let Some(ev) = events.get(self.gen3_hub_ui.event_selected).cloned() {
                        self.launch_gen3_hub_event(&ev, audio);
                    } else {
                        self.enter_title_screen(audio);
                    }
                }
                Gen3HubPane::Sns => {
                    if let Some(th) = threads.get(self.gen3_hub_ui.sns_selected).cloned() {
                        let choice = self.gen3_hub_ui.reply_selected as u8;
                        self.reply_to_gen3_sns_thread(&th, choice, audio);
                    }
                }
            },
            PlayerAction::CancelOrHideUi => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.enter_title_screen(audio);
            }
            PlayerAction::QuickSave => self.quick_save(),
            PlayerAction::QuickLoad => self.quick_load(audio),
            PlayerAction::ToggleSaveModal => {
                self.play_ui_sfx(UiSfxKind::Confirm, audio);
                self.open_save_slot_overlay(PlayerOverlayMode::Gen3Hub);
            }
            _ => {}
        }
    }

    pub(super) fn handle_gen3_hub_tap(
        &mut self,
        vx: f32,
        vy: f32,
        audio: &mut impl AudioOutputBackend,
    ) {
        let Some(hit) = self
            .choice_hit_rects
            .iter()
            .find(|r| r.contains(vx, vy))
            .copied()
        else {
            return;
        };
        let route_idx = self.resolve_gen3_route_index().unwrap_or(0);
        let events = self.build_gen3_hub_events(route_idx);
        let threads = self.build_gen3_hub_sns_threads(route_idx);

        match hit.index {
            HIT_BACK => {
                self.play_ui_sfx(UiSfxKind::Cancel, audio);
                self.enter_title_screen(audio);
            }
            HUB_HIT_REPLY_GOOD | HUB_HIT_REPLY_STICK | HUB_HIT_REPLY_PASS => {
                let choice = match hit.index {
                    HUB_HIT_REPLY_GOOD => 0,
                    HUB_HIT_REPLY_STICK => 1,
                    _ => 2,
                };
                self.gen3_hub_ui.pane = Gen3HubPane::Sns;
                self.gen3_hub_ui.reply_selected = usize::from(choice);
                if let Some(th) = threads.get(self.gen3_hub_ui.sns_selected).cloned() {
                    self.reply_to_gen3_sns_thread(&th, choice, audio);
                }
            }
            idx if (HUB_HIT_SNS_BASE..HUB_HIT_SNS_BASE + 64).contains(&idx) => {
                let ti = idx - HUB_HIT_SNS_BASE;
                if ti < threads.len() {
                    self.gen3_hub_ui.pane = Gen3HubPane::Sns;
                    self.gen3_hub_ui.sns_selected = ti;
                    self.play_ui_sfx(UiSfxKind::Cursor, audio);
                }
            }
            idx if idx < 64 => {
                if let Some(ev) = events.get(idx).cloned() {
                    self.gen3_hub_ui.pane = Gen3HubPane::Events;
                    self.gen3_hub_ui.event_selected = idx;
                    self.launch_gen3_hub_event(&ev, audio);
                }
            }
            _ => {}
        }
    }

    pub(super) fn reply_to_gen3_sns_thread(
        &mut self,
        thread: &Gen3HubSnsThread,
        choice: u8,
        audio: &mut impl AudioOutputBackend,
    ) {
        if self
            .runtime
            .state()
            .gen3
            .progression
            .replied_sns_threads
            .contains_key(&thread.thread_id)
        {
            self.play_ui_sfx(UiSfxKind::Cancel, audio);
            self.notify("Already replied to this SNS post");
            return;
        }
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        let (d1, d2, d3, dfav, dviews, reply_text) = match choice {
            0 => (
                25,
                5,
                0,
                10,
                2,
                thread
                    .good_reply
                    .clone()
                    .unwrap_or_else(|| "Liked! Fans loved the update!".into()),
            ),
            1 => (
                5,
                25,
                15,
                8,
                2,
                thread
                    .stick_reply
                    .clone()
                    .unwrap_or_else(|| "Tsukkomi landed! Buzz is rising!".into()),
            ),
            _ => (
                0,
                5,
                25,
                4,
                1,
                thread
                    .pass_reply
                    .clone()
                    .unwrap_or_else(|| "Let the thread play out naturally.".into()),
            ),
        };
        let p1 = self.runtime.vm().get_var(VarScope::Local, 500) + d1;
        let p2 = self.runtime.vm().get_var(VarScope::Local, 501) + d2;
        let p3 = self.runtime.vm().get_var(VarScope::Local, 502) + d3;
        let fav = self.runtime.vm().get_var(VarScope::Local, 503) + dfav;
        let views_k = self.runtime.vm().get_var(VarScope::Local, 504) + dviews;
        self.runtime.vm_mut().set_var(VarScope::Local, 500, p1);
        self.runtime.vm_mut().set_var(VarScope::Local, 501, p2);
        self.runtime.vm_mut().set_var(VarScope::Local, 502, p3);
        self.runtime.vm_mut().set_var(VarScope::Local, 503, fav);
        self.runtime.vm_mut().set_var(VarScope::Local, 504, views_k);
        self.runtime
            .host_mut()
            .state
            .gen3
            .progression
            .replied_sns_threads
            .insert(thread.thread_id.clone(), choice);
        self.gen3_hub_ui.invalidate_cache();
        self.gen3_hub_ui.last_reply_preview = Some((thread.speaker.clone(), reply_text));
        self.notify(format!(
            "SNS Reply: P1={p1} P2={p2} P3={p3} Views={}k",
            views_k.max(0)
        ));
    }

    pub(super) fn launch_gen3_hub_event(
        &mut self,
        ev: &Gen3HubEventItem,
        audio: &mut impl AudioOutputBackend,
    ) {
        self.play_ui_sfx(UiSfxKind::Confirm, audio);
        if ev.is_main_story {
            let prog = &mut self.runtime.host_mut().state.gen3.progression;
            prog.year = ev.year;
            prog.month = ev.month;
            prog.day = ev.day;
            // Ensure steady monthly view/param momentum so normal route progression clears
            // view checks (e.g. `BST_*0002` `?L504 < 4`) without forcing mandatory grinding.
            let views_k = self.runtime.vm().get_var(VarScope::Local, 504);
            let next_views = (views_k + 2).max(if ev.month >= 8 || ev.year >= 2014 {
                4
            } else {
                2
            });
            self.runtime
                .vm_mut()
                .set_var(VarScope::Local, 504, next_views);
        }
        self.runtime.host_mut().state.gen3.progression.hub_active = false;
        self.reset_player_transient_visual_state();
        match self.runtime.start_script_id(ev.script_id) {
            Ok(()) => {
                self.overlay_mode = PlayerOverlayMode::InGame;
                let _ = self.runtime.update(0.016);
                self.dispatch_audio(audio);
            }
            Err(err) => self.notify(format!("Failed to start {}: {err}", ev.script_stem)),
        }
    }

    pub(super) fn render_gen3_hub_overlay(
        &mut self,
        ui_quads: &mut Vec<QuadCommand>,
        vp_scale: f32,
    ) {
        self.ensure_gen3_catalogs_loaded();
        let route_idx = self.resolve_gen3_route_index().unwrap_or(0);
        let (hero_name, _, param_names) = HEROINE_ROUTES[route_idx.min(4)];
        self.ensure_gen3_hub_cache(route_idx);
        if !self.gen3_hub_ui.cached_events.is_empty()
            && self.gen3_hub_ui.event_selected >= self.gen3_hub_ui.cached_events.len()
        {
            self.gen3_hub_ui.event_selected = 0;
        }
        if !self.gen3_hub_ui.cached_threads.is_empty()
            && self.gen3_hub_ui.sns_selected >= self.gen3_hub_ui.cached_threads.len()
        {
            self.gen3_hub_ui.sns_selected = 0;
        }
        let events = &self.gen3_hub_ui.cached_events;
        let threads = &self.gen3_hub_ui.cached_threads;

        let prog_year = self.runtime.state().gen3.progression.year;
        let prog_month = self.runtime.state().gen3.progression.month;
        let prog_day = self.runtime.state().gen3.progression.day;
        let p1 = self.runtime.vm().get_var(VarScope::Local, 500);
        let p2 = self.runtime.vm().get_var(VarScope::Local, 501);
        let p3 = self.runtime.vm().get_var(VarScope::Local, 502);
        let fav = self.runtime.vm().get_var(VarScope::Local, 503);
        let views_k = self.runtime.vm().get_var(VarScope::Local, 504).max(0);
        let views_o = self.runtime.vm().get_var(VarScope::Local, 505).max(0);

        // Backdrop
        ui_quads.push(QuadCommand::solid_hud(
            [0.0, 0.0, VIRTUAL_WIDTH, VIRTUAL_HEIGHT],
            [0.04, 0.06, 0.12, 0.96],
        ));

        // Top status header
        let hdr = [10.0, 8.0, 460.0, 34.0];
        push_panel_box(
            ui_quads,
            hdr,
            [0.08, 0.12, 0.22, 0.96],
            [0.45, 0.72, 1.0, 0.80],
            1.0,
            0.30,
            true,
        );
        let date_str = format!(
            "{} Route  •  {:04}/{:02}/{:02}  •  Views: {}  •  Fav: {}",
            hero_name,
            prog_year.max(2013),
            prog_month.max(7),
            prog_day.max(1),
            views_k * 1000 + views_o,
            fav,
        );
        self.glyph_atlas.push_plain_text(
            ui_quads,
            &date_str,
            hdr[0] + 10.0,
            hdr[1] + 6.0,
            8.8,
            vp_scale,
            [0.94, 0.97, 1.0, 1.0],
            true,
        );
        let params_str = format!(
            "{}: {}   |   {}: {}   |   {}: {}",
            param_names[0], p1, param_names[1], p2, param_names[2], p3
        );
        self.glyph_atlas.push_plain_text(
            ui_quads,
            &params_str,
            hdr[0] + 10.0,
            hdr[1] + 20.0,
            7.6,
            vp_scale,
            [0.72, 0.88, 1.0, 0.95],
            true,
        );

        // Title Menu back button
        let back_rect = [408.0, 14.0, 54.0, 20.0];
        push_panel_box(
            ui_quads,
            back_rect,
            [0.14, 0.18, 0.30, 0.95],
            [0.60, 0.72, 0.92, 0.80],
            0.8,
            0.22,
            false,
        );
        self.glyph_atlas.push_plain_text(
            ui_quads,
            "Title",
            back_rect[0] + 16.0,
            back_rect[1] + 6.0,
            7.6,
            vp_scale,
            [0.92, 0.95, 1.0, 1.0],
            true,
        );
        self.choice_hit_rects.push(UiHitRect {
            index: HIT_BACK,
            rect: back_rect,
        });

        // Left pane: Main Story & Monthly Mini-Events
        let left = [10.0, 48.0, 212.0, 198.0];
        let left_active = self.gen3_hub_ui.pane == Gen3HubPane::Events;
        push_panel_box(
            ui_quads,
            left,
            [0.06, 0.09, 0.17, 0.95],
            if left_active {
                [0.54, 0.82, 1.0, 0.92]
            } else {
                [0.28, 0.38, 0.56, 0.70]
            },
            1.0,
            0.26,
            true,
        );
        self.glyph_atlas.push_plain_text(
            ui_quads,
            "Schedule & Events",
            left[0] + 10.0,
            left[1] + 7.0,
            8.4,
            vp_scale,
            [0.68, 0.88, 1.0, 1.0],
            true,
        );
        if events.is_empty() {
            self.glyph_atlas.push_plain_text(
                ui_quads,
                "Route chapters complete! Return to Title.",
                left[0] + 10.0,
                left[1] + 30.0,
                7.6,
                vp_scale,
                [0.82, 0.86, 0.94, 0.90],
                true,
            );
        } else {
            let mut y = left[1] + 24.0;
            for (idx, ev) in events.iter().take(7).enumerate() {
                let row_h = if ev.is_main_story { 26.0 } else { 22.0 };
                let rect = [left[0] + 6.0, y, left[2] - 12.0, row_h];
                let selected = left_active && self.gen3_hub_ui.event_selected == idx;
                let fill = if selected {
                    [0.20, 0.34, 0.58, 0.96]
                } else if ev.is_main_story {
                    [0.12, 0.20, 0.36, 0.92]
                } else {
                    [0.09, 0.13, 0.23, 0.88]
                };
                let border = if selected {
                    [0.72, 0.92, 1.0, 0.98]
                } else if ev.is_main_story {
                    [0.98, 0.74, 0.32, 0.85]
                } else {
                    [0.32, 0.44, 0.64, 0.65]
                };
                push_panel_box(ui_quads, rect, fill, border, 0.9, 0.20, false);
                let tag = if ev.is_main_story {
                    format!("MAIN {:02}/{:02}", ev.month, ev.day)
                } else {
                    "MINI".to_string()
                };
                let title = self.glyph_atlas.truncate_plain_text(
                    &format!("[{tag}] {}", ev.label),
                    rect[2] - 12.0,
                    7.4,
                    vp_scale,
                );
                self.glyph_atlas.push_plain_text(
                    ui_quads,
                    &title,
                    rect[0] + 6.0,
                    rect[1] + if ev.is_main_story { 5.0 } else { 6.5 },
                    7.4,
                    vp_scale,
                    [0.97, 0.98, 1.0, 1.0],
                    true,
                );
                if ev.is_main_story {
                    self.glyph_atlas.push_plain_text(
                        ui_quads,
                        "Enter / Click to advance main story",
                        rect[0] + 6.0,
                        rect[1] + 15.5,
                        6.5,
                        vp_scale,
                        [0.98, 0.86, 0.56, 0.95],
                        true,
                    );
                }
                self.choice_hit_rects.push(UiHitRect {
                    index: HUB_HIT_EVENT_BASE + idx,
                    rect,
                });
                y += row_h + 3.0;
            }
        }

        // Right pane: Monthly SNS Feed & Interactive Replies
        let right = [228.0, 48.0, 242.0, 198.0];
        let right_active = self.gen3_hub_ui.pane == Gen3HubPane::Sns;
        push_panel_box(
            ui_quads,
            right,
            [0.06, 0.09, 0.17, 0.95],
            if right_active {
                [0.54, 0.82, 1.0, 0.92]
            } else {
                [0.28, 0.38, 0.56, 0.70]
            },
            1.0,
            0.26,
            true,
        );
        self.glyph_atlas.push_plain_text(
            ui_quads,
            &format!("Monthly SNS Feed (Month {:02})", prog_month.max(7)),
            right[0] + 10.0,
            right[1] + 7.0,
            8.4,
            vp_scale,
            [0.68, 0.88, 1.0, 1.0],
            true,
        );

        if threads.is_empty() {
            self.glyph_atlas.push_plain_text(
                ui_quads,
                "No SNS threads scheduled this month.",
                right[0] + 10.0,
                right[1] + 30.0,
                7.6,
                vp_scale,
                [0.78, 0.84, 0.92, 0.85],
                true,
            );
        } else {
            let page_start = (self.gen3_hub_ui.sns_selected / 4) * 4;
            let mut y = right[1] + 24.0;
            for (rel_i, th) in threads.iter().skip(page_start).take(4).enumerate() {
                let abs_i = page_start + rel_i;
                let rect = [right[0] + 6.0, y, right[2] - 12.0, 27.0];
                let selected = right_active && self.gen3_hub_ui.sns_selected == abs_i;
                let fill = if selected {
                    [0.18, 0.32, 0.54, 0.95]
                } else if th.chosen_reply.is_some() {
                    [0.08, 0.14, 0.20, 0.82]
                } else {
                    [0.09, 0.13, 0.23, 0.90]
                };
                let border = if selected {
                    [0.72, 0.92, 1.0, 0.98]
                } else {
                    [0.32, 0.44, 0.64, 0.65]
                };
                push_panel_box(ui_quads, rect, fill, border, 0.8, 0.18, false);
                let status = match th.chosen_reply {
                    Some(0) => "[GOOD]",
                    Some(1) => "[STICK]",
                    Some(_) => "[PASS]",
                    None => "[NEW]",
                };
                let hdr_line = self.glyph_atlas.truncate_plain_text(
                    &format!("{} {}", status, th.speaker),
                    rect[2] - 10.0,
                    7.0,
                    vp_scale,
                );
                self.glyph_atlas.push_plain_text(
                    ui_quads,
                    &hdr_line,
                    rect[0] + 5.0,
                    rect[1] + 3.5,
                    7.0,
                    vp_scale,
                    if th.chosen_reply.is_some() {
                        [0.64, 0.84, 0.72, 0.95]
                    } else {
                        [0.98, 0.82, 0.44, 0.98]
                    },
                    true,
                );
                let body_line = self.glyph_atlas.truncate_plain_text(
                    &th.prompt_text,
                    rect[2] - 10.0,
                    7.0,
                    vp_scale,
                );
                self.glyph_atlas.push_plain_text(
                    ui_quads,
                    &body_line,
                    rect[0] + 5.0,
                    rect[1] + 14.0,
                    7.0,
                    vp_scale,
                    [0.92, 0.95, 1.0, 0.95],
                    true,
                );
                self.choice_hit_rects.push(UiHitRect {
                    index: HUB_HIT_SNS_BASE + abs_i,
                    rect,
                });
                y += 30.0;
            }

            // Reply buttons for selected SNS thread
            let btn_y = right[1] + 148.0;
            let reply_defs = [
                (HUB_HIT_REPLY_GOOD, "Like (+P1)", 0usize),
                (HUB_HIT_REPLY_STICK, "Tsukkomi (+P2)", 1usize),
                (HUB_HIT_REPLY_PASS, "Pass (+P3)", 2usize),
            ];
            let bw = 72.0;
            for (i, (hit_idx, lbl, ridx)) in reply_defs.into_iter().enumerate() {
                let bx = right[0] + 8.0 + (i as f32) * (bw + 5.0);
                let rect = [bx, btn_y, bw, 20.0];
                let sel = right_active && self.gen3_hub_ui.reply_selected == ridx;
                push_panel_box(
                    ui_quads,
                    rect,
                    if sel {
                        [0.24, 0.46, 0.72, 0.96]
                    } else {
                        [0.11, 0.18, 0.30, 0.92]
                    },
                    if sel {
                        [0.80, 0.95, 1.0, 1.0]
                    } else {
                        [0.40, 0.56, 0.78, 0.75]
                    },
                    0.9,
                    0.20,
                    false,
                );
                self.glyph_atlas.push_plain_text(
                    ui_quads,
                    lbl,
                    rect[0] + 5.0,
                    rect[1] + 6.0,
                    6.8,
                    vp_scale,
                    [0.96, 0.98, 1.0, 1.0],
                    true,
                );
                self.choice_hit_rects.push(UiHitRect {
                    index: hit_idx,
                    rect,
                });
            }

            if let Some((ref spk, ref preview)) = self.gen3_hub_ui.last_reply_preview {
                let line = self.glyph_atlas.truncate_plain_text(
                    &format!("{spk}: {preview}"),
                    right[2] - 16.0,
                    6.8,
                    vp_scale,
                );
                self.glyph_atlas.push_plain_text(
                    ui_quads,
                    &line,
                    right[0] + 8.0,
                    right[1] + 174.0,
                    6.8,
                    vp_scale,
                    [0.76, 0.94, 0.82, 0.95],
                    true,
                );
            }
        }

        // Footer hint bar
        self.glyph_atlas.push_plain_text(
            ui_quads,
            "Up/Down: Select  •  Left/Right: Pane/Reply  •  Enter/Click: Start/Reply  •  F5: Quick Save  •  Esc: Title",
            12.0,
            254.0,
            7.2,
            vp_scale,
            [0.74, 0.82, 0.94, 0.90],
            true,
        );
    }
}

fn collect_monthly_sns_threads(
    route: &Gen3SnsRouteCatalog,
    month: u8,
    replied: &BTreeMap<String, u8>,
) -> Vec<Gen3HubSnsThread> {
    let mut allowed_ids: Vec<String> = route
        .schedule
        .iter()
        .filter(|s| month == 0 || s.month == 0 || s.month == month)
        .map(|s| s.thread_id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    allowed_ids.sort();
    allowed_ids.dedup();

    let mut grouped: BTreeMap<String, Gen3HubSnsThread> = BTreeMap::new();
    let mut order: Vec<String> = Vec::new();
    for post in &route.posts {
        let tid = post.thread_id.trim();
        if tid.is_empty() {
            continue;
        }
        if !allowed_ids.is_empty() && !allowed_ids.iter().any(|id| id == tid) {
            continue;
        }
        let entry = grouped.entry(tid.to_string()).or_insert_with(|| {
            order.push(tid.to_string());
            Gen3HubSnsThread {
                thread_id: tid.to_string(),
                speaker: post.speaker_code.clone(),
                prompt_text: String::new(),
                good_reply: None,
                stick_reply: None,
                pass_reply: None,
                chosen_reply: replied.get(tid).copied(),
            }
        });
        match post.kind {
            SnsRecordKind::Select | SnsRecordKind::Chat | SnsRecordKind::Photo => {
                if entry.prompt_text.is_empty() && !post.body_text.trim().is_empty() {
                    entry.speaker = post.speaker_code.clone();
                    entry.prompt_text = post.body_text.trim().to_string();
                }
            }
            SnsRecordKind::Good => {
                if entry.good_reply.is_none() && !post.body_text.trim().is_empty() {
                    entry.good_reply = Some(post.body_text.trim().to_string());
                }
            }
            SnsRecordKind::Stick => {
                if entry.stick_reply.is_none() && !post.body_text.trim().is_empty() {
                    entry.stick_reply = Some(post.body_text.trim().to_string());
                }
            }
            SnsRecordKind::Through | SnsRecordKind::Bad => {
                if entry.pass_reply.is_none() && !post.body_text.trim().is_empty() {
                    entry.pass_reply = Some(post.body_text.trim().to_string());
                }
            }
            SnsRecordKind::Table | SnsRecordKind::CTable => {}
        }
    }

    // If the month filter produced no threads (e.g. Jan/Feb wrap), fall back to all threads.
    if order.is_empty() && !allowed_ids.is_empty() {
        return collect_monthly_sns_threads(route, 0, replied);
    }

    order
        .into_iter()
        .filter_map(|id| grouped.remove(&id))
        .filter(|t| !t.prompt_text.is_empty())
        .collect()
}
