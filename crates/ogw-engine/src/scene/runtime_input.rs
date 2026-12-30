use super::character_key_for_mp_bundle;
use super::AudioCue;
use super::Live2dHitResult;
use super::MpTopicPresentation;
use super::RuntimeBlock;
use super::SceneHost;
use super::SceneRuntime;
use super::TopicMenuDispatch;
use crate::diagnostics::DiagnosticCategory as Category;
use crate::fingerprint::EngineError;
use crate::fingerprint::Result;
use crate::portrait::MpTopicSlot;
use crate::profile::PSP_VIRTUAL_HEIGHT;
use crate::profile::PSP_VIRTUAL_WIDTH;
use ogw_motionportrait::MpEmotionLevel;

impl SceneRuntime {
    /// Handles player Confirm / Advance input:
    /// - If dialogue typewriter is still revealing, finishes revealing immediately.
    /// - If dialogue is complete, advances to the next script event.
    /// - If a Wait is active, skips the remaining wait.
    /// - If a Choice / O.I.S. Choice is active, confirms the highlighted option.
    /// - If a Tsukkomi prompt is active, triggers a hit.
    /// - If a Movie handoff is active, skips the movie handoff and resumes script execution.
    pub fn advance(&mut self) -> Result<()> {
        if self.ui_hidden {
            self.ui_hidden = false;
            return Ok(());
        }
        if self.backlog_open {
            self.backlog_open = false;
            return Ok(());
        }
        match self.block {
            RuntimeBlock::Dialogue => {
                if let Some(ref mut dlg) = self.host.state.dialogue {
                    if !dlg.is_typewriter_complete() {
                        dlg.reveal_all();
                        return Ok(());
                    }
                }
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::Wait { .. } => {
                for actor in self.host.state.live2d_portraits.values_mut() {
                    actor.finish_position_tween();
                }
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::Choice => {
                let sel = self
                    .host
                    .state
                    .choice
                    .as_ref()
                    .map(|c| c.selected)
                    .unwrap_or(0);
                self.choose(sel)
            }
            RuntimeBlock::OisChoice => {
                let sel = self
                    .host
                    .state
                    .ois_choice
                    .as_ref()
                    .map(|c| c.selected)
                    .unwrap_or(0);
                self.choose(sel)
            }
            RuntimeBlock::MpTopicMenu => {
                let (expanded, sel_topic, sel_opt) = self
                    .host
                    .state
                    .mp_topic_menu
                    .as_ref()
                    .map(|m| (m.expanded_topic, m.selected_topic, m.selected_option))
                    .unwrap_or((None, 0, 0));
                if let Some(topic_idx) = expanded {
                    self.choose_mp_topic_option(topic_idx, sel_opt)?;
                    Ok(())
                } else {
                    self.expand_mp_topic(sel_topic);
                    Ok(())
                }
            }
            RuntimeBlock::DocumentPopup => {
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)
            }
            RuntimeBlock::MapSelect => {
                let sel = self
                    .host
                    .state
                    .map_select
                    .as_ref()
                    .map(|m| m.selected)
                    .unwrap_or(0);
                self.select_map_place(sel)
            }
            RuntimeBlock::AaaChoice => {
                let (sel, has_opts) = self
                    .host
                    .state
                    .aaa_choice
                    .as_ref()
                    .map(|a| (a.selected, !a.options.is_empty()))
                    .unwrap_or((0, false));
                if has_opts {
                    self.resolve_aaa_choice(sel)
                } else {
                    self.resolve_aaa_timeout()
                }
            }
            RuntimeBlock::Tsukkomi => self.resolve_tsukkomi(true),
            RuntimeBlock::Movie => {
                if self.movie_elapsed_secs >= self.movie_skip_grace_secs {
                    self.skip_movie()
                } else {
                    Ok(())
                }
            }
            RuntimeBlock::Ready => self.step_until_blocked(256),
            RuntimeBlock::Halted => Ok(()),
        }
    }

    /// Selects a choice, O.I.S. choice, or Toradora `OP 803` MotionPortrait topic/option index.
    pub fn choose(&mut self, option_index: usize) -> Result<()> {
        if self.block == RuntimeBlock::MpTopicMenu {
            let expanded = self
                .host
                .state
                .mp_topic_menu
                .as_ref()
                .and_then(|m| m.expanded_topic);
            if let Some(topic_idx) = expanded {
                self.choose_mp_topic_option(topic_idx, option_index)?;
                return Ok(());
            } else {
                self.expand_mp_topic(option_index);
                return Ok(());
            }
        }
        if let Some(var_expr) = self.host.active_gen3_route_ui_var.take() {
            // `OP 721` writes `0` for Yes (proceed) and `1` for No (cancel).
            let val = if option_index == 0 { 0 } else { 1 };
            if let Some((scope, var_id)) = SceneHost::parse_gen3_var_expr(&var_expr) {
                self.vm.set_var(scope, var_id, val);
            }
            self.host.state.choice = None;
            self.block = RuntimeBlock::Ready;
            return self.step_until_blocked(256);
        }
        self.vm.choose(option_index)?;
        self.host.state.choice = None;
        self.host.state.ois_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    pub(super) fn build_mp_topic_presentation(&self) -> Option<MpTopicPresentation> {
        let slots: Vec<MpTopicSlot> = self
            .host
            .state
            .mp_active_slots
            .iter()
            .filter_map(|id| self.host.state.mp_topics.get(id).cloned())
            .collect();
        if slots.is_empty() {
            return None;
        }
        let bundle_name = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(|mp| mp.bundle_name.as_str())
            .unwrap_or("MP_TAIGA01");
        let character_key = character_key_for_mp_bundle(bundle_name);
        let mood = self.vm.get_var(ogw_script::VarScope::Local, 197).max(0) as usize;
        let turn = self.vm.get_var(ogw_script::VarScope::Local, 254).max(0) as usize;
        let preset = self
            .host
            .state
            .motion_portrait
            .as_ref()
            .map(|mp| mp.instance.preset_id)
            .unwrap_or(0);
        let emotion_state_index = mood.saturating_add(turn).saturating_add(preset);
        let emotion_level = self
            .host
            .assets
            .mp_emotion_table()
            .and_then(|t| t.lookup(&character_key, emotion_state_index))
            .unwrap_or(MpEmotionLevel::Joy1);

        Some(MpTopicPresentation {
            character_key,
            emotion_level,
            emotion_state_index,
            custom_header: None,
            dispatch: TopicMenuDispatch::ToradoraMp,
            slots,
            selected_topic: 0,
            expanded_topic: None,
            selected_option: 0,
        })
    }

    /// Expands a Toradora `OP 803` MotionPortrait topic slot to show its intensity options.
    pub fn expand_mp_topic(&mut self, topic_idx: usize) {
        if let Some(ref mut menu) = self.host.state.mp_topic_menu {
            if topic_idx < menu.slots.len() {
                menu.selected_topic = topic_idx;
                menu.expanded_topic = Some(topic_idx);
                menu.selected_option = 0;
            }
        }
    }

    /// Returns from the Toradora `OP 803` intensity submenu back to the topic list.
    pub fn collapse_mp_topic(&mut self) -> bool {
        if let Some(ref mut menu) = self.host.state.mp_topic_menu {
            if menu.expanded_topic.is_some() {
                menu.expanded_topic = None;
                menu.selected_option = 0;
                return true;
            }
        }
        false
    }

    /// Dispatches a Toradora `OP 803` MotionPortrait `(topic_idx, option_idx)` selection through
    /// `mptable.dat` emotion lookup to its jump target instruction and resumes script execution.
    pub fn choose_mp_topic_option(&mut self, topic_idx: usize, option_idx: usize) -> Result<usize> {
        let Some(menu) = self.host.state.mp_topic_menu.take() else {
            return Err(EngineError::Runtime(
                "no active MotionPortrait topic menu".into(),
            ));
        };
        let Some(slot) = menu.slots.get(topic_idx) else {
            self.host.state.mp_topic_menu = Some(menu);
            return Err(EngineError::Runtime(format!(
                "MP topic index {topic_idx} out of bounds"
            )));
        };
        let Some(opt) = slot
            .options
            .get(option_idx)
            .or_else(|| slot.options.first())
        else {
            self.block = RuntimeBlock::Ready;
            self.step_until_blocked(256)?;
            return Ok(self.vm.state().pc);
        };

        // Dispatch according to active topic menu protocol (Toradora MP / Yakusoku S.O.S. / Tsuisou S.O.S. II)
        match menu.dispatch {
            TopicMenuDispatch::YakusokuSos { ref targets } => {
                if let Some((target_script, deltas)) = targets
                    .get(topic_idx)
                    .and_then(|grp| grp.get(option_idx).or_else(|| grp.first()))
                {
                    for (i, &d) in deltas.iter().enumerate() {
                        self.host.state.sos_state.mood[i] = self.host.state.sos_state.mood[i]
                            .saturating_add(i32::from(d))
                            .clamp(-100, 100);
                    }
                    let delta_sum: i32 = deltas.iter().map(|&d| i32::from(d)).sum();
                    self.host.state.sos_state.tension =
                        (self.host.state.sos_state.tension + delta_sum).clamp(0, 100);
                    if let Some(found) = self.host.find_script(target_script) {
                        let next_sid = found.script_id;
                        self.vm.start_script(&mut self.host, next_sid)?;
                    }
                }
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)?;
                return Ok(self.vm.state().pc);
            }
            TopicMenuDispatch::TsuisouSos2 { ref flat_indices } => {
                let flat_idx = flat_indices
                    .get(topic_idx)
                    .and_then(|grp| grp.get(option_idx).or_else(|| grp.first()))
                    .copied()
                    .unwrap_or(0);
                self.vm.choose(flat_idx)?;
                self.block = RuntimeBlock::Ready;
                self.step_until_blocked(256)?;
                return Ok(self.vm.state().pc);
            }
            TopicMenuDispatch::ToradoraMp => {}
        }

        // Look up the target emotion level in `mptable.dat` using `(character_key, state + option_idx)`.
        let emotion = self
            .host
            .assets
            .mp_emotion_table()
            .and_then(|tbl| {
                tbl.lookup(
                    &menu.character_key,
                    menu.emotion_state_index.saturating_add(option_idx),
                )
            })
            .unwrap_or(menu.emotion_level);

        let mut target = opt.emotion_targets[emotion.as_slot_index()] as usize;
        if target == 0 {
            if let Some(&fallback) = opt.emotion_targets.iter().find(|&&t| t > 0) {
                target = fallback as usize;
            }
        }

        if target > 0 {
            self.vm.state_mut().pc = target;
        }
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)?;
        Ok(target)
    }

    /// Hit-tests a virtual `480×272` pointer/touch coordinate against active Live2D portraits
    /// using Oreimo's `hit*.txt` interaction masks (during O.I.S. `OP 130x` scenes).
    pub fn hit_test_live2d_virtual(&mut self, vx: f32, vy: f32) -> Option<Live2dHitResult> {
        // Iterate visible Live2D actors from highest slot (frontmost) to lowest.
        let candidates: Vec<(u32, u32, [f32; 2])> = self
            .host
            .state
            .live2d_portraits
            .iter()
            .rev()
            .filter(|(_, a)| a.visible && a.tint[3] > 0.01)
            .filter_map(|(&slot, actor)| {
                let uv = actor.virtual_to_normalized_uv(vx, vy)?;
                Some((slot, actor.character_id, uv))
            })
            .collect();

        for (slot, char_id, [u, v]) in candidates {
            let masks = match self
                .host
                .assets
                .resolve_hit_masks_for_character(&mut self.host.vfs, char_id)
            {
                Ok(masks) => masks,
                Err(err) => {
                    self.host.resolution_error(
                        Category::Portrait,
                        format!("Live2D hit mask {char_id}: {err}"),
                    );
                    return None;
                }
            };
            for (zone_index, mask_name, mask) in masks {
                if mask.hit_test_normalized(u, v) {
                    let result = Live2dHitResult {
                        slot,
                        character_id: char_id,
                        mask_name,
                        zone_index,
                        u,
                        v,
                    };
                    // Trigger subtle Live2D O.I.S. feedback reaction on the hit portrait
                    if let Some(actor) = self.host.state.live2d_portraits.get_mut(&slot) {
                        match zone_index {
                            0 => actor.set_blush(true),
                            1 => actor.set_hint_id(3), // MAYU_PIKUPIKU
                            _ => actor.set_hint_id(1), // MESEN_HAZUSHI
                        }
                    }
                    self.host.state.last_ois_hit = Some(result.clone());
                    self.host.state.last_ois_hit_remaining_secs = 2.0;
                    return Some(result);
                }
            }
        }
        None
    }

    /// Resolves an active Tsukkomi prompt (`hit = true` on click/confirm inside window, `false` on timeout).
    pub fn resolve_tsukkomi(&mut self, hit: bool) -> Result<()> {
        self.vm.resolve_tsukkomi(hit)?;
        self.host.state.tsukkomi = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Gen 1.1 town-map hub, Gen 2.0c `OP 1005`, or Gen 2.2 `OP 1003` Map Select prompt.
    pub fn select_map_place(&mut self, visible_index: usize) -> Result<()> {
        if self.host.state.toradora_map.is_some() {
            return self.select_toradora_map_place(visible_index);
        }
        let selected = self
            .host
            .state
            .map_select
            .as_ref()
            .and_then(|m| m.places.get(visible_index))
            .cloned();
        if selected
            .as_ref()
            .is_some_and(|p| p.place_id.is_some() || p.target_script_id.is_some())
        {
            if let Some(pid) = self
                .vm
                .resolve_henneko_map_select(&mut self.host, visible_index)?
            {
                self.host.state.henneko.visited_map_places.insert(pid);
            }
        } else {
            let target_stem = selected.map(|p| p.script_stem);
            self.vm
                .resolve_map_select(&mut self.host, target_stem.as_deref())?;
        }
        self.host.state.map_select = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Gen 2.0c `OP 1010` Neighbor's Club `AAA` choice prompt by option index.
    pub fn resolve_aaa_choice(&mut self, option_index: usize) -> Result<()> {
        self.vm.choose(option_index)?;
        self.host.state.aaa_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Resolves an active Gen 2.0c `OP 1010` Neighbor's Club `AAA` choice prompt via timeout fallback.
    pub fn resolve_aaa_timeout(&mut self) -> Result<()> {
        self.vm.resolve_aaa_timeout()?;
        self.host.state.aaa_choice = None;
        self.block = RuntimeBlock::Ready;
        self.step_until_blocked(256)
    }

    /// Checks whether a virtual `480×272` click lands inside the active Tsukkomi hit rectangle.
    pub fn click_tsukkomi_virtual(&mut self, vx: f32, vy: f32) -> Result<bool> {
        let Some(ref tsuk) = self.host.state.tsukkomi else {
            return Ok(false);
        };
        let [rx, ry, rw, rh] = tsuk.rect;
        let hit = if rw > 0 && rh > 0 {
            vx >= rx as f32 && vx <= (rx + rw) as f32 && vy >= ry as f32 && vy <= (ry + rh) as f32
        } else {
            vx >= 0.0
                && vx <= PSP_VIRTUAL_WIDTH as f32
                && vy >= 0.0
                && vy <= PSP_VIRTUAL_HEIGHT as f32
        };
        if hit {
            self.resolve_tsukkomi(true)?;
        }
        Ok(hit)
    }

    /// Completes or skips an active `.pmf` movie handoff and resumes the script.
    pub fn skip_movie(&mut self) -> Result<()> {
        if self.block == RuntimeBlock::Movie {
            self.host.state.movie = None;
            self.movie_elapsed_secs = 0.0;
            self.block = RuntimeBlock::Ready;
            self.step_until_blocked(256)?;
        }
        Ok(())
    }

    /// Moves choice highlight cursor up/down cleanly.
    pub fn move_choice_selection(&mut self, delta: isize) {
        if let Some(ref mut ch) = self.host.state.choice {
            let total = ch.options.len() + usize::from(ch.cancel_option.is_some());
            if total > 0 {
                let next = (ch.selected as isize + delta).rem_euclid(total as isize) as usize;
                ch.selected = next;
            }
        } else if let Some(ref mut ois) = self.host.state.ois_choice {
            let total = ois.options.len();
            if total > 0 {
                let next = (ois.selected as isize + delta).rem_euclid(total as isize) as usize;
                ois.selected = next;
            }
        } else if let Some(ref mut ms) = self.host.state.map_select {
            let total = ms.places.len();
            if total > 0 {
                let next = (ms.selected as isize + delta).rem_euclid(total as isize) as usize;
                ms.selected = next;
                self.sync_toradora_map_preview_zone();
            }
        } else if let Some(ref mut aaa) = self.host.state.aaa_choice {
            let total = aaa.options.len();
            if total > 0 {
                let next = (aaa.selected as isize + delta).rem_euclid(total as isize) as usize;
                aaa.selected = next;
            }
        } else if let Some(ref mut mp) = self.host.state.mp_topic_menu {
            if let Some(topic_idx) = mp.expanded_topic {
                let total = mp.slots.get(topic_idx).map_or(0, |s| s.options.len());
                if total > 0 {
                    let next =
                        (mp.selected_option as isize + delta).rem_euclid(total as isize) as usize;
                    mp.selected_option = next;
                }
            } else {
                let total = mp.slots.len();
                if total > 0 {
                    let next =
                        (mp.selected_topic as isize + delta).rem_euclid(total as isize) as usize;
                    mp.selected_topic = next;
                }
            }
        }
    }

    pub fn toggle_auto(&mut self) {
        self.auto_mode = !self.auto_mode;
        if self.auto_mode {
            self.skip_read_mode = false;
        }
    }

    pub fn toggle_skip_read(&mut self) {
        self.skip_read_mode = !self.skip_read_mode;
        if self.skip_read_mode {
            self.auto_mode = false;
        }
    }

    pub fn toggle_ui_hidden(&mut self) {
        self.ui_hidden = !self.ui_hidden;
    }

    pub fn toggle_backlog(&mut self) {
        self.backlog_open = !self.backlog_open;
        if self.backlog_open {
            self.backlog_scroll = 0;
        }
    }

    /// Re-emits the voice audio cue associated with `backlog[entry_index]` (numeric or named).
    /// Returns `true` if the entry had a replayable voice cue.
    pub fn replay_backlog_voice(&mut self, entry_index: usize) -> bool {
        let Some(entry) = self.host.state.backlog.get(entry_index).cloned() else {
            return false;
        };
        if entry.voice_id >= 0 {
            self.host.state.audio_cues.push(AudioCue::PlayVoice {
                voice_id: entry.voice_id as u32,
                script_id: entry.script_id,
                insn_index: entry.insn_index,
                lip_sync: None,
            });
            true
        } else if let Some(name) = entry.voice_name {
            self.host.state.audio_cues.push(AudioCue::PlayNamedVoice {
                path: name,
                lip_sync: None,
            });
            true
        } else {
            false
        }
    }
}
